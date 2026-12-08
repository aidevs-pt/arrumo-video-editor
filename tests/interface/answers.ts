import type { Answer } from "./harness";

/** A launch with nothing to say: tools found, no copy offer, no update, no announcement. */
export function quietLaunch(): Record<string, Answer> {
  return {
    launch_ready: null,
    media_tools_status: { ffmpeg: true, ffprobe: true },
    stable_copy_offer: null,
    pending_announcement: null,
    pending_plugin_tour: [],
    "plugin:window|set_theme": null,
    "plugin:window|set_background_color": null,
    "plugin:deep-link|get_current": null,
    update_status: { enabled: false, version: "0.0.0", store: false, channel: "stable" },
    system_notices: { latest: 0, enabled: false, notices: [] },
    list_plugin_catalog: [],
    list_workspaces: [],
  };
}

/** A launch into one workspace that holds nothing yet, with no agent chosen. */
export function emptyStudio(name = "Studio"): Record<string, Answer> {
  return {
    ...quietLaunch(),
    list_workspaces: [{ id: 1, name, color: "#138778", icon: "mic", imageAssetId: null }],
    get_agent_settings: { app_provider: null, workspace_override: null, effective_provider: null, source: null },
    list_agent_plugins: [],
    running_agent_work: [],
    provider_usage: [],
    list_profiles: [],
    get_workspace_context: null,
    list_generation_runs: [],
    list_scheduled_outputs: [],
    generation_inbox: { reviews: [], completions: [] },
    pending_media_requests: [],
    read_notification_settings: false,
    read_privacy_settings: { usageData: false, crashReports: false, usageAvailable: false, crashAvailable: false },
  };
}
