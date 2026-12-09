use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSettingKind {
    String,
    Boolean,
    Integer,
    Secret,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSettingScope {
    App,
    Workspace,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSetting {
    pub id: String,
    pub label: String,
    pub description: String,
    pub kind: PluginSettingKind,
    pub scope: PluginSettingScope,
    pub required: bool,
    /// For string settings, the only values allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    /// The value used when neither the app nor the workspace sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
    /// An https page explaining where to get the value, such as a provider's API key page (schema 10).
    #[serde(default, rename = "helpUrl", skip_serializing_if = "Option::is_none")]
    pub help_url: Option<String>,
    /// A caution shown while a boolean setting is on (schema 14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// A boolean setting that, while on, makes this one irrelevant, so it is hidden (schema 14).
    #[serde(
        default,
        rename = "hiddenWhen",
        skip_serializing_if = "Option::is_none"
    )]
    pub hidden_when: Option<String>,
    /// For free string settings, values the editor offers as presets, such as model names
    /// (schema 15). Any other value is still allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestions: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCode {
    #[serde(
        default,
        deserialize_with = "crate::plugin_catalog::deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub backend: Option<PluginBackend>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frontend: Vec<PluginSurface>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginBackend {
    pub component: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<PluginPermission>,
    /// What the backend asks of the sandbox beyond the defaults (schema 20).
    #[serde(
        default,
        deserialize_with = "crate::plugin_catalog::deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandbox: Option<PluginSandbox>,
}

/// Each key is a request the app checks at install. Nothing here is asked of the creator: it
/// touches only the plugin's own data and is bounded by the app.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSandbox {
    #[serde(
        default,
        deserialize_with = "crate::plugin_catalog::deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub limits: Option<SandboxLimits>,
    /// Lets the backend import the plugin's own key-value store.
    #[serde(
        default,
        deserialize_with = "crate::plugin_catalog::deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub store: Option<SandboxStore>,
    /// Gives the backend a folder of its own, as its current folder.
    #[serde(
        default,
        deserialize_with = "crate::plugin_catalog::deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub files: Option<SandboxFiles>,
}

/// Limits for one call, in place of the ones every other plugin gets.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxLimits {
    #[serde(
        default,
        rename = "memoryMiB",
        deserialize_with = "crate::plugin_catalog::deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub memory_mib: Option<u32>,
    /// The backend's own time; what it waits for the app is not counted.
    #[serde(
        default,
        deserialize_with = "crate::plugin_catalog::deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub seconds: Option<u32>,
    /// What the folder of `files` may keep.
    #[serde(
        default,
        rename = "scratchMiB",
        deserialize_with = "crate::plugin_catalog::deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub scratch_mib: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxStore {}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxFiles {}

impl PluginSandbox {
    pub const MAX_MEMORY_MIB: u32 = 256;
    /// Under the two minutes a plugin job is claimed for, which nothing renews yet.
    pub const MAX_SECONDS: u32 = 60;

    pub const MAX_SCRATCH_MIB: u32 = 1024;
    /// What the folder of `files` may keep when no size is declared.
    pub const SCRATCH_MIB: u32 = 64;
    /// The schema version that first allows each key.
    const SINCE: u32 = 20;
    const FILES_SINCE: u32 = 21;

