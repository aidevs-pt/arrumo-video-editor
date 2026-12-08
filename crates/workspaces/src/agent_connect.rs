//! Gives an agent the Arrumo skill and MCP server, as its plugin's `connect` block describes.
//! Arrumo only replaces or removes a skill folder or server entry it wrote, unless the person
//! confirmed replacing one that points elsewhere.

use std::{
    fs, io,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    AgentPlugin, Launch, agent_cli::find_agent_cli, agent_plugin, agent_plugins,
    plugin_catalog::AgentConnect,
};

/// The skill agents follow to drive Arrumo, as the repository carries it.
pub const ARRUMO_SKILL: &str = include_str!("../../../skills/arrumo/SKILL.md");

/// The skill this copy installs. The beta's goes by the beta's names and says which app it
/// drives, so an agent with both installed can tell them apart.
fn skill() -> std::borrow::Cow<'static, str> {
    let identity = crate::identity();
    if identity == &crate::identity::STABLE {
        ARRUMO_SKILL.into()
    } else {
        skill_for(identity).into()
    }
}

fn skill_for(identity: &crate::Identity) -> String {
    let stable = &crate::identity::STABLE;
    let suffix = identity.program_suffix;
    ARRUMO_SKILL
        .replacen(
            &format!("name: {}\n", stable.agent_name),
            &format!("name: {}\n", identity.agent_name),
            1,
        )
        .replacen(
            "with the Arrumo desktop editor",
            &format!(
                "with {}, the beta of the Arrumo desktop editor and a separate app from it,",
                identity.short_name
            ),
            1,
        )
        .replacen(
            "\n# Arrumo\n",
            &format!(
                "\n# {short}\n\nThis skill drives **{name}**, a separate app from {stable_name} with its own projects and settings. Its MCP server is `{agent}`; tools from a server named `{stable_agent}` act on the other app.\n",
                short = identity.short_name,
                name = identity.name,
                stable_name = stable.name,
                agent = identity.agent_name,
                stable_agent = stable.agent_name,
            ),
            1,
        )
        .replace(
            &format!("\"{}\": {{", stable.agent_name),
            &format!("\"{}\": {{", identity.agent_name),
        )
        .replace("arrumo-workspaces", &format!("arrumo-workspaces{suffix}"))
        .replace(
            &format!("{}.app", stable.name),
            &format!("{}.app", identity.name),
        )
        .replace(
            &format!("\\{}\\", stable.name),
            &format!("\\{}\\", identity.name),
        )
}
/// Written beside the skill so Arrumo can tell its own copy from one someone else put there.
const MARKER: &str = ".installed-by-arrumo";
const CLI_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillState {
    Missing,
    Current,
    /// Arrumo's copy from another version.
    Outdated,
    /// A skill named arrumo that Arrumo didn't write.
    Other,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerState {
    Missing,
    Current,
    /// An arrumo server that runs another program, such as a build from source.
    Other,
    /// The agent CLI didn't answer.
    Unknown,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConnection {
    pub plugin_id: String,
    pub label: String,
    /// The agent CLI was found, so Arrumo can register the server.
    pub available: bool,
    pub skill: SkillState,
    pub skill_path: Option<String>,
    pub server: ServerState,
    /// What the agent prints for its current arrumo server, to show before replacing it.
    pub server_details: Option<String>,
}

fn connect_of(plugin: &AgentPlugin) -> Option<&AgentConnect> {
    plugin.connect.as_ref()
}

/// Every agent whose plugin says how to connect it, with what is already in place.
pub fn agent_connections(program: &Path) -> Vec<AgentConnection> {
    agent_plugins()
        .iter()
        .filter_map(|plugin| Some(status(plugin, connect_of(plugin)?, program)))
        .collect()
}

fn skill_folder(connect: &AgentConnect) -> Option<PathBuf> {
    let configured = connect
        .skills
        .home_env
        .as_deref()
        .and_then(std::env::var_os)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let home = configured.or_else(|| {
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .map(|home| home.join(&connect.skills.home))
    })?;
    Some(
        home.join(&connect.skills.directory)
            .join(crate::identity().agent_name),
    )
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn skill_state(folder: &Path) -> SkillState {
    if !folder.join("SKILL.md").exists() && !folder.join(MARKER).exists() {
        return SkillState::Missing;
    }
    let Ok(marker) = fs::read_to_string(folder.join(MARKER)) else {
        return SkillState::Other;
    };
    let current = fs::read_to_string(folder.join("SKILL.md"))
        .is_ok_and(|text| text == skill() && marker.trim() == digest(&skill()));
    if current {
        SkillState::Current
    } else {
        SkillState::Outdated
    }
}

fn arguments(template: &[String], program: &Path) -> Vec<std::ffi::OsString> {
    template
        .iter()
        .map(|arg| match arg.as_str() {
            "{name}" => crate::identity().agent_name.into(),
            "{program}" => program.as_os_str().to_owned(),
            other => other.into(),
        })
        .collect()
}

/// Runs the agent CLI without the mark of an Arrumo agent run, so its MCP check can start the
/// server. Returns whether it succeeded and what it printed.
fn run(executable: &Path, args: Vec<std::ffi::OsString>) -> io::Result<(bool, String)> {
    let directory = tempfile::tempdir()?;
    let mut command = crate::agent_cli::agent_command(executable);
    command
        .env_remove(crate::agent_cli::AGENT_RUN_MARK)
        .args(args)
        .current_dir(directory.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut process = command.launch()?;
    let mut stdout = process.stdout.take().expect("piped stdout");
    let reader = thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.by_ref().take(64 * 1024).read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + CLI_TIMEOUT;
    let status = loop {
        if let Some(status) = process.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = process.kill();
            let _ = process.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The agent didn't answer in time",
            ));
        }
        thread::sleep(Duration::from_millis(50));
    };
    Ok((status.success(), reader.join().unwrap_or_default()))
}

fn server_state(
    executable: &Path,
    connect: &AgentConnect,
    program: &Path,
) -> (ServerState, Option<String>) {
    match run(executable, arguments(&connect.mcp.get, program)) {
        Ok((false, _)) => (ServerState::Missing, None),
        Ok((true, printed)) if printed.contains(&*program.to_string_lossy()) => {
            (ServerState::Current, None)
        }
        Ok((true, printed)) => (ServerState::Other, Some(printed.trim().to_owned())),
        Err(_) => (ServerState::Unknown, None),
    }
}

fn status(plugin: &AgentPlugin, connect: &AgentConnect, program: &Path) -> AgentConnection {
    let folder = skill_folder(connect);
    let executable = find_agent_cli(plugin);
    let (server, server_details) = match &executable {
        Some(executable) => server_state(executable, connect, program),
        None => (ServerState::Unknown, None),
    };
    AgentConnection {
        plugin_id: plugin.id.clone(),
        label: plugin.label.clone(),
        available: executable.is_some(),
        skill: folder.as_deref().map_or(SkillState::Missing, skill_state),
        skill_path: folder.map(|folder| folder.join("SKILL.md").display().to_string()),
        server,
        server_details,
    }
}

fn unknown(plugin_id: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("No agent plugin {plugin_id} can be connected"),
    )
}

