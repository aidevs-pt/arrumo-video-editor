use std::io;

use serde::Serialize;
use zeroize::Zeroizing;

use crate::{
    PluginSettingKind, PluginSettingScope, WorkspaceStore, because,
    plugin_catalog::bundled_manifests,
};

pub const MAX_PLUGIN_SECRET_BYTES: usize = 2048;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCredentialStatus {
    pub app_configured: bool,
    pub workspace_configured: bool,
    pub source: Option<PluginSettingScope>,
}

impl WorkspaceStore {
    pub fn plugin_credential_status(
        &self,
        plugin_id: &str,
        setting_id: &str,
        workspace_id: Option<i64>,
    ) -> io::Result<PluginCredentialStatus> {
        let keys = self.plugin_credential_keys(plugin_id, setting_id, workspace_id)?;
        let app_configured = credential_exists(&keys.app)?;
        let workspace_configured = keys
            .workspace
            .as_deref()
            .map(credential_exists)
            .transpose()?
            .unwrap_or(false);
        let source = if workspace_configured {
            Some(PluginSettingScope::Workspace)
        } else if app_configured {
            Some(PluginSettingScope::App)
        } else {
            None
        };
        Ok(PluginCredentialStatus {
            app_configured,
            workspace_configured,
            source,
        })
    }

    pub fn set_plugin_credential(
        &self,
        plugin_id: &str,
        setting_id: &str,
        workspace_id: Option<i64>,
        secret: Option<Zeroizing<Vec<u8>>>,
    ) -> io::Result<()> {
        if secret.as_ref().is_some_and(|value| {
            value.is_empty() || value.len() > MAX_PLUGIN_SECRET_BYTES || value.contains(&0)
        }) {
            return Err(invalid_credential("Invalid credential length or contents"));
        }
        let keys = self.plugin_credential_keys(plugin_id, setting_id, workspace_id)?;
        if workspace_id.is_some() && keys.workspace.is_none() {
            return Err(invalid_credential("Credential requires app scope"));
        }
        save_credential(
            keys.workspace.as_deref().unwrap_or(&keys.app),
            secret.as_deref().map(Vec::as_slice),
        )
    }

    pub(crate) fn provider_secret(
        &self,
        plugin_id: &str,
        setting_id: &str,
        workspace_id: i64,
    ) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        let keys = self.plugin_credential_keys(plugin_id, setting_id, Some(workspace_id))?;
        if let Some(workspace) = keys.workspace
            && let Some(secret) = read_credential(&workspace)?
        {
            return Ok(Some(secret));
        }
        read_credential(&keys.app)
    }

    /// Whether a provider can work now: its keys are saved for this workspace or the app, and an
    /// agent that makes images is installed. An unreadable keychain counts as no key.
    pub(crate) fn provider_ready(&self, workspace_id: i64, plugin_id: &str) -> bool {
        let keys: Vec<&str> = bundled_manifests()
            .iter()
            .find(|plugin| plugin.id == plugin_id)
            .and_then(|plugin| plugin.settings.as_deref())
            .unwrap_or_default()
            .iter()
            .filter(|setting| setting.kind == PluginSettingKind::Secret)
            .map(|setting| setting.id.as_str())
            .collect();
        let keyed = keys.iter().all(|setting| {
            self.plugin_credential_status(plugin_id, setting, Some(workspace_id))
                .is_ok_and(|status| status.source.is_some())
        });
        let installed = crate::agent_plugin(plugin_id)
            .filter(|agent| crate::agent_images::makes_images(agent))
            .is_none_or(|agent| crate::agent_cli::find_agent_cli(agent).is_some());
        keyed && installed
    }

    /// Copies the plugin credentials another copy of Arrumo saved into this copy's entry in the
    /// system credential store, for a database copied from it: the keys are the same there.
    /// Returns how many were copied. One that can't be read or written is skipped: it can be
    /// typed again in Settings.
    pub fn copy_plugin_credentials_from(&self, other: &crate::Identity) -> io::Result<usize> {
        if other == crate::identity() {
            return Ok(0);
        }
        let workspaces: Vec<i64> = self
            .0
            .prepare("SELECT id FROM workspaces ORDER BY id")
            .and_then(|mut rows| rows.query_map([], |row| row.get(0))?.collect())
            .map_err(because("Workspaces unavailable"))?;
        let from = other.credential_service();
        let mut copied = 0;
        for plugin in bundled_manifests() {
            let secrets = plugin
                .settings
                .iter()
                .flatten()
                .filter(|setting| setting.kind == PluginSettingKind::Secret);
            for setting in secrets {
                let scopes = std::iter::once(None).chain(workspaces.iter().copied().map(Some));
                let mut keys = Vec::new();
                for workspace in scopes {
                    let found = self.plugin_credential_keys(&plugin.id, &setting.id, workspace)?;
                    keys.extend(match workspace {
                        None => Some(found.app),
                        Some(_) => found.workspace,
                    });
                }
                for key in keys {
                    if let Ok(Some(secret)) = read_credential_in(&from, &key)
                        && save_credential(&key, Some(&secret)).is_ok()
                    {
                        copied += 1;
                    }
                }
            }
        }
        Ok(copied)
    }

    fn plugin_credential_keys(
        &self,
        plugin_id: &str,
        setting_id: &str,
        workspace_id: Option<i64>,
    ) -> io::Result<CredentialKeys> {
        let setting = bundled_manifests()
            .iter()
            .find(|plugin| plugin.id == plugin_id)
            .and_then(|plugin| plugin.settings.as_ref())
            .and_then(|settings| settings.iter().find(|setting| setting.id == setting_id))
            .filter(|setting| setting.kind == PluginSettingKind::Secret)
            .ok_or_else(|| invalid_credential("Unknown bundled plugin credential"))?;
        if let Some(id) = workspace_id {
            self.0
                .query_row("SELECT id FROM workspaces WHERE id = ?1", [id], |_| Ok(()))
                .map_err(crate::caused(invalid_credential("Unknown workspace")))?;
        }
        let namespace: String = self
            .0
            .query_row(
                "SELECT namespace FROM credential_namespace WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(because("Credential namespace unavailable"))?;
        let base = format!("{namespace}/{plugin_id}/{setting_id}");
        let workspace = workspace_id.filter(|_| setting.scope == PluginSettingScope::Workspace);
        Ok(CredentialKeys {
            app: format!("{base}/app"),
            workspace: workspace.map(|id| format!("{base}/workspace/{id}")),
        })
    }
}

