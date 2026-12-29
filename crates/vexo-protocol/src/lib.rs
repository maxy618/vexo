use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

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
            "all" => Some(Self::All),
            "none" => Some(Self::None),
            _ => None,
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
}

pub trait AgentTransport: Send + Sync {
    fn start_run(&self, request: RunRequest) -> RunHandle;
}
