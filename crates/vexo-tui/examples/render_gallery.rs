//! Render every TUI surface to a deterministic JSON snapshot for visual review.
//!
//! Usage:
//!   cargo run -p vexo-tui --example render_gallery
//!   VEXO_GALLERY_JSON=/tmp/opencode/tui-gallery/snapshots.json cargo run -p vexo-tui --example render_gallery

use std::fs;
use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::widgets::{Paragraph, Widget};
use serde_json::{Map, Value, json};
use vexo_core::config::Config;
use vexo_fx::{ConfirmBias, MascotMood, MicroBehavior, VexEngine};
use vexo_protocol::{
    ConfirmMode, EffortLevel, FileChange, RiskLevel, SummaryCard, TodoItem, TodoStatus, ToolBadge,
    UpdateInfo,
};
use vexo_tui::settings::{SettingsState, settings_panel_height};
use vexo_tui::theme::THEME_NAMES;
use vexo_tui::theme::Theme;
use vexo_tui::ui::{
    ApiKeyView, AtCandidate, AtPopupState, ConfirmChoice, ConfirmView, InputView, SessionSummary,
    StepStatus, StepView, TraceEntry, UpdatePromptView, UpdateView, WorkingView,
    compute_followup_input_layout, compute_input_layout, compute_input_layout_with_popup,
    compute_working_height, error_summary_lines, render_api_key, render_confirm, render_input,
    render_update, render_working, session_summary_lines, summary_lines,
};

fn out_path() -> PathBuf {
    std::env::var_os("VEXO_GALLERY_JSON")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/opencode/tui-gallery/snapshots.json"))
}

fn color_to_json(c: Color) -> Value {
    match c {
        Color::Rgb(r, g, b) => json!([r, g, b]),
        _ => Value::Null,
    }
}

fn snapshot_buffer(buf: &Buffer) -> Value {
    let area = buf.area;
    let mut rows = Vec::with_capacity(area.height as usize);
    for y in 0..area.height {
        let mut row = Vec::with_capacity(area.width as usize);
        for x in 0..area.width {
            let cell = &buf[(x, y)];
            let st = cell.style();
            row.push(json!([
                cell.symbol(),
                color_to_json(st.fg.unwrap_or(Color::Reset)),
                color_to_json(st.bg.unwrap_or(Color::Reset)),
                st.add_modifier.contains(Modifier::BOLD),
                st.add_modifier.contains(Modifier::ITALIC),
            ]));
        }
        rows.push(row);
    }
    json!({ "w": area.width, "h": area.height, "cells": rows })
}

fn render_snapshot<F>(w: u16, h: u16, draw: F) -> Value
where
    F: FnOnce(Rect, &mut Buffer),
{
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| {
        let area = Rect::new(0, 0, w, h);
        draw(area, f.buffer_mut());
    })
    .unwrap();
    snapshot_buffer(term.backend().buffer())
}

fn render_lines_snapshot(lines: Vec<ratatui::text::Line<'static>>, w: u16, h: u16) -> Value {
    render_snapshot(w, h, |area, buf| {
        Paragraph::new(lines).render(area, buf);
    })
}

