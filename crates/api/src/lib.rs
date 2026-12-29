//! Typed UI interface (`docs/ARCHITECTURE.md` §5): pure data types, all
//! `serde`, shared by GUI, CLI and a future IPC surface.
//!
//! * [`Command`] — start something in the engine; returns a [`TaskId`]
//!   immediately, results and progress arrive as [`Event`]s.
//! * [`Query`] — synchronous lookups.
//! * [`Event`] — engine → UI notifications.
//!
//! Validation lives in the engine. The UI may pre-validate for UX, but the
//! engine is the authority.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Opaque identifier of an async engine task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TaskId(pub u64);

/// Identifies an instance by its folder name (Prism's instance id).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct InstanceId(pub String);

impl InstanceId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for InstanceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

// ---------------------------------------------------------------------------
// Commands (UI → engine, async; ack via [`Event::TaskStarted`])
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Command {
    /// Launch an instance (offline name given, or the default account).
    LaunchInstance {
        id: InstanceId,
        #[serde(default)]
        player: Option<String>,
    },
    /// Create a vanilla instance (INST-05).
    CreateInstance(CreateInstance),
    /// Kill the running game of an instance.
    StopInstance {
        id: InstanceId,
    },
    /// Save the instance list grouping (`instgroups.json`).
    SaveGroups,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateInstance {
    /// Folder name (Prism's instance id, the dir under `instances/`).
    pub id: String,
    pub name: String,
    pub group: Option<String>,
    /// `net.minecraft` component version, e.g. `1.21.4`.
    pub minecraft_version: String,
}

// ---------------------------------------------------------------------------
// Queries (UI → engine, synchronous)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Query {
    /// Every discovered instance with its status.
    ListInstances,
    /// One instance's details (settings, components, play time).
    InstanceDetails(InstanceId),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstanceSummary {
    pub id: InstanceId,
    pub name: String,
    pub group: Option<String>,
    /// Icon key (`iconKey` in `instance.cfg`).
    pub icon_key: String,
    pub status: InstanceStatus,
    pub last_launch_ms: Option<i64>,
    pub total_played_secs: i64,
    pub last_played_secs: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum InstanceStatus {
    /// Nothing running, profile fine.
    Idle,
    /// A launch is in progress.
    Launching,
    /// The game process runs.
    Running,
    /// The last launch crashed (`Game crashed.`).
    Crashed,
}

// ---------------------------------------------------------------------------
// Events (engine → UI)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Event {
    /// A command was accepted; progress and the result follow under this id.
    TaskStarted {
        task: TaskId,
    },
    /// Progress of a running task (0..=100).
    TaskProgress {
        task: TaskId,
        percent: u8,
    },
    /// The task finished (ok = no error).
    TaskFinished {
        task: TaskId,
        ok: bool,
    },
    /// A plain status line for the console (launcher's own log).
    LauncherLine {
        level: MessageLevel,
        text: String,
    },
    /// Parsed game output for an instance's console.
    GameLogLines {
        id: InstanceId,
        lines: Vec<LogLine>,
    },
    /// An instance's state changed (started running, crashed, …).
    InstanceChanged {
        id: InstanceId,
    },
    /// The instance list changed (create/remove/rename/status).
    InstancesChanged,
}

/// One parsed console line (see `bora-launch::logparse`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    pub text: String,
    pub level: MessageLevel,
}

/// Console message level (Prism's `MessageLevel`; see `docs/FEATURE_PARITY.md`
/// LOG-01). Serde form matches the C++ enum's names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageLevel {
    #[serde(rename = "UNKNOWN")]
    Unknown,
    #[serde(rename = "STDOUT")]
    StdOut,
    #[serde(rename = "STDERR")]
    StdErr,
    #[serde(rename = "LAUNCHER")]
    Launcher,
    #[serde(rename = "TRACE")]
    Trace,
    #[serde(rename = "DEBUG")]
    Debug,
    #[serde(rename = "INFO")]
    Info,
    #[serde(rename = "MESSAGE")]
    Message,
    #[serde(rename = "WARNING")]
    Warning,
    #[serde(rename = "ERROR")]
    Error,
    #[serde(rename = "FATAL")]
    Fatal,
}

// ---------------------------------------------------------------------------
// Answers to queries (engine → UI, synchronous)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum QueryResult {
    Instances(Vec<InstanceSummary>),
    Details(InstanceDetails),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstanceDetails {
    pub id: InstanceId,
    pub name: String,
    /// Raw `instance.cfg` values as written (compat surface, C!).
    pub settings: BTreeMap<String, String>,
    /// `mmc-pack.json` components (uid + version).
    pub components: Vec<ComponentSummary>,
    /// Absolute instance root.
    pub root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentSummary {
    pub uid: String,
    pub version: String,
    pub important: bool,
    pub disabled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_events_roundtrip_through_json() {
        // The same wire format must work for GUI-internal, CLI and IPC use.
        let cmd = Command::LaunchInstance { id: InstanceId("inst".into()), player: Some("Steve".into()) };
        let json = serde_json::to_string(&cmd).unwrap();
        assert_eq!(json, r#"{"type":"launch-instance","id":"inst","player":"Steve"}"#);
        assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);

        let cmd = Command::CreateInstance(CreateInstance {
            id: "vanilla".into(),
            name: "Vanilla".into(),
            group: Some("Vanilla".into()),
            minecraft_version: "1.21.4".into(),
        });
        let json = serde_json::to_string(&cmd).unwrap();
        assert_eq!(
            json,
            r#"{"type":"create-instance","id":"vanilla","name":"Vanilla","group":"Vanilla","minecraft_version":"1.21.4"}"#
        );
        assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);

        let ev = Event::GameLogLines {
            id: InstanceId("inst".into()),
            lines: vec![LogLine { text: "boom".into(), level: MessageLevel::Error }],
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(
            json,
            r#"{"type":"game-log-lines","id":"inst","lines":[{"text":"boom","level":"ERROR"}]}"#
        );
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), ev);

        let ev = Event::TaskProgress { task: TaskId(7), percent: 50 };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(json, r#"{"type":"task-progress","task":7,"percent":50}"#);
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), ev);

        let sum = QueryResult::Instances(vec![InstanceSummary {
            id: InstanceId("inst".into()),
            name: "Instance 000".into(),
            group: None,
            icon_key: "default".into(),
            status: InstanceStatus::Idle,
            last_launch_ms: None,
            total_played_secs: 0,
            last_played_secs: 0,
        }]);
        let json = serde_json::to_string(&sum).unwrap();
        assert!(json.contains(r#""status":{"type":"idle"}"#));
        assert_eq!(serde_json::from_str::<QueryResult>(&json).unwrap(), sum);
    }
}