use arrumo_workspaces::{OrReport, ProductionStage, WorkspaceStore};
use tauri::{AppHandle, Manager, path::BaseDirectory};

#[tauri::command]
pub async fn process_desktop_media_stage(
    workspace_id: i64,
    run_id: i64,
    stage: ProductionStage,
    app: AppHandle,
) -> Result<bool, &'static str> {
    tauri::async_runtime::spawn_blocking(move || {
        let database = app
            .path()
            .app_local_data_dir()
            .or_report("store_unavailable")?
            .join("workspaces.sqlite");
        let store = WorkspaceStore::open(&database).or_report("store_unavailable")?;
        // Verifying before every format has its subtitles would fail the run; ask for them.
        if stage == ProductionStage::VerifyDelivery
            && !store
                .delivery_files_missing(&database, workspace_id, run_id)
                .or_report("media_stage_failed")?
                .is_empty()
        {
            return Err("delivery_files_missing");
        }
        store
            .process_media_stage_at(&database, workspace_id, run_id, stage)
            .map(|work| work.is_some())
            .or_report("media_stage_failed")
    })
    .await
    .or_report("media_stage_failed")?
}

/// Whether a video queued now could generate its subtitles automatically.
#[tauri::command]
pub async fn subtitle_provider_ready(
    workspace_id: i64,
    transcription_order: Option<Vec<String>>,
    app: AppHandle,
) -> Result<bool, &'static str> {
    tauri::async_runtime::spawn_blocking(move || {
        let database = app
            .path()
            .app_local_data_dir()
            .or_report("store_unavailable")?
            .join("workspaces.sqlite");
        WorkspaceStore::open(&database)
            .or_report("store_unavailable")?
            .subtitle_provider_ready(workspace_id, transcription_order)
            .or_report("provider_check_failed")
    })
    .await
    .or_report("provider_check_failed")?
}

#[tauri::command]
pub async fn generate_delivery_subtitles(
    workspace_id: i64,
    run_id: i64,
    format_id: i64,
    app: AppHandle,
) -> Result<usize, &'static str> {
    tauri::async_runtime::spawn_blocking(move || {
        let database = app
            .path()
            .app_local_data_dir()
            .or_report("store_unavailable")?
            .join("workspaces.sqlite");
        WorkspaceStore::open(&database)
            .or_report("store_unavailable")?
            .generate_delivery_subtitles(&database, workspace_id, run_id, format_id)
            .or_report("subtitle_generation_failed")
    })
    .await
    .or_report("subtitle_generation_failed")?
}

#[tauri::command]
pub async fn import_delivery_subtitles(
    workspace_id: i64,
    run_id: i64,
    format_id: i64,
    picker_title: String,
    app: AppHandle,
) -> Result<bool, &'static str> {
    use tauri_plugin_dialog::DialogExt;

    tauri::async_runtime::spawn_blocking(move || {
        let database = app
            .path()
            .app_local_data_dir()
            .or_report("store_unavailable")?
            .join("workspaces.sqlite");
        let store = WorkspaceStore::open(&database).or_report("store_unavailable")?;
        let Some(source) = app
            .dialog()
            .file()
            .set_title(picker_title)
            .add_filter("SRT", &["srt"])
            .blocking_pick_file()
        else {
            return Ok(false);
        };
        let source = source.into_path().or_report("subtitle_import_failed")?;
        store
            .import_delivery_subtitles(&database, workspace_id, run_id, format_id, &source)
            .or_report("subtitle_import_failed")?;
        Ok(true)
    })
    .await
    .or_report("subtitle_import_failed")?
}

#[tauri::command]
pub async fn submit_desktop_motion_artifacts(
    workspace_id: i64,
    run_id: i64,
    artifacts: Vec<arrumo_workspaces::MotionArtifact>,
    app: AppHandle,
) -> Result<bool, &'static str> {
    tauri::async_runtime::spawn_blocking(move || {
        let database = app
            .path()
            .app_local_data_dir()
            .or_report("store_unavailable")?
            .join("workspaces.sqlite");
        WorkspaceStore::open(&database)
            .or_report("store_unavailable")?
            .publish_queued_motion_artifacts(&database, workspace_id, run_id, &artifacts)
            .map(|result| result.is_some())
            .map_err(|error| -> Box<dyn std::error::Error> { error })
            .or_report("motion_artifacts_failed")
    })
    .await
    .or_report("motion_artifacts_failed")?
}

pub(crate) fn desktop_motion_worker(app: &AppHandle) -> Option<std::path::PathBuf> {
    let resource = app
        .path()
        .resolve(
            "motion-worker/tools/run_motion_package.py",
            BaseDirectory::Resource,
        )
        .ok();
    arrumo_workspaces::configured_motion_worker(resource)
}

#[tauri::command]
pub fn desktop_motion_renderer_available(app: AppHandle) -> bool {
    desktop_motion_worker(&app).is_some()
}

#[tauri::command]
pub async fn render_desktop_run_motion(
    workspace_id: i64,
    run_id: i64,
    plugin_id: String,
    digest: String,
    app: AppHandle,
) -> Result<i64, &'static str> {
    tauri::async_runtime::spawn_blocking(move || {
        let worker = desktop_motion_worker(&app).ok_or("motion_renderer_unavailable")?;
        let database = app
            .path()
            .app_local_data_dir()
            .or_report("store_unavailable")?
            .join("workspaces.sqlite");
        WorkspaceStore::open(&database)
            .or_report("store_unavailable")?
            .render_run_motion_with_worker(
                &database,
                workspace_id,
                run_id,
                &plugin_id,
                &digest,
                &worker,
            )
            .or_report("motion_renderer_failed")
    })
    .await
    .or_report("motion_renderer_failed")?
}