fn mentions() -> Vec<String> {
    [
        "systemd-ops",
        "net-debug",
        "linux-rescue",
        "sec-audit",
        "data",
        "sql",
        "containers",
        "media",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn candidate(mention: &str, title: &str, kind: &'static str) -> AtCandidate {
    AtCandidate {
        mention: mention.to_string(),
        title: title.to_string(),
        kind,
    }
}

fn make_vex(_theme: Theme, mood: MascotMood, behavior: Option<MicroBehavior>) -> VexEngine {
    let pal = vexo_tui::theme::mascot_palette();
    let mut vex = VexEngine::new();
    vex.set_mood(mood, pal);
    if let Some(behavior) = behavior {
        vex.force_behavior(behavior, pal);
    }
    for _ in 0..24 {
        vex.step(0.06, pal);
    }
    vex
}

fn base_input(_w: u16, _h: u16, _theme: Theme) -> InputView {
    InputView {
        text: String::new(),
        cursor: 0,
        model_label: "nemotron-3.5-super-vl".to_string(),
        tick: 12,
        time: 1.6,
        keystroke_glow: 0.0,
        popup: AtPopupState::default(),
        known_mentions: mentions(),
        is_followup: false,
        mode: ConfirmMode::Auto,
        effort: EffortLevel::Medium,
        last_steps: Vec::new(),
        last_answer: Vec::new(),
        chat_history: Vec::new(),
        chat_cache: std::cell::RefCell::new(None),
        last_elapsed_ms: None,
        total_turns: 0,
        show_details: false,
        inspector_scroll: None,
        all_session_steps: Vec::new(),
        chat_scroll: None,
        status_notice: None,
        cwd_label: "~/Projects/vexo".to_string(),
        provider_label: "OpenRouter".to_string(),
    }
}

fn done_step(id: usize, tool: ToolBadge, intent: &str, age_ms: Option<u64>) -> StepView {
    StepView {
        id,
        tool,
        intent: intent.to_string(),
        command: None,
        status: StepStatus::Done {
            ok: true,
            preview: String::new(),
        },
        completed_age_ms: age_ms,
        completed_at: None,
    }
}

fn running_step(id: usize, tool: ToolBadge, intent: &str, command: Option<&str>) -> StepView {
    StepView {
        id,
        tool,
        intent: intent.to_string(),
        command: command.map(String::from),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    }
}

fn idle_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 24u16);
    let layout = compute_input_layout(w, h, "", 0);
    let mut view = base_input(w, h, theme);
    view.text = "harden the worker service and verify it stays up".to_string();
    view.cursor = view.text.chars().count();
    view.keystroke_glow = 0.45;
    let mut vex = make_vex(
        theme,
        MascotMood::Idle,
        Some(MicroBehavior::CuriousTiltLeft),
    );
    render_snapshot(w, layout.height, |area, buf| {
        render_input(area, buf, &view, &mut vex, theme);
    })
}

fn popup_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 24u16);
    let mut view = base_input(w, h, theme);
    view.text = "check @ne".to_string();
    view.cursor = view.text.chars().count();
    view.popup = AtPopupState {
        items: vec![
            candidate(
                "@net-debug",
                "Network diagnostics and listening sockets",
                "skill",
            ),
            candidate("@net-debug · screen", "Attach screen capture", "desktop"),
            candidate("@containers", "Docker and Podman diagnostics", "skill"),
            candidate("@sql", "Read-only database checks", "skill"),
        ],
        selected: 0,
        scroll: 0,
    };
    let layout = compute_input_layout_with_popup(w, h, &view.text, view.cursor, 4);
    let mut vex = make_vex(
        theme,
        MascotMood::Idle,
        Some(MicroBehavior::CuriousTiltRight),
    );
    render_snapshot(w, layout.height, |area, buf| {
        render_input(area, buf, &view, &mut vex, theme);
    })
}

fn narrow_snapshot(theme: Theme) -> Value {
    let (w, h) = (56u16, 16u16);
    let layout = compute_input_layout(w, h, "", 0);
    let view = base_input(w, h, theme);
    let mut vex = make_vex(theme, MascotMood::Idle, Some(MicroBehavior::WinkGreetRight));
    render_snapshot(w, layout.height, |area, buf| {
        render_input(area, buf, &view, &mut vex, theme);
    })
}

fn tier_idle_snapshot(theme: Theme, w: u16, h: u16, behavior: MicroBehavior) -> Value {
    let layout = compute_input_layout(w, h, "", 0);
    let view = base_input(w, h, theme);
    let mut vex = make_vex(theme, MascotMood::Idle, Some(behavior));
    render_snapshot(w, layout.height, |area, buf| {
        render_input(area, buf, &view, &mut vex, theme);
    })
}

