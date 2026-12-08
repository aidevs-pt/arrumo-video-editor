use std::path::PathBuf;

use arrumo_workspaces::AgentConnection as AgentSetup;
use serde::Serialize;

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

async fn blocking<T: Send + 'static>(
    work: impl FnOnce(PathBuf) -> std::io::Result<T> + Send + 'static,
) -> Result<T, String> {
    let program = installed_program().ok_or("This build has no arrumo-workspaces program")?;
    tauri::async_runtime::spawn_blocking(move || work(program))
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
pub async fn set_up_agent(plugin_id: String, replace_other: bool) -> Result<AgentSetup, String> {
    blocking(move |program| arrumo_workspaces::connect_agent(&plugin_id, &program, replace_other))
        .await
}

#[tauri::command]
pub async fn remove_agent_setup(plugin_id: String) -> Result<AgentSetup, String> {
    blocking(move |program| arrumo_workspaces::disconnect_agent(&plugin_id, &program)).await
}