/// Installs this build's skill and registers `program` as the agent's arrumo MCP server. An
/// arrumo skill or server Arrumo didn't write is only replaced when `replace_other` is set.
pub fn connect_agent(
    plugin_id: &str,
    program: &Path,
    replace_other: bool,
) -> io::Result<AgentConnection> {
    let plugin = agent_plugin(plugin_id).ok_or_else(|| unknown(plugin_id))?;
    let connect = connect_of(plugin).ok_or_else(|| unknown(plugin_id))?;
    if !program.is_absolute() || !program.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "This build has no arrumo-workspaces program",
        ));
    }
    let executable = find_agent_cli(plugin).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} isn't installed", plugin.label),
        )
    })?;
    let before = status(plugin, connect, program);
    connect_from(
        plugin,
        connect,
        &executable,
        &before,
        program,
        replace_other,
    )
}

/// Brings an agent from the state it was seen in to this build's skill and MCP server.
fn connect_from(
    plugin: &AgentPlugin,
    connect: &AgentConnect,
    executable: &Path,
    before: &AgentConnection,
    program: &Path,
    replace_other: bool,
) -> io::Result<AgentConnection> {
    let blocked = |what: &str| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} already has an arrumo {what} that Arrumo didn't add",
                plugin.label
            ),
        )
    };
    if before.skill == SkillState::Other && !replace_other {
        return Err(blocked("skill"));
    }
    if matches!(before.server, ServerState::Other) && !replace_other {
        return Err(blocked("MCP server"));
    }
    if before.skill != SkillState::Current {
        let folder = skill_folder(connect).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "No home folder to install the skill in",
            )
        })?;
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("SKILL.md"), skill().as_bytes())?;
        fs::write(folder.join(MARKER), digest(&skill()))?;
    }
    if before.server != ServerState::Current {
        // Some agents refuse to add a name that exists, so an old entry goes first.
        if before.server != ServerState::Missing {
            let _ = run(executable, arguments(&connect.mcp.remove, program));
        }
        let (added, _) = run(executable, arguments(&connect.mcp.add, program))?;
        if !added {
            return Err(io::Error::other(format!(
                "{} didn't add the MCP server",
                plugin.label
            )));
        }
    }
    Ok(status(plugin, connect, program))
}

