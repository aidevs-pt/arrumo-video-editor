use arrumo_workspaces::{AssetProfileShare, OrReport, Profile, ProfileAsset, store_unavailable};
use tauri::State;

use crate::Store;

#[tauri::command]
pub async fn set_profile_description(
    workspace_id: i64,
    profile_id: i64,
    description: String,
    store: State<'_, Store>,
) -> Result<Profile, &'static str> {
    store
        .lock()
        .map_err(store_unavailable)?
        .set_profile_description(workspace_id, profile_id, &description)
        .or_report("profile_description_failed")
}

#[tauri::command]
pub async fn set_profile_format_context(
    workspace_id: i64,
    profile_id: i64,
    format_id: i64,
    markdown: String,
    store: State<'_, Store>,
) -> Result<(), &'static str> {
    store
        .lock()
        .map_err(store_unavailable)?
        .set_profile_format_context(workspace_id, profile_id, format_id, &markdown)
        .or_report("profile_format_context_failed")
}

#[tauri::command]
pub async fn list_profile_assets(
    workspace_id: i64,
    profile_id: i64,
    store: State<'_, Store>,
) -> Result<Vec<ProfileAsset>, &'static str> {
    store
        .lock()
        .map_err(store_unavailable)?
        .list_profile_assets(workspace_id, profile_id)
        .or_report("profile_assets_failed")
}

#[tauri::command]
pub async fn list_asset_profile_shares(
    workspace_id: i64,
    asset_id: i64,
    store: State<'_, Store>,
) -> Result<Vec<AssetProfileShare>, &'static str> {
    store
        .lock()
        .map_err(store_unavailable)?
        .list_asset_profile_shares(workspace_id, asset_id)
        .or_report("asset_shares_failed")
}

#[tauri::command]
pub async fn share_asset_with_profile(
    workspace_id: i64,
    asset_id: i64,
    profile_id: i64,
    format_id: Option<i64>,
    store: State<'_, Store>,
) -> Result<(), &'static str> {
    store
        .lock()
        .map_err(store_unavailable)?
        .share_asset_with_profile(workspace_id, asset_id, profile_id, format_id)
        .or_report("asset_share_failed")
}

#[tauri::command]
pub async fn unshare_asset_from_profile(
    workspace_id: i64,
    asset_id: i64,
    profile_id: i64,
    format_id: Option<i64>,
    store: State<'_, Store>,
) -> Result<bool, &'static str> {
    store
        .lock()
        .map_err(store_unavailable)?
        .unshare_asset_from_profile(workspace_id, asset_id, profile_id, format_id)
        .or_report("asset_unshare_failed")
}
