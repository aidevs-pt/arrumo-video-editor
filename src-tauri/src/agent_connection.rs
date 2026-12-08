use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use arrumo_workspaces::AgentConnection as AgentSetup;
use serde::Serialize;
use tauri::{AppHandle, Manager};

/// Where an agent finds the `arrumo-workspaces` program installed beside the app.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConnection {
    /// `None` in development builds and AppImages, whose files live in a mount that disappears
    /// when the app closes.
    program: Option<String>,
    /// The name this copy's MCP server goes by, which differs between the stable app and the beta.
    server: &'static str,
    app_image: bool,
    version: &'static str,
}

fn installed_program() -> Option<PathBuf> {
    if std::env::var_os("APPIMAGE").is_some() {
        return None;
    }
    let name = arrumo_workspaces::identity().program("arrumo-workspaces");
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(&name)))
        .filter(|program| program.is_file())
}

#[tauri::command]
pub fn agent_connection() -> AgentConnection {
    AgentConnection {
        program: installed_program().map(|program| program.display().to_string()),
        server: arrumo_workspaces::identity().agent_name,
        app_image: std::env::var_os("APPIMAGE").is_some(),
        version: env!("CARGO_PKG_VERSION"),
    }
}

/// The agents whose setup the creator removed, one plugin per line: Arrumo doesn't set those up
/// again by itself.
const LEFT_ALONE: &str = "agents-left-alone";

/// One change to the agents' settings at a time.
static CHANGING: Mutex<()> = Mutex::new(());

fn left_alone(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().app_local_data_dir().ok()?.join(LEFT_ALONE))
}

fn read_left_alone(file: &Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn leave_alone(app: &AppHandle, plugin_id: &str, leave: bool) {
    let Some(file) = left_alone(app) else {
        return;
    };
    let mut plugins = read_left_alone(&file);
    plugins.retain(|plugin| plugin != plugin_id);
    if leave {
        plugins.push(plugin_id.to_owned());
    }
    let _ = std::fs::write(file, plugins.join("\n"));
}

/// Once the interface is up, installs or updates Arrumo's skill and MCP server in the agents on
/// this computer, so nobody has to do it in Settings. Builds from source and AppImages are
/// skipped: their program isn't in a lasting place.
pub fn keep_set_up(app: AppHandle) {
    if cfg!(debug_assertions) {
        return;
    }
    let Some(program) = installed_program() else {
        return;
    };
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        let skipped = left_alone(&app)
            .map(|file| read_left_alone(&file))
            .unwrap_or_default();
        let _changing = CHANGING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        arrumo_workspaces::keep_agents_connected(&program, &skipped);
    });
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce(PathBuf) -> std::io::Result<T> + Send + 'static,
) -> Result<T, String> {
    let program = installed_program().ok_or("This build has no arrumo-workspaces program")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _changing = CHANGING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        work(program)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

/// The agents whose plugins can set them up, with the skill and MCP server each already has.
#[tauri::command]
pub async fn agent_setups() -> Result<Vec<AgentSetup>, String> {
    blocking(|program| Ok(arrumo_workspaces::agent_connections(&program))).await
}

#[tauri::command]
pub async fn set_up_agent(
    plugin_id: String,
    replace_other: bool,
    app: AppHandle,
) -> Result<AgentSetup, String> {
    let id = plugin_id.clone();
    let setup = blocking(move |program| {
        arrumo_workspaces::connect_agent(&plugin_id, &program, replace_other)
    })
    .await?;
    leave_alone(&app, &id, false);
    Ok(setup)
}

/// Removes Arrumo from an agent and remembers it, so it isn't set up again at the next launch.
#[tauri::command]
pub async fn remove_agent_setup(plugin_id: String, app: AppHandle) -> Result<AgentSetup, String> {
    let id = plugin_id.clone();
    let setup =
        blocking(move |program| arrumo_workspaces::disconnect_agent(&plugin_id, &program)).await?;
    leave_alone(&app, &id, true);
    Ok(setup)
}