fn working_view(theme: Theme, time: f32) -> WorkingView {
    let mut view = WorkingView::new("harden the worker service and verify it stays up".to_string());
    view.model_label = "nemotron-3.5-super-vl".to_string();
    view.elapsed_ms = 4200;
    view.time = time;
    view.tick = 11;
    view.mascot_mood = MascotMood::Thinking;
    view.thinking_active = false;
    view.loaded_skills = vec!["systemd-ops".to_string(), "sec-audit".to_string()];
    view.contract_criteria = vec![
        "unit restarts cleanly".to_string(),
        "offline security score >= 8".to_string(),
    ];
    view.todos = vec![
        TodoItem {
            id: "1".into(),
            title: "Inspect unit and recent journal".into(),
            status: TodoStatus::Done,
        },
        TodoItem {
            id: "2".into(),
            title: "Apply hardening drop-in".into(),
            status: TodoStatus::InProgress,
        },
        TodoItem {
            id: "3".into(),
            title: "Restart and verify service".into(),
            status: TodoStatus::Pending,
        },
    ];
    view.steps = vec![
        done_step(
            1,
            ToolBadge::Logs,
            "Read recent worker.service journal",
            Some(140),
        ),
        done_step(
            2,
            ToolBadge::File,
            "Harden deploy/worker.service",
            Some(900),
        ),
        running_step(
            3,
            ToolBadge::Bash,
            "Verify unit syntax and restart worker.service",
            Some(
                "systemd-analyze verify deploy/worker.service && systemctl restart worker.service",
            ),
        ),
    ];
    view.trace = vec![
        TraceEntry::Step(1),
        TraceEntry::Thought {
            duration_ms: 1800,
            tokens: 420,
        },
        TraceEntry::Step(2),
        TraceEntry::Thought {
            duration_ms: 2400,
            tokens: 610,
        },
        TraceEntry::Step(3),
    ];
    view.composer = "also confirm the timer stays enabled".to_string();
    view.composer_cursor = view.composer.chars().count();
    let _ = theme;
    view
}

fn working_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 24u16);
    let mut vex = make_vex(theme, MascotMood::Thinking, Some(MicroBehavior::OrbitGems));
    let time = 1.6;
    let view = working_view(theme, time);
    let wh = compute_working_height(w, h, &view);
    render_snapshot(w, wh, |area, buf| {
        render_working(area, buf, &view, &mut vex, theme);
    })
}

fn thinking_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 24u16);
    let mut view = WorkingView::new("why does nginx return 502 after deploy?".to_string());
    view.model_label = "nemotron-3.5-super-vl".to_string();
    view.elapsed_ms = 1100;
    view.time = 1.6;
    view.tick = 5;
    view.mascot_mood = MascotMood::Thinking;
    view.push_thinking_chunk(
        "Comparing upstream sockets with the last deploy diff; checking whether php-fpm is still bound to the old pool. ",
    );
    view.push_thinking_chunk(
        "The nginx upstream points at 127.0.0.1:9000 while the pool listens on a unix socket, so every request returns 502. ",
    );
    view.push_thinking_chunk(
        "Next I will read the pool config and verify the socket path before patching the upstream block.",
    );
    view.active_skill_banner = Some(("net-debug".to_string(), false));
    let mut vex = make_vex(
        theme,
        MascotMood::Thinking,
        Some(MicroBehavior::ChinRestPaw),
    );
    let wh = compute_working_height(w, h, &view);
    render_snapshot(w, wh, |area, buf| {
        render_working(area, buf, &view, &mut vex, theme);
    })
}

fn inspector_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 24u16);
    let mut view = working_view(theme, 1.6);
    view.show_details = true;
    view.steps.push(running_step(
        4,
        ToolBadge::Ctx,
        "Search session context for prior deploy notes",
        None,
    ));
    view.steps[2].status = StepStatus::Done {
        ok: true,
        preview: "● worker.service: active (running), 0 warnings".to_string(),
    };
    view.loaded_skills.push("containers".to_string());
    let mut vex = make_vex(
        theme,
        MascotMood::Thinking,
        Some(MicroBehavior::PuzzleSquint),
    );
    let wh = compute_working_height(w, h, &view);
    render_snapshot(w, wh, |area, buf| {
        render_working(area, buf, &view, &mut vex, theme);
    })
}

fn confirm_snapshot(theme: Theme, guiding: bool) -> Value {
    let (w, h) = (100u16, 24u16);
    let mut view = working_view(theme, 1.6);
    view.steps.truncate(2);
    view.mascot_mood = MascotMood::Confirm;
    let mut cf = ConfirmView::new(
        "Harden worker.service with a drop-in and restart it".to_string(),
        "edit_file /etc/systemd/system/worker.service.d/hardening.conf".to_string(),
        RiskLevel::Mutating,
        Some(
            "- NoNewPrivileges=false\n- PrivateTmp=false\n+ NoNewPrivileges=true\n+ ProtectSystem=strict".to_string(),
        ),
    );
    cf.time = 1.7;
    cf.tick = 12;
    if guiding {
        cf.selected = ConfirmChoice::Guide;
        cf.guiding = true;
        cf.guide_input = "use a separate drop-in and keep the original unit untouched".to_string();
        cf.guide_cursor = cf.guide_input.chars().count();
    } else {
        cf.selected = ConfirmChoice::Yes;
    }
    view.pending_confirm = Some(cf);
    let mut vex = make_vex(
        theme,
        MascotMood::Confirm,
        Some(MicroBehavior::PawShieldGlint),
    );
    vex.set_confirm_bias(ConfirmBias::Approve, vexo_tui::theme::mascot_palette());
    let wh = compute_working_height(w, h, &view);
    render_snapshot(w, wh, |area, buf| {
        render_working(area, buf, &view, &mut vex, theme);
    })
}

