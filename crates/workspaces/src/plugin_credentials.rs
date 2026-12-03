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
    keyring::Entry::new("pt.aidevs.arrumo.plugin-credentials", key)
        .map_err(because("System credential store unavailable"))
}

fn credential_exists(key: &str) -> io::Result<bool> {
    Ok(read_credential(key)?.is_some())
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn read_credential(key: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    match credential_entry(key)?.get_secret() {
        Ok(secret) => Ok(Some(Zeroizing::new(secret)).filter(|value| !value.is_empty())),
        Err(keyring::Error::NoEntry) => Ok(None),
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
fn save_credential(_: &str, _: Option<&[u8]>) -> io::Result<()> {
    Err(io::Error::other("System credential store unavailable"))
}