struct CredentialKeys {
    app: String,
    workspace: Option<String>,
}

fn invalid_credential(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn credential_entry(key: &str) -> io::Result<keyring::Entry> {
    credential_entry_in(&crate::identity().credential_service(), key)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn credential_entry_in(service: &str, key: &str) -> io::Result<keyring::Entry> {
    keyring::Entry::new(service, key).map_err(because("System credential store unavailable"))
}

fn credential_exists(key: &str) -> io::Result<bool> {
    Ok(read_credential(key)?.is_some())
}

/// The system credential store can't be used at the moment, as while a Mac is in dark wake (asleep,
/// briefly awake for background work) or while the store is locked. Nothing is wrong with Arrumo,
/// so it is not reported, and a later read can succeed.
#[derive(Debug)]
pub struct CredentialStoreUnavailable(pub(crate) Box<dyn std::error::Error + Send + Sync>);

impl std::fmt::Display for CredentialStoreUnavailable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The system credential store can't be used right now")
    }
}

impl std::error::Error for CredentialStoreUnavailable {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.0)
    }
}

/// Whether a keychain failure only means "not now": a locked store, or a Mac in dark wake, which
/// refuses because it can't show any interface (errSecInDarkWake, errSecInteractionNotAllowed).
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn unavailable_for_now(error: &keyring::Error) -> bool {
    match error {
        keyring::Error::NoStorageAccess(_) => true,
        keyring::Error::PlatformFailure(cause) => {
            let text = cause.to_string().to_lowercase();
            text.contains("dark wake") || text.contains("interaction is not allowed")
        }
        _ => false,
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn read_credential(key: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    read_credential_in(&crate::identity().credential_service(), key)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn read_credential_in(service: &str, key: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    match credential_entry_in(service, key)?.get_secret() {
        Ok(secret) => Ok(Some(Zeroizing::new(secret)).filter(|value| !value.is_empty())),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) if unavailable_for_now(&error) => Err(io::Error::other(
            CredentialStoreUnavailable(Box::new(error)),
        )),
        Err(error) => Err(io::Error::other(crate::Failed::new(
            "Could not access system credential store",
            error,
        ))),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn save_credential(key: &str, secret: Option<&[u8]>) -> io::Result<()> {
    let entry = credential_entry(key)?;
    let result = if let Some(secret) = secret {
        entry.set_secret(secret)
    } else {
        match entry.delete_credential() {
            Err(keyring::Error::NoEntry) => Ok(()),
            result => result,
        }
    };
    result.map_err(because("Could not update system credential store"))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn read_credential(_: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    Err(io::Error::other("System credential store unavailable"))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn read_credential_in(_: &str, _: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    Err(io::Error::other("System credential store unavailable"))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn save_credential(_: &str, _: Option<&[u8]>) -> io::Result<()> {
    Err(io::Error::other("System credential store unavailable"))
}

#[cfg(all(
    test,
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod store_tests {
    use super::unavailable_for_now;

    #[test]
    fn a_locked_or_sleeping_store_is_only_unavailable_for_now() {
        let platform = |text: &str| keyring::Error::PlatformFailure(text.to_owned().into());
        assert!(unavailable_for_now(&platform(
            "In dark wake, no UI possible"
        )));
        assert!(unavailable_for_now(&platform(
            "User interaction is not allowed."
        )));
        assert!(unavailable_for_now(&keyring::Error::NoStorageAccess(
            "The keychain is locked".to_owned().into()
        )));
        assert!(!unavailable_for_now(&platform(
            "The specified item could not be found"
        )));
        assert!(!unavailable_for_now(&keyring::Error::NoEntry));
    }
}
