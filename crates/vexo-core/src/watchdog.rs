use std::collections::HashMap;

use vexo_protocol::{TodoStatus, TraceStep};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchdogAction {
    None,
    RealityCheck(String),
    RealityCheckAndEscalate(String),
}

#[derive(Debug, Default)]
pub struct AgentWatchdog {
    fingerprint_streak: HashMap<String, usize>,
    last_fingerprint: Option<String>,
    consecutive_same: usize,
    consecutive_failures: usize,
    consecutive_edit_failures: usize,
    last_nudge_turn: Option<usize>,
    todo_stuck_turns: HashMap<String, usize>,
    active_todo_id: Option<String>,
    turns_since_mutation: usize,
}

impl AgentWatchdog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Dynamically scales the step budget proportionally with the active checklist size.
    pub fn effective_max_steps(&self, base_max: usize, todos: &[vexo_protocol::TodoItem]) -> usize {
        if todos.is_empty() {
            return base_max.max(8);
        }
        let scaled = 12 + todos.len() * 4;
        base_max.max(scaled).min(96)
    }

    /// Inspects the turn just completed and returns a concrete wake-up reminder if stuck.
    #[allow(clippy::too_many_arguments)]
    pub fn inspect_turn(
        &mut self,
        turn: usize,
        effective_max: usize,
        steps: &[TraceStep],
        start_idx: usize,
        todos: &[vexo_protocol::TodoItem],
        has_web: bool,
        mutated_this_turn: bool,
        escalation_available: bool,
    ) -> WatchdogAction {
        if steps.len() <= start_idx {
            return WatchdogAction::None;
        }
        let turn_steps = &steps[start_idx..];

        let mut fp_this_turn: Option<String> = None;
        let mut any_failed = false;
        let mut edit_failed = false;
        let mut had_mutation = mutated_this_turn;

        for s in turn_steps {
            if s.tool == "todo" {
                continue;
            }
            if let Some(cmd) = s.command.as_deref()
                && (cmd.starts_with("edit ") || cmd.starts_with("config_set "))
            {
                had_mutation = true;
            }
            if !s.ok {
                any_failed = true;
                if s.tool == "file" {
                    edit_failed = true;
                }
            }
            let target = normalize_target(s);
            let err_class = if s.ok {
                "ok".to_string()
            } else {
                classify_error(&s.output)
            };
            let fp = format!("{}:{}:{}", s.tool, target, err_class);
            if fp_this_turn.is_none() || (s.tool == "file" && edit_failed) {
                fp_this_turn = Some(fp);
            }
        }
        if had_mutation || has_web {
            self.turns_since_mutation = 0;
        } else {
            self.turns_since_mutation += 1;
        }

        let Some(fp) = fp_this_turn else {
            return WatchdogAction::None;
        };

        if had_mutation {
            self.fingerprint_streak.clear();
        }
        if self.last_fingerprint.as_deref() == Some(fp.as_str()) {
            self.consecutive_same += 1;
        } else {
            self.fingerprint_streak.clear();
            self.last_fingerprint = Some(fp.clone());
            self.consecutive_same = 1;
        }
        let count_for_fp = self.fingerprint_streak.entry(fp.clone()).or_insert(0);
        *count_for_fp += 1;
        let fp_streak = *count_for_fp;

        if any_failed {
            self.consecutive_failures += 1;
        } else {
            self.consecutive_failures = 0;
        }
        if edit_failed {
            self.consecutive_edit_failures += 1;
        } else {
            self.consecutive_edit_failures = 0;
        }

        // Track turns spent on the current in-progress todo item.
        let active_todo = todos
            .iter()
            .find(|t| t.status == TodoStatus::InProgress)
            .or_else(|| todos.iter().find(|t| t.status == TodoStatus::Pending));
        let mut todo_starvation_hit: Option<(String, usize, usize)> = None;
        if let Some(active) = active_todo {
            if self.active_todo_id.as_deref() != Some(active.id.as_str()) {
                self.active_todo_id = Some(active.id.clone());
                self.todo_stuck_turns.insert(active.id.clone(), 0);
            }
            let spent = self.todo_stuck_turns.entry(active.id.clone()).or_insert(0);
            *spent += 1;
            let untouched_other = todos
                .iter()
                .filter(|t| {
                    t.id != active.id
                        && matches!(t.status, TodoStatus::Pending | TodoStatus::InProgress)
                })
                .count();
            if untouched_other >= 2 && active.status == TodoStatus::InProgress {
                let remaining = effective_max.saturating_sub(turn + 1).max(1);
                let per_item_budget = (remaining / (untouched_other + 1)).max(3);
                if *spent > per_item_budget.max(4) {
                    todo_starvation_hit = Some((active.title.clone(), *spent, untouched_other));
                }
            }
        }

        // Cooldown: at most one watchdog nudge every 2 turns.
        if let Some(last) = self.last_nudge_turn
            && turn <= last + 1
        {
            return WatchdogAction::None;
        }

        // Severe deadlock: 5+ consecutive failing turns repeating the exact same fingerprint.
        if any_failed && !has_web && self.consecutive_failures >= 5 && self.consecutive_same >= 4 {
            self.last_nudge_turn = Some(turn);
            let msg = format!(
                "REALITY CHECK (deadlock): You have repeated `{fp}` {} turns in a row with no progress and spent {} turns total. Stop blind probing now. Search official docs or local docs (search_system mode='docs_local' or web_search) or switch to a completely different approach.",
                self.consecutive_same,
                turn + 1
            );
            return if escalation_available {
                WatchdogAction::RealityCheckAndEscalate(msg)
            } else {
                WatchdogAction::RealityCheck(msg)
            };
        }

        // Repeated failing probe loop (3+ turns or 4+ occurrences).
        if any_failed && (self.consecutive_same >= 3 || fp_streak >= 4) {
            self.last_nudge_turn = Some(turn);
            let msg = format!(
                "REALITY CHECK: You repeated `{fp}` {} turns in a row without making progress. Stop repeating failed attempts; re-read the error, inspect docs (search_system mode='docs_local' or web_search), or change approach.",
                self.consecutive_same
            );
            return WatchdogAction::RealityCheck(msg);
        }

        // Repeated non-failing probe/read loop with no new progress.
        if !any_failed && (self.consecutive_same >= 4 || fp_streak >= 5) {
            self.last_nudge_turn = Some(turn);
            let msg = format!(
                "REALITY CHECK: You repeated `{fp}` {} times with no new progress. Stop repeating identical reads or probes; synthesize what you already learned, use `execute(language='python')` to inspect/filter in one shot, and apply concrete edits now.",
                self.consecutive_same.max(fp_streak)
            );
            return WatchdogAction::RealityCheck(msg);
        }

        // Repeated edit_file misses: suggest symbol / line range / config_set instead.
        if self.consecutive_edit_failures >= 2 {
            self.last_nudge_turn = Some(turn);
            let msg = "REALITY CHECK: edit_file failed twice in a row. Do not retry fragile verbatim snippets. Re-read the exact lines, then use `symbol`, `start_line`/`end_line`, or `config_set`.".to_string();
            return WatchdogAction::RealityCheck(msg);
        }

        // Todo tunnel-vision / starvation.
        if let Some((title, spent, other)) = todo_starvation_hit {
            self.last_nudge_turn = Some(turn);
            self.todo_stuck_turns
                .insert(self.active_todo_id.clone().unwrap_or_default(), 0);
            let msg = format!(
                "REALITY CHECK: You spent {spent} turns stuck on todo '{title}' while {other} other checklist items remain untouched. Leave this item pending/blocked for now, complete the other items first, then come back."
            );
            return WatchdogAction::RealityCheck(msg);
        }

        if turn >= 4 && self.turns_since_mutation >= 5 {
            self.last_nudge_turn = Some(turn);
            self.turns_since_mutation = 0;
            let msg = "REALITY CHECK: You have spent prolonged turns probing without editing files. Stop trial-and-error probing: check search_system(mode='docs_local', query=...) or web_search(deep=true) for unfamiliar APIs, then apply edits and run verification.".to_string();
            return WatchdogAction::RealityCheck(msg);
        }

        WatchdogAction::None
    }

    pub fn record_progress_reset(&mut self) {
        self.consecutive_same = 0;
        self.consecutive_failures = 0;
    }
}