fn confirm_full_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 14u16);
    let mut cf = ConfirmView::new(
        "Harden worker.service with a drop-in and restart it".to_string(),
        "edit_file /etc/systemd/system/worker.service.d/hardening.conf".to_string(),
        RiskLevel::Mutating,
        Some("- NoNewPrivileges=false\n- PrivateTmp=false\n+ NoNewPrivileges=true\n+ ProtectSystem=strict".to_string()),
    );
    cf.time = 1.7;
    cf.tick = 12;
    let mut vex = make_vex(
        theme,
        MascotMood::Confirm,
        Some(MicroBehavior::PawShieldGlint),
    );
    render_snapshot(w, h, |area, buf| {
        render_confirm(area, buf, &cf, &mut vex, theme);
    })
}

fn followup_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 24u16);
    let mut view = base_input(w, h, theme);
    view.is_followup = true;
    view.total_turns = 1;
    view.last_elapsed_ms = Some(6400);
    view.model_label = "nemotron-3.5-super-vl".to_string();
    view.last_steps = vec![
        done_step(
            1,
            ToolBadge::Logs,
            "Read recent worker.service journal",
            None,
        ),
        done_step(2, ToolBadge::File, "Harden deploy/worker.service", None),
        done_step(
            3,
            ToolBadge::Bash,
            "Verify unit syntax and restart worker.service",
            None,
        ),
    ];
    view.last_answer = vec![
        "**Worker service hardened.** The unit now runs with NoNewPrivileges, ProtectSystem=strict, and a tight capability set.".to_string(),
        "Restart succeeded; the service is active and the timer remains armed.".to_string(),
        "Changed deploy/worker.service and verified the offline security score improved from 9.4 UNSAFE to 1.8 OK.".to_string(),
    ];
    view.keystroke_glow = 0.0;
    let layout = compute_followup_input_layout(w, h, "", 0, 0);
    let mut vex = make_vex(
        theme,
        MascotMood::Celebrate,
        Some(MicroBehavior::HappySmallBounce),
    );
    render_snapshot(w, layout.height, |area, buf| {
        render_input(area, buf, &view, &mut vex, theme);
    })
}

fn settings_snapshot(theme: Theme) -> Value {
    let (w, h) = (104u16, 24u16);
    let mut cfg = Config {
        provider: "openrouter".to_string(),
        model: "nemotron-3.5-super-vl".to_string(),
        effort: EffortLevel::Medium,
        confirm_mode: ConfirmMode::Auto,
        theme: theme.name().to_string(),
        ..Default::default()
    };
    cfg.set_active_api_key(Some("sk-or-v1-demo-key-for-preview".to_string()));
    let mut state = SettingsState::new(cfg);
    state.list_selected = 5; // Theme row
    state.time = 1.6;
    state.tick = 12;
    let mut vex = make_vex(
        theme,
        MascotMood::Idle,
        Some(MicroBehavior::CuriousTiltLeft),
    );
    let ph = settings_panel_height(w, h);
    render_snapshot(w, ph, |area, buf| {
        state.render_with_vex(area, buf, Some(&mut vex));
    })
}

fn api_key_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 14u16);
    let view = ApiKeyView {
        input: "sk-or-v1-demo-key".to_string(),
        cursor: 16,
        error: None,
        tick: 12,
        time: 1.6,
        keystroke_glow: 0.4,
        provider_name: "OpenRouter".to_string(),
    };
    let mut vex = make_vex(theme, MascotMood::Idle, Some(MicroBehavior::PawWaveHello));
    render_snapshot(w, h, |area, buf| {
        render_api_key(area, buf, &view, &mut vex, theme);
    })
}

