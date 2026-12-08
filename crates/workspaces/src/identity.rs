//! What this copy of Arrumo is called, on the computer and to agents.
//!
//! A copy built for the beta channel is a separate app: its own name, identifier, folders,
//! credential store entry and agent names, so it installs beside the stable app and an agent
//! can tell which of the two it drives. Every such name comes from here; nothing else spells
//! one out. The packaging values in `src-tauri/tauri.conf.json` and
//! `src-tauri/tauri.beta.conf.json` must say the same, which a test checks.

/// The names one channel's copy goes by.
#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    /// The name people see: window title, installer, menus.
    pub name: &'static str,
    /// The short name used in a sentence or beside another app's name.
    pub short_name: &'static str,
    /// The reverse-domain identifier. The data, settings, cache and log folders are named
    /// after it.
    pub identifier: &'static str,
    /// The name agents know this copy by: its MCP server entry and `serverInfo`, and the
    /// folder of the skill it installs.
    pub agent_name: &'static str,
    /// The scheme of links that open this copy.
    pub link_scheme: &'static str,
    /// Ends the file name of each program this copy installs. Linux packages put programs in
    /// one shared folder, so the two copies' programs need different names.
    pub program_suffix: &'static str,
}

pub const STABLE: Identity = Identity {
    name: "Arrumo AI Video Editor",
    short_name: "Arrumo",
    identifier: "pt.aidevs.arrumo",
    agent_name: "arrumo",
    link_scheme: "arrumo",
    program_suffix: "",
};

pub const BETA: Identity = Identity {
    name: "Arrumo AI Video Editor Beta",
    short_name: "Arrumo Beta",
    identifier: "pt.aidevs.arrumo.beta",
    agent_name: "arrumo-beta",
    link_scheme: "arrumo-beta",
    program_suffix: "-beta",
};

/// The identity of this copy.
pub fn identity() -> &'static Identity {
    if crate::beta_channel() {
        &BETA
    } else {
        &STABLE
    }
}

impl Identity {
    /// The system credential store entry that holds plugin credentials.
    pub fn credential_service(&self) -> String {
        format!("{}.plugin-credentials", self.identifier)
    }

    /// The file name of one of this copy's programs, such as `arrumo-workspaces`, as installed
    /// on this system.
    pub fn program(&self, name: &str) -> String {
        format!(
            "{name}{}{}",
            self.program_suffix,
            std::env::consts::EXE_SUFFIX
        )
    }

    /// The database the installed desktop app opens, in its local data folder.
    pub fn app_database(&self) -> Option<std::path::PathBuf> {
        dirs::data_local_dir().map(|folder| folder.join(self.identifier).join("workspaces.sqlite"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packaging(file: &str) -> serde_json::Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri")
            .join(file);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn the_packaging_names_each_copy_as_the_app_does() {
        for (file, identity) in [
            ("tauri.conf.json", &STABLE),
            ("tauri.beta.conf.json", &BETA),
        ] {
            let config = packaging(file);
            assert_eq!(config["productName"], identity.name, "{file}");
            assert_eq!(config["identifier"], identity.identifier, "{file}");
            assert_eq!(
                config["mainBinaryName"]
                    .as_str()
                    .unwrap_or("arrumo-desktop"),
                format!("arrumo-desktop{}", identity.program_suffix),
                "{file}"
            );
            assert_eq!(
                config["plugins"]["deep-link"]["desktop"]["schemes"],
                serde_json::json!([identity.link_scheme]),
                "{file}"
            );
        }
    }

    #[test]
    fn the_two_copies_share_no_name() {
        assert_ne!(STABLE.name, BETA.name);
        assert_ne!(STABLE.identifier, BETA.identifier);
        assert_ne!(STABLE.agent_name, BETA.agent_name);
        assert_ne!(STABLE.link_scheme, BETA.link_scheme);
        assert_ne!(STABLE.credential_service(), BETA.credential_service());
    }

    /// A name written anywhere else would be right in one copy and wrong in the other.
    #[test]
    fn no_other_source_file_spells_out_the_identifier() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut offenders = Vec::new();
        let mut folders = vec![root.join("crates"), root.join("src-tauri/src")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs")
                    && path.file_name().is_some_and(|name| name != "identity.rs")
                    && std::fs::read_to_string(&path)
                        .is_ok_and(|text| text.contains(STABLE.identifier))
                {
                    offenders.push(path);
                }
            }
        }
        assert!(offenders.is_empty(), "{offenders:?}");
    }
}