/// Whether Arrumo sets this agent up without asking: the agent is installed, something of
/// Arrumo's is missing or from another version, and nothing there was added by someone else. An
/// agent that didn't answer is left alone, since what it holds is unknown.
fn sets_up_unasked(seen: &AgentConnection) -> bool {
    let ready = seen.skill == SkillState::Current && seen.server == ServerState::Current;
    seen.available
        && !ready
        && seen.skill != SkillState::Other
        && matches!(seen.server, ServerState::Missing | ServerState::Current)
}

/// Installs or updates this build's skill and MCP server in every installed agent that needs it,
/// except those in `left_alone`, without replacing anything Arrumo didn't add. Returns the
/// plugins it changed.
pub fn keep_agents_connected(program: &Path, left_alone: &[String]) -> Vec<String> {
    if !program.is_absolute() || !program.is_file() {
        return Vec::new();
    }
    let mut changed = Vec::new();
    for plugin in agent_plugins() {
        let Some(connect) = connect_of(plugin) else {
            continue;
        };
        if left_alone.contains(&plugin.id) {
            continue;
        }
        let Some(executable) = find_agent_cli(plugin) else {
            continue;
        };
        let seen = status(plugin, connect, program);
        if sets_up_unasked(&seen)
            && connect_from(plugin, connect, &executable, &seen, program, false).is_ok()
        {
            changed.push(plugin.id.clone());
        }
    }
    changed
}

/// Removes the skill and MCP server Arrumo added, and leaves anything else in place.
pub fn disconnect_agent(plugin_id: &str, program: &Path) -> io::Result<AgentConnection> {
    let plugin = agent_plugin(plugin_id).ok_or_else(|| unknown(plugin_id))?;
    let connect = connect_of(plugin).ok_or_else(|| unknown(plugin_id))?;
    let before = status(plugin, connect, program);
    if matches!(before.skill, SkillState::Current | SkillState::Outdated)
        && let Some(folder) = skill_folder(connect)
    {
        fs::remove_file(folder.join("SKILL.md"))?;
        fs::remove_file(folder.join(MARKER))?;
        let _ = fs::remove_dir(&folder);
    }
    if before.server == ServerState::Current
        && let Some(executable) = find_agent_cli(plugin)
    {
        run(&executable, arguments(&connect.mcp.remove, program))?;
    }
    Ok(status(plugin, connect, program))
}

#[cfg(test)]
mod tests {
    use super::{skill as skill_text, *};

    #[test]
    fn the_skill_states_tell_arrumos_copy_from_others() {
        let folder = tempfile::tempdir().unwrap();
        let skill = folder.path().join("arrumo");
        assert_eq!(skill_state(&skill), SkillState::Missing);
        fs::create_dir(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "someone else's").unwrap();
        assert_eq!(skill_state(&skill), SkillState::Other);
        fs::write(skill.join(MARKER), digest("an older skill")).unwrap();
        assert_eq!(skill_state(&skill), SkillState::Outdated);
        fs::write(skill.join("SKILL.md"), skill_text().as_bytes()).unwrap();
        fs::write(skill.join(MARKER), digest(&skill_text())).unwrap();
        assert_eq!(skill_state(&skill), SkillState::Current);
    }

    #[test]
    fn only_arrumos_own_missing_or_old_setup_is_changed_unasked() {
        let seen = |available, skill, server| AgentConnection {
            plugin_id: "agent".into(),
            label: "Agent".into(),
            available,
            skill,
            skill_path: None,
            server,
            server_details: None,
        };
        use ServerState as Server;
        use SkillState as Skill;
        for (skill, server) in [
            (Skill::Missing, Server::Missing),
            (Skill::Outdated, Server::Current),
            (Skill::Current, Server::Missing),
            (Skill::Missing, Server::Current),
        ] {
            assert!(sets_up_unasked(&seen(true, skill, server)));
        }
        for (available, skill, server) in [
            (true, Skill::Current, Server::Current),
            (true, Skill::Other, Server::Missing),
            (true, Skill::Missing, Server::Other),
            (true, Skill::Outdated, Server::Unknown),
            (false, Skill::Missing, Server::Missing),
        ] {
            assert!(!sets_up_unasked(&seen(available, skill, server)));
        }
    }