fn normalize_target(step: &TraceStep) -> String {
    let raw = if step.tool == "code" {
        format!("{} {}", step.intent, step.command.as_deref().unwrap_or(""))
    } else {
        step.command.as_deref().unwrap_or(&step.intent).to_string()
    }
    .trim()
    .to_ascii_lowercase();
    // Keep first 6 tokens to group near-identical probes.
    let collapsed: Vec<&str> = raw.split_whitespace().take(6).collect();
    let base = collapsed.join(" ");
    // Group python one-liner probes on imports/functions rather than varying string literals.
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.') {
                c
            } else {
                ' '
            }
        })
        .collect();
    cleaned
        .split_whitespace()
        .take(5)
        .collect::<Vec<_>>()
        .join(" ")
}

fn classify_error(output: &str) -> String {
    let lower = output.to_ascii_lowercase();
    for (needle, tag) in [
        ("modulenotfounderror", "mod-not-found"),
        ("no module named", "mod-not-found"),
        ("typeerror", "type-error"),
        ("attributeerror", "attr-error"),
        ("nameerror", "name-error"),
        ("syntaxerror", "syntax-error"),
        ("failed to parse", "parse-error"),
        ("unknown key", "unknown-key"),
        ("unknown lvalue", "unknown-key"),
        ("command not found", "cmd-not-found"),
        ("permission denied", "perm-denied"),
        ("no such file", "enoent"),
        ("target text not found", "edit-miss"),
        ("matched", "edit-ambig"),
    ] {
        if lower.contains(needle) {
            return tag.to_string();
        }
    }
    if lower.contains("error") || lower.contains("traceback") {
        "generic-error".to_string()
    } else {
        "ok".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vexo_protocol::TodoItem;

    fn step(tool: &str, cmd: &str, ok: bool, out: &str) -> TraceStep {
        TraceStep {
            tool: tool.to_string(),
            intent: "test".to_string(),
            command: Some(cmd.to_string()),
            exit_code: Some(if ok { 0 } else { 1 }),
            output: out.to_string(),
            ok,
        }
    }

    #[test]
    fn scales_budget_with_todo_count() {
        let w = AgentWatchdog::new();
        assert_eq!(w.effective_max_steps(24, &[]), 24);
        let five = vec![
            TodoItem {
                id: "1".to_string(),
                title: "a".to_string(),
                status: TodoStatus::Pending,
            };
            5
        ];
        assert_eq!(w.effective_max_steps(14, &five), 32);
        let twelve = vec![
            TodoItem {
                id: "1".to_string(),
                title: "a".to_string(),
                status: TodoStatus::Pending,
            };
            12
        ];
        assert_eq!(w.effective_max_steps(14, &twelve), 60);
    }

    #[test]
    fn fires_reality_check_on_repeated_failing_probe_loop() {
        let mut w = AgentWatchdog::new();
        let mut steps = Vec::new();
        let mut action = WatchdogAction::None;
        for turn in 0..5 {
            let idx = steps.len();
            steps.push(step(
                "bash",
                "python3 -c \"import _zstd; _zstd.train_dict(a, b, 4096)\"",
                false,
                "TypeError: bad arg",
            ));
            action = w.inspect_turn(turn, 24, &steps, idx, &[], false, false, true);
            if matches!(action, WatchdogAction::RealityCheck(_)) {
                break;
            }
        }
        match action {
            WatchdogAction::RealityCheck(msg) => {
                assert!(msg.contains("REALITY CHECK"));
                assert!(msg.contains("Stop"));
            }
            other => panic!("expected RealityCheck, got {other:?}"),
        }
    }

    #[test]
    fn escalates_on_severe_deadlock_when_available() {
        let mut w = AgentWatchdog::new();
        let mut steps = Vec::new();
        let mut escalated = false;
        for turn in 0..6 {
            let idx = steps.len();
            steps.push(step(
                "bash",
                "python3 -c \"import _zstd; _zstd.train_dict(a, b, 4096)\"",
                false,
                "TypeError: bad arg",
            ));
            if matches!(
                w.inspect_turn(turn, 24, &steps, idx, &[], false, false, true),
                WatchdogAction::RealityCheckAndEscalate(_)
            ) {
                escalated = true;
                break;
            }
        }
        assert!(escalated, "expected escalation on severe deadlock");
    }

    #[test]
    fn fires_reality_check_on_todo_starvation_and_edit_misses() {
        let mut w = AgentWatchdog::new();
        let todos = vec![
            TodoItem {
                id: "1".to_string(),
                title: "Hard codec".to_string(),
                status: TodoStatus::InProgress,
            },
            TodoItem {
                id: "2".to_string(),
                title: "Validator".to_string(),
                status: TodoStatus::Pending,
            },
            TodoItem {
                id: "3".to_string(),
                title: "Systemd".to_string(),
                status: TodoStatus::Pending,
            },
        ];
        let mut hit = false;
        for turn in 0..12 {
            let steps = vec![step("bash", &format!("echo step-{turn}"), true, "ok")];
            if let WatchdogAction::RealityCheck(msg) =
                w.inspect_turn(turn, 24, &steps, 0, &todos, false, false, false)
                && msg.contains("stuck on todo 'Hard codec'")
            {
                hit = true;
                break;
            }
        }
        assert!(hit, "expected todo starvation reality check");

        let mut w2 = AgentWatchdog::new();
        let mut s1 = vec![step("file", "edit a.py", false, "target text not found")];
        assert_eq!(
            w2.inspect_turn(0, 24, &s1, 0, &[], false, false, false),
            WatchdogAction::None
        );
        s1.push(step("file", "edit a.py", false, "target text not found"));
        let act = w2.inspect_turn(2, 24, &s1, 1, &[], false, false, false);
        match act {
            WatchdogAction::RealityCheck(m) => assert!(m.contains("config_set")),
            other => panic!("expected edit miss nudge, got {other:?}"),
        }
    }

    #[test]
    fn fires_reality_check_on_repeated_non_failing_loop() {
        let mut w = AgentWatchdog::new();
        let mut steps = Vec::new();
        let mut hit = None;
        for turn in 0..6 {
            let idx = steps.len();
            steps.push(step(
                "bash",
                "cat /tmp/security_output.txt | sed -n '1,20p'",
                true,
                "ok output",
            ));
            let act = w.inspect_turn(turn, 24, &steps, idx, &[], false, false, false);
            if matches!(act, WatchdogAction::RealityCheck(_)) {
                hit = Some(act);
                break;
            }
        }
        match hit {
            Some(WatchdogAction::RealityCheck(msg)) => {
                assert!(msg.contains("REALITY CHECK"));
                assert!(msg.contains("no new progress"));
            }
            other => panic!("expected non-failing loop RealityCheck, got {other:?}"),
        }
    }

    #[test]
    fn fires_reality_check_after_prolonged_probing_without_edits() {
        let mut w = AgentWatchdog::new();
        let mut steps = Vec::new();
        let mut hit = None;
        for turn in 0..7 {
            let idx = steps.len();
            steps.push(step(
                "bash",
                &format!("python3 -c \"print({turn})\""),
                true,
                &format!("out-{turn}"),
            ));
            let act = w.inspect_turn(turn, 24, &steps, idx, &[], false, false, false);
            if matches!(act, WatchdogAction::RealityCheck(_)) {
                hit = Some(act);
                break;
            }
        }
        match hit {
            Some(WatchdogAction::RealityCheck(msg)) => {
                assert!(msg.contains("without editing files"), "msg={msg}");
            }
            other => panic!("expected probe stagnation RealityCheck, got {other:?}"),
        }
    }
}