fn done_summary_snapshot(theme: Theme) -> Value {
    let card = SummaryCard {
        summary: "Hardened worker.service with a drop-in, restarted it, and verified the timer stays enabled.".to_string(),
        details: vec![
            "Offline exposure score improved from 9.4 UNSAFE to 1.8 OK".to_string(),
            "Restart succeeded; worker.service is active".to_string(),
        ],
        next_step: Some("Watch logs for one deploy cycle".to_string()),
        steps_count: 6,
        tool_counts: vec![
            ("logs".to_string(), 1),
            ("file".to_string(), 1),
            ("bash".to_string(), 2),
        ],
        elapsed_ms: 6400,
        trace_id: 42,
        ctx_saved_bytes: 47 * 1024,
        file_changes: Vec::new(),
        undo_session_id: Some(12),
    };
    let lines = summary_lines(&card, 100);
    let _ = theme;
    render_lines_snapshot(lines, 100, 14)
}

fn session_summary_snapshot(theme: Theme) -> Value {
    let mut s = SessionSummary::default();
    s.record_turn(
        "**Hardened** worker.service and verified the timer stays enabled.",
        6,
        &[
            ("logs".to_string(), 1),
            ("file".to_string(), 1),
            ("bash".to_string(), 2),
            ("ctx".to_string(), 2),
        ],
        &[
            FileChange {
                path: "deploy/worker.service".to_string(),
                added: 4,
                removed: 2,
                created: false,
                diff_lines: vec![
                    "- ExecStart=/usr/bin/worker --unsafe".to_string(),
                    "+ ExecStart=/usr/bin/worker --hardened".to_string(),
                ],
            },
            FileChange {
                path: "deploy/worker.env".to_string(),
                added: 1,
                removed: 0,
                created: true,
                diff_lines: vec!["+ WORKER_MODE=strict".to_string()],
            },
        ],
        6400,
        48_128,
        42,
        Some(12),
    );
    let lines = session_summary_lines(&s, 100, theme);
    let height = lines.len() as u16 + 1;
    render_lines_snapshot(lines, 100, height.min(20))
}

fn error_summary_snapshot() -> Value {
    let lines = error_summary_lines(
        "worker.service failed to restart: Job for worker.service failed because the control process exited with error code.",
        100,
    );
    let height = lines.len() as u16 + 1;
    render_lines_snapshot(lines, 100, height)
}

fn confirm_risk_snapshot(theme: Theme, risk: RiskLevel, selected: ConfirmChoice) -> Value {
    let (w, h) = (100u16, 24u16);
    let mut view = working_view(theme, 1.6);
    view.steps.truncate(2);
    view.mascot_mood = MascotMood::Confirm;
    let mut cf = ConfirmView::new(
        "Overwrite the existing fstab entry for /srv/data".to_string(),
        "edit_file /etc/fstab".to_string(),
        risk,
        Some("- /dev/sdb1 /srv/data ext4 defaults 0 2\n+ /dev/sdb2 /srv/data xfs defaults,noatime 0 2".to_string()),
    );
    cf.time = 1.7;
    cf.tick = 12;
    cf.selected = selected;
    view.pending_confirm = Some(cf);
    let mut vex = make_vex(
        theme,
        if risk == RiskLevel::Blocked {
            MascotMood::Error
        } else {
            MascotMood::Confirm
        },
        Some(if risk == RiskLevel::Blocked {
            MicroBehavior::PawHoldStopBoth
        } else {
            MicroBehavior::PawShieldGlint
        }),
    );
    if let Some(cf) = &view.pending_confirm {
        vex.set_confirm_bias(
            ConfirmBias::from(cf.selected),
            vexo_tui::theme::mascot_palette(),
        );
    }
    let wh = compute_working_height(w, h, &view);
    render_snapshot(w, wh, |area, buf| {
        render_working(area, buf, &view, &mut vex, theme);
    })
}

fn working_composer_popup_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 24u16);
    let mut view = working_view(theme, 1.6);
    view.composer = "check @co".to_string();
    view.composer_cursor = view.composer.chars().count();
    view.composer_popup = AtPopupState {
        items: vec![
            candidate("@containers", "Docker and Podman diagnostics", "skill"),
            candidate(
                "@containers · compose",
                "Compose status and validation",
                "skill",
            ),
            candidate("@ctx", "Search session context", "skill"),
        ],
        selected: 0,
        scroll: 0,
    };
    let mut vex = make_vex(theme, MascotMood::Thinking, Some(MicroBehavior::OrbitGems));
    let wh = compute_working_height(w, h, &view);
    render_snapshot(w, wh, |area, buf| {
        render_working(area, buf, &view, &mut vex, theme);
    })
}

