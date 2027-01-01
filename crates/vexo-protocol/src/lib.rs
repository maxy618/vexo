use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

pub const THEME_NAMES: &[&str] = &[
    "aurora",
    "nord",
    "tokyo-night",
    "catppuccin",
    "gruvbox",
    "monochrome",
    "dracula",
    "one-dark",
    "solarized-dark",
    "kanagawa",
    "rose-pine",
    "everforest",
    "ayu-mirage",
    "monokai-pro",
    "github-dark",
    "synthwave-84",
];

pub fn canonical_theme_name(input: &str) -> Option<&'static str> {
    match input.trim().to_ascii_lowercase().as_str() {
        "aurora" => Some("aurora"),
        "nord" => Some("nord"),
        "tokyo-night" | "tokyonight" => Some("tokyo-night"),
        "catppuccin" | "catppuccin-mocha" => Some("catppuccin"),
        "gruvbox" => Some("gruvbox"),
        "monochrome" | "mono" => Some("monochrome"),
        "dracula" => Some("dracula"),
        "one-dark" | "onedark" => Some("one-dark"),
        "solarized-dark" | "solarized" => Some("solarized-dark"),
        "kanagawa" | "kanagawa-wave" => Some("kanagawa"),
        "rose-pine" | "rosepine" | "rose_pine" => Some("rose-pine"),
        "everforest" => Some("everforest"),
        "ayu-mirage" | "ayu" => Some("ayu-mirage"),
        "monokai-pro" | "monokai" => Some("monokai-pro"),
        "github-dark" | "github" => Some("github-dark"),
        "synthwave-84" | "synthwave" => Some("synthwave-84"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EffortLevel {
    Off,
    Low,
    #[default]
    Medium,
    High,
    XHigh,
}

impl EffortLevel {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" => Some(Self::Off),
            "low" | "minimal" => Some(Self::Low),
            "medium" | "med" | "default" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" | "max" => Some(Self::XHigh),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Low,
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::XHigh,
            Self::XHigh => Self::Off,
        }
    }

    pub fn all() -> &'static [EffortLevel] {
        &[
            EffortLevel::Off,
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::XHigh,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfirmMode {
    #[default]
    Auto,
    All,
    None,
}

impl ConfirmMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "all" | "safe" => Some(Self::All),
            "none" | "turbo" => Some(Self::None),
            _ => None,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::All => "safe",
            Self::None => "turbo",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "auto (smart)",
            Self::All => "safe (confirm all)",
            Self::None => "turbo (no prompts)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::All,
            Self::All => Self::None,
            Self::None => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelRisk {
    Safe,
    Caution,
    Dangerous,
}

impl ModelRisk {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "safe" => Some(Self::Safe),
            "caution" => Some(Self::Caution),
            "dangerous" => Some(Self::Dangerous),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    ReadOnly,
    Mutating,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmDecision {
    Allow,
    Deny,
    Guide(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolBadge {
    Bash,
    Code,
    Logs,
    File,
    Find,
    Web,
    Ctx,
    Todo,
    Skill,
    Gui,
    Finish,
}

impl ToolBadge {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Code => "code",
            Self::Logs => "logs",
            Self::File => "file",
            Self::Find => "find",
            Self::Web => "web",
            Self::Ctx => "ctx",
            Self::Todo => "todo",
            Self::Skill => "skil",
            Self::Gui => "gui",
            Self::Finish => "done",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Done,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    pub title: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub created: bool,
    #[serde(default)]
    pub diff_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryCard {
    pub summary: String,
    pub details: Vec<String>,
    pub next_step: Option<String>,
    pub steps_count: usize,
    pub tool_counts: Vec<(String, usize)>,
    pub elapsed_ms: u64,
    pub trace_id: i64,
    #[serde(default)]
    pub ctx_saved_bytes: usize,
    #[serde(default)]
    pub file_changes: Vec<FileChange>,
    #[serde(default)]
    pub undo_session_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEvent {
    ThinkingDelta(String),
    ThinkingDone,
    TodoUpdated(Vec<TodoItem>),
    StepStarted {
        id: usize,
        tool: ToolBadge,
        intent: String,
        command: Option<String>,
    },
    StepFinished {
        id: usize,
        tool: ToolBadge,
        intent: String,
        ok: bool,
        preview: String,
    },
    ConfirmRequired {
        id: usize,
        intent: String,
        command: String,
        risk: RiskLevel,
        diff_preview: Option<String>,
    },
    TextDelta(String),
    QueueUpdated(Vec<String>),
    BridgeProgress {
        step_id: usize,
        summary: String,
    },
    SkillLoading {
        name: String,
        title: String,
    },
    SkillLoaded {
        name: String,
        title: String,
    },
    ContractUpdated(Vec<String>),
    Completed(SummaryCard),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceStep {
    pub tool: String,
    pub intent: String,
    pub command: Option<String>,
    pub exit_code: Option<i32>,
    pub output: String,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceRecord {
    pub id: i64,
    pub created_at: String,
    pub model: String,
    pub prompt: String,
    pub thinking: String,
    pub steps: Vec<TraceStep>,
    pub summary: SummaryCard,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub release_url: String,
    pub asset_url: Option<String>,
    pub checksums_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub prompt: String,
    pub model_override: Option<String>,
    pub confirm_mode_override: Option<ConfirmMode>,
    pub effort_override: Option<EffortLevel>,
    pub prior_turns: Vec<(String, String)>,
}

pub struct CancelFlag(Arc<AtomicBool>);

impl Clone for CancelFlag {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl Default for CancelFlag {
    fn default() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }
}

impl CancelFlag {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

pub struct RunHandle {
    pub events: mpsc::UnboundedReceiver<AgentEvent>,
    pub confirm_tx: mpsc::UnboundedSender<(usize, ConfirmDecision)>,
    pub steer_tx: mpsc::UnboundedSender<SteeringMessage>,
    pub cancel: CancelFlag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteeringMessage {
    Queue(String),
    Interrupt(String),
    InterruptQueuedNow,
    SetEffort(EffortLevel),
    SetConfirmMode(ConfirmMode),
}

pub trait AgentTransport: Send + Sync {
    fn start_run(&self, request: RunRequest) -> RunHandle;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effort_and_confirm_mode_cycle_and_parse() {
        assert_eq!(EffortLevel::parse("med"), Some(EffortLevel::Medium));
        assert_eq!(EffortLevel::parse("none"), Some(EffortLevel::Off));
        assert_eq!(EffortLevel::parse("max"), Some(EffortLevel::XHigh));
        assert_eq!(EffortLevel::XHigh.next(), EffortLevel::Off);
        assert_eq!(EffortLevel::Off.short_label(), "off");
        assert_eq!(EffortLevel::Medium.short_label(), "medium");
        assert_eq!(EffortLevel::XHigh.short_label(), "xhigh");

        assert_eq!(ConfirmMode::parse("safe"), Some(ConfirmMode::All));
        assert_eq!(ConfirmMode::parse("turbo"), Some(ConfirmMode::None));
        assert_eq!(ConfirmMode::Auto.short_label(), "auto");
        assert_eq!(ConfirmMode::All.short_label(), "safe");
        assert_eq!(ConfirmMode::None.short_label(), "turbo");
        assert_eq!(ConfirmMode::Auto.next(), ConfirmMode::All);
        assert_eq!(ConfirmMode::All.next(), ConfirmMode::None);
        assert_eq!(ConfirmMode::None.next(), ConfirmMode::Auto);
    }

    #[test]
    fn theme_names_include_full_palette_and_aliases() {
        assert_eq!(THEME_NAMES.len(), 16);
        for name in THEME_NAMES {
            assert_eq!(canonical_theme_name(name), Some(*name));
        }
        assert_eq!(canonical_theme_name("mono"), Some("monochrome"));
        assert_eq!(canonical_theme_name("Dracula"), Some("dracula"));
        assert_eq!(canonical_theme_name("rose_pine"), Some("rose-pine"));
        assert_eq!(canonical_theme_name("nope"), None);
    }
}
