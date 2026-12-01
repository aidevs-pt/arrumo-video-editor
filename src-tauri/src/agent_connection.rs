use serde::Serialize;

/// Where an agent finds the `arrumo-workspaces` program installed beside the app.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConnection {
    /// `None` in development builds and AppImages, whose files live in a mount that disappears
    /// when the app closes.
    program: Option<String>,
    app_image: bool,
}

#[tauri::command]
pub fn agent_connection() -> AgentConnection {
    let app_image = std::env::var_os("APPIMAGE").is_some();
    let name = format!("arrumo-workspaces{}", std::env::consts::EXE_SUFFIX);
    let program = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(&name)))
        .filter(|program| !app_image && program.is_file())
        .map(|program| program.display().to_string());
    AgentConnection { program, app_image }
}