fn narrow_working_view(theme: Theme, with_confirm: bool) -> Value {
    let (w, h) = (56u16, 16u16);
    let mut view = working_view(theme, 1.6);
    view.steps.truncate(2);
    view.todos.truncate(2);
    if with_confirm {
        view.mascot_mood = MascotMood::Confirm;
        let mut cf = ConfirmView::new(
            "Harden worker.service".to_string(),
            "edit_file /etc/systemd/system/worker.service".to_string(),
            RiskLevel::Mutating,
            Some("- NoNewPrivileges=false\n+ NoNewPrivileges=true".to_string()),
        );
        cf.time = 1.7;
        view.pending_confirm = Some(cf);
    }
    let mut vex = make_vex(
        theme,
        view.mascot_mood,
        Some(if with_confirm {
            MicroBehavior::PawShieldGlint
        } else {
            MicroBehavior::OrbitGems
        }),
    );
    let wh = compute_working_height(w, h, &view);
    render_snapshot(w, wh, |area, buf| {
        render_working(area, buf, &view, &mut vex, theme);
    })
}

fn followup_inspector_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 24u16);
    let mut view = base_input(w, h, theme);
    view.is_followup = true;
    view.total_turns = 1;
    view.show_details = true;
    view.last_elapsed_ms = Some(6400);
    view.last_steps = vec![
        done_step(
            1,
            ToolBadge::Logs,
            "Read recent worker.service journal",
            None,
        ),
        done_step(2, ToolBadge::File, "Harden deploy/worker.service", None),
    ];
    view.all_session_steps = vec![
        done_step(
            1,
            ToolBadge::Logs,
            "Read recent worker.service journal",
            None,
        ),
        done_step(2, ToolBadge::File, "Harden deploy/worker.service", None),
        done_step(
            3,
            ToolBadge::Bash,
            "Verify unit syntax and restart worker.service",
            None,
        ),
        running_step(
            4,
            ToolBadge::Ctx,
            "Search session context for prior deploy notes",
            None,
        ),
    ];
    view.last_answer = vec![
        "Worker service hardened and restarted successfully.".to_string(),
        "The timer remains armed and the offline score improved.".to_string(),
    ];
    let layout = compute_followup_input_layout(w, h, "", 0, 0);
    let mut vex = make_vex(
        theme,
        MascotMood::Thinking,
        Some(MicroBehavior::PuzzleSquint),
    );
    render_snapshot(w, layout.height, |area, buf| {
        render_input(area, buf, &view, &mut vex, theme);
    })
}