    #[test]
    fn placeholders_are_only_replaced_as_whole_arguments() {
        let template =
            ["mcp", "add", "{name}", "--", "{program}", "mcp", "x{name}"].map(String::from);
        let program = Path::new("/opt/Arrumo AI/arrumo-workspaces");
        let args = arguments(&template, program);
        assert_eq!(
            args,
            [
                "mcp",
                "add",
                crate::identity().agent_name,
                "--",
                "/opt/Arrumo AI/arrumo-workspaces",
                "mcp",
                "x{name}"
            ]
            .map(std::ffi::OsString::from)
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_server_state_reads_what_the_agent_prints() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("arrumo-workspaces");
        fs::write(&program, "").unwrap();
        // Stands in for an agent CLI: `get` succeeds when a server file exists and prints it.
        let agent = folder.path().join("agent");
        let registered = folder.path().join("registered");
        fs::write(
            &agent,
            format!(
                "#!/bin/sh\n[ \"$1\" = get ] || exit 2\n[ -f {0} ] || exit 1\ncat {0}\n",
                registered.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&agent, fs::Permissions::from_mode(0o755)).unwrap();
        let connect: AgentConnect = serde_json::from_value(serde_json::json!({
            "skills": {"home": ".agent", "directory": "skills"},
            "mcp": {"add": ["add", "{name}", "{program}"], "remove": ["remove", "{name}"], "get": ["get", "{name}"]}
        }))
        .unwrap();
        assert_eq!(
            server_state(&agent, &connect, &program).0,
            ServerState::Missing
        );
        fs::write(&registered, format!("command: {}", program.display())).unwrap();
        assert_eq!(
            server_state(&agent, &connect, &program).0,
            ServerState::Current
        );
        fs::write(&registered, "command: /src/target/debug/arrumo-workspaces").unwrap();
        let (state, details) = server_state(&agent, &connect, &program);
        assert_eq!(state, ServerState::Other);
        assert!(details.unwrap().contains("target/debug"));
    }

    #[test]
    fn the_beta_skill_goes_by_the_beta_names() {
        let beta = skill_for(&crate::identity::BETA);
        assert!(beta.starts_with("---\nname: arrumo-beta\n"));
        assert!(beta.contains("\n# Arrumo Beta\n"));
        // Agents choose a skill by its description.
        assert!(beta.contains("description: Make and edit videos with Arrumo Beta, the beta of"));
        assert!(beta.contains(r#"{ "mcpServers": { "arrumo-beta": {"#));
        assert!(beta.contains("/usr/bin/arrumo-workspaces-beta"));
        assert!(beta.contains(
            "/Applications/Arrumo AI Video Editor Beta.app/Contents/MacOS/arrumo-workspaces-beta"
        ));
        assert!(beta.contains(r"\Arrumo AI Video Editor Beta\arrumo-workspaces-beta.exe"));
        // Nothing still points an agent at the stable app's programs or server.
        assert!(!beta.contains(r#""arrumo": {"#));
        assert!(!beta.contains("arrumo-workspaces.exe"));
        assert!(!beta.contains("arrumo-workspaces`"));
        assert!(!beta.contains("Arrumo AI Video Editor.app"));
    }

    /// The Claude Code plugin for the beta carries the skill the beta app installs. Run with
    /// `ARRUMO_WRITE_BETA_SKILL=1` to write it again after changing `skills/arrumo/SKILL.md`.
    #[test]
    fn the_beta_plugin_carries_the_beta_skill() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../agent-plugin-beta/skills/arrumo-beta/SKILL.md");
        let beta = skill_for(&crate::identity::BETA);
        if std::env::var_os("ARRUMO_WRITE_BETA_SKILL").is_some() {
            fs::write(&path, &beta).unwrap();
        }
        assert_eq!(
            fs::read_to_string(&path).unwrap().replace("\r\n", "\n"),
            beta,
            "Run this test with ARRUMO_WRITE_BETA_SKILL=1 to update agent-plugin-beta"
        );
    }

    #[test]
    fn the_bundled_skill_is_the_repository_skill() {
        assert!(ARRUMO_SKILL.starts_with("---\n"));
        assert!(ARRUMO_SKILL.contains("name: arrumo"));
        // The Claude Code plugin carries a copy: Git on Windows checks links out as text.
        assert_eq!(
            include_str!("../../../agent-plugin/skills/arrumo/SKILL.md"),
            ARRUMO_SKILL,
            "Copy skills/arrumo/SKILL.md to agent-plugin/skills/arrumo/SKILL.md"
        );
    }
}