    /// A request over a maximum is refused, never lowered, so what a creator reads is what runs.
    pub(crate) fn valid(&self, schema_version: u32) -> bool {
        let limits = self.limits.as_ref();
        let scratch = limits.and_then(|limits| limits.scratch_mib);
        let since = if self.files.is_some() || scratch.is_some() {
            Self::FILES_SINCE
        } else {
            Self::SINCE
        };
        schema_version >= since
            // A size for a folder the backend did not ask for.
            && (scratch.is_none() || self.files.is_some())
            && limits.is_none_or(|limits| {
                let within =
                    |value: Option<u32>, maximum| value.is_none_or(|v| (1..=maximum).contains(&v));
                (limits.memory_mib.is_some() || limits.seconds.is_some() || scratch.is_some())
                    && within(limits.memory_mib, Self::MAX_MEMORY_MIB)
                    && within(limits.seconds, Self::MAX_SECONDS)
                    && within(scratch, Self::MAX_SCRATCH_MIB)
            })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum PluginPermission {
    WorkspaceContextRead,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSurface {
    pub id: String,
    pub title: String,
    pub document: String,
    pub placement: PluginSurfacePlacement,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<PluginPermission>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSurfacePlacement {
    Settings,
    Workspace,
    CompletedVideo,
}

impl PluginCode {
    pub(crate) fn entrypoints(&self) -> impl Iterator<Item = &str> {
        self.backend
            .iter()
            .map(|backend| backend.component.as_str())
            .chain(
                self.frontend
                    .iter()
                    .map(|surface| surface.document.as_str()),
            )
    }
}

pub(crate) fn valid_code_path(path: &str, extension: &str) -> bool {
    path.len() <= 240
        && path.ends_with(extension)
        && path.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginAction {
    pub id: String,
    pub label: String,
    pub description: String,
    pub scope: PluginActionScope,
    /// What the creator fills in (schema 9). The host builds the action's input object from
    /// these, keyed by input ID; without inputs the action takes a raw JSON object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<ActionInput>,
    /// Where the app offers the action besides Settings (schema 9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placements: Vec<ActionPlacement>,
    /// Events that run the action on their own (schema 9), each only while the boolean
    /// setting it names is on for the workspace.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<ActionHook>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionHook {
    pub event: HookEvent,
    /// A boolean setting of the same plugin. The hook runs only when it resolves to `true`.
    pub enabled_by: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HookEvent {
    /// A video finished and its delivery files were verified. The action receives
    /// `{"event": "video-completed", "video": {…}}` instead of form inputs.
    VideoCompleted,
    /// A generation attempt failed. The action receives `{"event": "generation-failed",
    /// "video": {"runId", "title", "profile", "attempt", "problem"}}`.
    GenerationFailed,
    /// A finished output's planned publish date arrived. The action receives the
    /// `video-completed` shape with `"event": "publish-date-reached"` and only that output.
    PublishDateReached,
}

impl HookEvent {
    pub fn name(self) -> &'static str {
        match self {
            Self::VideoCompleted => "video-completed",
            Self::GenerationFailed => "generation-failed",
            Self::PublishDateReached => "publish-date-reached",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionInput {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub kind: ActionInputKind,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

/// How an input is asked for. `subtitles` lets the creator pick a subtitle track of the
/// video in view (or paste or open an SRT file elsewhere) and passes its text; `language` is a
/// language tag picked from a list; `json` is structured data typed or pasted by hand.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionInputKind {
    Text,
    LongText,
    Number,
    Boolean,
    Choice,
    Language,
    Subtitles,
    Json,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActionPlacement {
    /// Beside a draft while it is being written.
    Draft,
    /// On a video's generation page.
    Generation,
    /// On a finished video.
    CompletedVideo,
}

impl PluginAction {
    pub(crate) fn valid_form(&self) -> bool {
        let mut ids = std::collections::HashSet::new();
        let mut places = std::collections::HashSet::new();
        let text =
            |value: &str, max: usize| !value.trim().is_empty() && value.chars().count() <= max;
        self.inputs.len() <= 16
            && self.inputs.iter().all(|input| {
                crate::plugin_catalog::identifier(&input.id)
                    && ids.insert(input.id.as_str())
                    && text(&input.label, 80)
                    && input.description.chars().count() <= 300
                    && if input.kind == ActionInputKind::Choice {
                        (1..=32).contains(&input.choices.len())
                            && input.choices.iter().all(|choice| text(choice, 80))
                    } else {
                        input.choices.is_empty()
                    }
            })
            && self.placements.iter().all(|place| places.insert(*place))
    }

    /// Hooks are workspace actions, one per event, each switched by a declared boolean setting.
    pub(crate) fn valid_hooks(&self, settings: &[crate::PluginSetting]) -> bool {
        let mut events = std::collections::HashSet::new();
        self.hooks.is_empty()
            || self.scope == PluginActionScope::Workspace
                && self.hooks.iter().all(|hook| {
                    events.insert(hook.event)
                        && settings.iter().any(|setting| {
                            setting.id == hook.enabled_by
                                && setting.kind == crate::PluginSettingKind::Boolean
                        })
                })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginActionScope {
    App,
    Workspace,
}

#[cfg(test)]
mod action_form_tests {
    use super::*;

    fn action(extra: serde_json::Value) -> PluginAction {
        let mut value = serde_json::json!({
            "id": "translate", "label": "Translate", "description": "Translate subtitles.",
            "scope": "workspace"
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn action_inputs_and_placements_are_checked() {
        let good = action(serde_json::json!({
            "inputs": [
                {"id": "subtitles", "label": "Subtitles", "kind": "subtitles", "required": true},
                {"id": "tone", "label": "Tone", "kind": "choice", "choices": ["formal", "casual"]},
                {"id": "language", "label": "Language", "kind": "language"}
            ],
            "placements": ["completed-video", "draft"]
        }));
        assert!(good.valid_form());
        for bad in [
            serde_json::json!({"inputs": [
                {"id": "a", "label": "A", "kind": "text"}, {"id": "a", "label": "B", "kind": "text"}
            ]}),
            serde_json::json!({"inputs": [{"id": "a", "label": "A", "kind": "choice"}]}),
            serde_json::json!({"inputs": [{"id": "a", "label": "A", "kind": "text", "choices": ["x"]}]}),
            serde_json::json!({"inputs": [{"id": "Bad id", "label": "A", "kind": "text"}]}),
            serde_json::json!({"inputs": [{"id": "a", "label": " ", "kind": "text"}]}),
            serde_json::json!({"placements": ["draft", "draft"]}),
        ] {
            assert!(!action(bad.clone()).valid_form(), "{bad}");
        }
        let unknown = serde_json::from_value::<PluginAction>(serde_json::json!({
            "id": "a", "label": "A", "description": "A", "scope": "app", "placements": ["timeline"]
        }));
        assert!(unknown.is_err(), "unknown places are refused");
    }

    #[test]
    fn hooks_need_a_workspace_action_and_a_boolean_switch() {
        let settings: Vec<crate::PluginSetting> = serde_json::from_value(serde_json::json!([
            {"id": "auto-upload", "label": "Upload when ready", "description": "Upload each finished video.",
             "kind": "boolean", "scope": "workspace", "required": false},
            {"id": "channel", "label": "Channel", "description": "Channel name.",
             "kind": "string", "scope": "workspace", "required": false}
        ]))
        .unwrap();
        let hook = |setting: &str| serde_json::json!({"hooks": [{"event": "video-completed", "enabledBy": setting}]});
        assert!(action(hook("auto-upload")).valid_hooks(&settings));
        assert!(
            !action(hook("channel")).valid_hooks(&settings),
            "the switch is boolean"
        );
        assert!(!action(hook("missing")).valid_hooks(&settings));
        let mut app = action(hook("auto-upload"));
        app.scope = PluginActionScope::App;
        assert!(!app.valid_hooks(&settings), "hooks run in a workspace");
        let twice = action(serde_json::json!({"hooks": [
            {"event": "video-completed", "enabledBy": "auto-upload"},
            {"event": "video-completed", "enabledBy": "auto-upload"}
        ]}));
        assert!(!twice.valid_hooks(&settings));
    }
}