fn settings_provider_snapshot(theme: Theme) -> Value {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let (w, h) = (104u16, 24u16);
    let cfg = Config {
        provider: "openrouter".to_string(),
        model: "nemotron-3.5-super-vl".to_string(),
        theme: theme.name().to_string(),
        ..Default::default()
    };
    let mut state = SettingsState::new(cfg);
    state.list_selected = 0;
    state.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    for _ in 0..2 {
        state.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    state.time = 1.6;
    state.tick = 12;
    let mut vex = make_vex(theme, MascotMood::Idle, Some(MicroBehavior::ChinRestPaw));
    let ph = settings_panel_height(w, h);
    render_snapshot(w, ph, |area, buf| {
        state.render_with_vex(area, buf, Some(&mut vex));
    })
}

fn settings_edit_snapshot(theme: Theme) -> Value {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let (w, h) = (104u16, 24u16);
    let mut cfg = Config {
        provider: "openrouter".to_string(),
        model: "nemotron-3.5-super-vl".to_string(),
        theme: theme.name().to_string(),
        ..Default::default()
    };
    cfg.set_active_api_key(Some("sk-or-v1-demo-key-for-preview".to_string()));
    let mut state = SettingsState::new(cfg);
    state.list_selected = 2; // API Key
    state.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    state.time = 1.6;
    state.tick = 12;
    let mut vex = make_vex(
        theme,
        MascotMood::Idle,
        Some(MicroBehavior::CuriousTiltLeft),
    );
    let ph = settings_panel_height(w, h);
    render_snapshot(w, ph, |area, buf| {
        state.render_with_vex(area, buf, Some(&mut vex));
    })
}

fn update_state_snapshot(
    theme: Theme,
    installing: bool,
    result: Option<Result<String, String>>,
) -> Value {
    let (w, h) = (100u16, 16u16);
    let uv = UpdateView {
        info: UpdateInfo {
            current: "1.3.0".to_string(),
            latest: "1.4.0".to_string(),
            release_url: "https://github.com/maxy618/vexo/releases/tag/v1.3.0".to_string(),
            asset_url: None,
            checksums_url: None,
        },
        installing,
        result,
        tick: 12,
        time: 1.6,
    };
    let mood = if uv.result.is_some() {
        match uv.result {
            Some(Ok(_)) => MascotMood::Celebrate,
            _ => MascotMood::Error,
        }
    } else if installing {
        MascotMood::Updating
    } else {
        MascotMood::Idle
    };
    let mut vex = make_vex(theme, mood, Some(MicroBehavior::LoadingCogSpin));
    let prompt = UpdatePromptView { update: uv };
    render_snapshot(w, h, |area, buf| {
        render_update(area, buf, &prompt, &mut vex, theme);
    })
}

fn api_key_error_snapshot(theme: Theme) -> Value {
    let (w, h) = (100u16, 14u16);
    let view = ApiKeyView {
        input: String::new(),
        cursor: 0,
        error: Some("API key rejected: check the provider key and try again".to_string()),
        tick: 12,
        time: 1.6,
        keystroke_glow: 0.0,
        provider_name: "OpenRouter".to_string(),
    };
    let mut vex = make_vex(
        theme,
        MascotMood::Error,
        Some(MicroBehavior::PawShrugConfused),
    );
    render_snapshot(w, h, |area, buf| {
        render_api_key(area, buf, &view, &mut vex, theme);
    })
}

fn main() {
    let mut snapshots = Map::new();
    let mut add = |name: &str, value: Value| {
        snapshots.insert(name.to_string(), value);
    };
    let theme = Theme::dark();

    add("idle_input", idle_snapshot(theme));
    add("at_popup", popup_snapshot(theme));
    add("narrow_idle", narrow_snapshot(theme));
    add(
        "mascot_compact",
        tier_idle_snapshot(theme, 76, 16, MicroBehavior::CuriousTiltLeft),
    );
    add(
        "mascot_mini",
        tier_idle_snapshot(theme, 56, 12, MicroBehavior::WinkGreetRight),
    );
    add(
        "mascot_hidden",
        tier_idle_snapshot(theme, 40, 10, MicroBehavior::DoubleBlinkCalm),
    );
    add("thinking", thinking_snapshot(theme));
    add("working_steps", working_snapshot(theme));
    add(
        "working_composer_popup",
        working_composer_popup_snapshot(theme),
    );
    add("inspector", inspector_snapshot(theme));
    add("confirm", confirm_snapshot(theme, false));
    add("confirm_guide", confirm_snapshot(theme, true));
    add(
        "confirm_blocked",
        confirm_risk_snapshot(theme, RiskLevel::Blocked, ConfirmChoice::Cancel),
    );
    add("confirm_full", confirm_full_snapshot(theme));
    add("followup", followup_snapshot(theme));
    add("followup_inspector", followup_inspector_snapshot(theme));
    add("narrow_working", narrow_working_view(theme, false));
    add("narrow_confirm", narrow_working_view(theme, true));
    add("settings", settings_snapshot(theme));
    add("settings_edit", settings_edit_snapshot(theme));
    add("settings_provider", settings_provider_snapshot(theme));
    add("update", update_state_snapshot(theme, false, None));
    add(
        "update_installing",
        update_state_snapshot(theme, true, None),
    );
    add(
        "update_result",
        update_state_snapshot(theme, false, Some(Ok("1.3.0".to_string()))),
    );
    add("api_key", api_key_snapshot(theme));
    add("api_key_error", api_key_error_snapshot(theme));
    add("summary_done", done_summary_snapshot(theme));
    add("summary_session", session_summary_snapshot(theme));
    add("summary_error", error_summary_snapshot());

    for name in THEME_NAMES {
        let t = Theme::by_name(name);
        add(&format!("theme_{name}"), idle_snapshot(t));
    }

    let path = out_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(
        &path,
        serde_json::to_string_pretty(&Value::Object(snapshots)).unwrap(),
    )
    .unwrap();
    eprintln!("wrote {}", path.display());
}
