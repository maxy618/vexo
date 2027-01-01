use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::widgets::{Paragraph, Widget};
use serde_json::{Value, json};
use vexo_core::config::Config;
use vexo_fx::{ConfirmBias, MascotMood, MascotTier, MicroBehavior, VexEngine};
use vexo_protocol::{
    ConfirmMode, EffortLevel, FileChange, RiskLevel, TodoItem, TodoStatus, ToolBadge,
};
use vexo_tui::settings::SettingsState;
use vexo_tui::theme::Theme;
use vexo_tui::ui::{
    AtPopupState, ConfirmChoice, ConfirmView, InputView, SessionSummary, StepStatus, StepView,
    WorkingView, compute_followup_input_layout, compute_input_layout, compute_working_height,
    render_input, render_working, session_summary_lines,
};

fn color_to_json(c: Color) -> Value {
    match c {
        Color::Rgb(r, g, b) => json!([r, g, b]),
        Color::Reset => Value::Null,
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
    json!({
        "w": area.width,
        "h": area.height,
        "cells": rows,
    })
}

fn render_buffer<F>(w: u16, h: u16, draw: F) -> Value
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

fn make_input_view(text: &str, is_followup: bool) -> InputView {
    InputView {
        text: text.to_string(),
        cursor: text.chars().count(),
        model_label: "gemini-3.5-flash".to_string(),
        tick: 3,
        time: 1.2,
        keystroke_glow: 0.25,
        popup: AtPopupState::default(),
        known_mentions: vec![
            "systemd-ops".to_string(),
            "net-debug".to_string(),
            "linux-rescue".to_string(),
            "sec-audit".to_string(),
            "data".to_string(),
            "media".to_string(),
        ],
        is_followup,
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
        provider_label: "Google Gemini".to_string(),
    }
}

fn preview_idle_tier(id: &str, title: &str, term_w: u16, term_h: u16, theme: Theme) -> Value {
    let layout = compute_input_layout(term_w, term_h, "", 0);
    let w = term_w;
    let h = layout.height;
    let pal = vexo_tui::theme::mascot_palette();
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Idle, pal);
    vex.force_behavior(MicroBehavior::PawWaveHello, pal);
    for _ in 0..10 {
        vex.step(0.05, pal);
    }
    let mut view = make_input_view("", false);
    view.time = vex.time;
    let buf_snap = render_buffer(w, h, |area, buf| {
        render_input(area, buf, &view, &mut vex, theme);
    });
    json!({
        "id": id,
        "title": title,
        "w": w,
        "h": h,
        "cursor": [layout.cursor_x, layout.cursor_y],
        "buf": buf_snap,
    })
}

fn build_vex_scenes() -> Value {
    let pal = vexo_tui::theme::mascot_palette();
    let w = 32u16;
    let h = 12u16;
    let stage = Rect::new(0, 0, w, h);
    let specs: [(&str, MascotMood, MicroBehavior); 6] = [
        (
            "Juggle Orbs",
            MascotMood::Idle,
            MicroBehavior::JuggleThreeOrbs,
        ),
        (
            "Chase Firefly",
            MascotMood::Idle,
            MicroBehavior::ChaseFireflyPlay,
        ),
        (
            "Balance Star",
            MascotMood::Idle,
            MicroBehavior::BalanceHeadStar,
        ),
        (
            "Scale Weigh",
            MascotMood::Thinking,
            MicroBehavior::ScaleWeighOrbs,
        ),
        (
            "Pixel Bubbles",
            MascotMood::Idle,
            MicroBehavior::BlowPixelBubbles,
        ),
        (
            "Hologram Cube",
            MascotMood::Thinking,
            MicroBehavior::HologramInspect,
        ),
    ];
    let mut out = Vec::new();
    for (label, mood, beh) in specs {
        let mut vex = VexEngine::new();
        vex.set_mood(mood, pal);
        vex.force_behavior(beh, pal);
        for _ in 0..28 {
            vex.step(0.05, pal);
        }
        let buf_snap = render_buffer(w, h, |_area, buf| {
            vex.render(stage, buf, MascotTier::Full, pal);
        });
        out.push(json!({
            "label": label,
            "w": w,
            "h": h,
            "buf": buf_snap,
        }));
    }
    Value::Array(out)
}

fn build_working_confirm() -> Value {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let w = 120u16;
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Confirm, pal);
    vex.set_confirm_bias(ConfirmBias::Approve, pal);
    vex.force_behavior(MicroBehavior::ReadyLeanForward, pal);
    for _ in 0..14 {
        vex.step(0.05, pal);
    }

    let mut view =
        WorkingView::new("Fix duplicate semicolon breaking nginx.conf syntax".to_string());
    view.model_label = "gemini-3.5-flash".to_string();
    view.mode = ConfirmMode::Auto;
    view.effort = EffortLevel::High;
    view.elapsed_ms = 4200;
    view.time = vex.time;
    view.mascot_mood = MascotMood::Confirm;
    view.todos = vec![
        TodoItem {
            id: "1".to_string(),
            title: "Audit nginx.conf syntax".to_string(),
            status: TodoStatus::Done,
        },
        TodoItem {
            id: "2".to_string(),
            title: "Patch server_name semicolon".to_string(),
            status: TodoStatus::InProgress,
        },
    ];
    view.steps = vec![
        StepView {
            id: 1,
            tool: ToolBadge::Logs,
            intent: "Read nginx error log".to_string(),
            command: Some("journalctl -u nginx -n 20".to_string()),
            status: StepStatus::Done {
                ok: true,
                preview: String::new(),
            },
            completed_age_ms: Some(400),
            completed_at: None,
        },
        StepView {
            id: 2,
            tool: ToolBadge::Bash,
            intent: "Test nginx configuration syntax".to_string(),
            command: Some("nginx -t".to_string()),
            status: StepStatus::Done {
                ok: false,
                preview: "unexpected \";\" in /etc/nginx/nginx.conf:14".to_string(),
            },
            completed_age_ms: Some(250),
            completed_at: None,
        },
    ];
    let mut cf = ConfirmView::new(
        "Fix stray semicolon in nginx.conf".to_string(),
        "edit_file /etc/nginx/nginx.conf".to_string(),
        RiskLevel::Mutating,
        Some(
            "- L14: server_name app.internal;;\n+ L14: server_name app.internal;\n- L15: proxy_pass http://10.0.0.8:0;".to_string(),
        ),
    );
    cf.show_command = true;
    cf.selected = ConfirmChoice::Yes;
    cf.tick = 2;
    cf.time = vex.time;
    view.pending_confirm = Some(cf);

    let h = compute_working_height(w, 30, &view);
    let buf_snap = render_buffer(w, h, |area, buf| {
        render_working(area, buf, &view, &mut vex, theme);
    });
    json!({
        "id": "preview_working_confirm",
        "title": "Working · Embedded Confirmation with Diff & 3 Choices (120x12)",
        "w": w,
        "h": h,
        "cursor": null,
        "buf": buf_snap,
    })
}

fn build_followup_screen(id: &str, title: &str, theme: Theme) -> Value {
    let pal = vexo_tui::theme::mascot_palette();
    let w = 120u16;
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Idle, pal);
    vex.force_behavior(MicroBehavior::DoubleBlinkCalm, pal);
    for _ in 0..10 {
        vex.step(0.05, pal);
    }
    let layout = compute_followup_input_layout(w, 30, "", 0, 0);
    let mut view = make_input_view("", true);
    view.time = vex.time;
    view.total_turns = 2;
    view.last_elapsed_ms = Some(7300);
    view.last_steps = vec![
        StepView {
            id: 1,
            tool: ToolBadge::File,
            intent: "Harden deploy/worker.service and sysctl limits".to_string(),
            command: Some("config_set deploy/worker.service".to_string()),
            status: StepStatus::Done {
                ok: true,
                preview: "Patched 3 directives".to_string(),
            },
            completed_age_ms: None,
            completed_at: None,
        },
        StepView {
            id: 2,
            tool: ToolBadge::Bash,
            intent: "Verify systemd exposure score <= 2.0".to_string(),
            command: Some("systemd-analyze security --offline=true".to_string()),
            status: StepStatus::Done {
                ok: true,
                preview: "Exposure 1.6 OK".to_string(),
            },
            completed_age_ms: None,
            completed_at: None,
        },
        StepView {
            id: 3,
            tool: ToolBadge::Logs,
            intent: "Inspect journalctl startup events".to_string(),
            command: None,
            status: StepStatus::Done {
                ok: true,
                preview: String::new(),
            },
            completed_age_ms: None,
            completed_at: None,
        },
    ];
    view.last_answer = vec![
        "**Worker service checked**: patched `deploy/worker.service` and verified offline exposure score dropped from 9.4 to 1.6 (limit <= 2.0).".to_string(),
        "Key changes applied:".to_string(),
        "• Added `ProtectSystem=strict`, `PrivateTmp=yes`, and `NoNewPrivileges=yes`.".to_string(),
        "• Restricted `ReadWritePaths=/var/lib/worker` and capped `MemoryMax=512M`.".to_string(),
        "• Confirmed `systemd-analyze verify` and `systemd-analyze security` exit cleanly.".to_string(),
        "• Note: timer unit `worker-sync.timer` stays independent in a separate drop-in.".to_string(),
        "• Re-run `systemctl daemon-reload && systemctl restart worker.service` to apply.".to_string(),
    ];
    let buf_snap = render_buffer(w, layout.height, |area, buf| {
        render_input(area, buf, &view, &mut vex, theme);
    });
    json!({
        "id": id,
        "title": title,
        "w": w,
        "h": layout.height,
        "cursor": [layout.cursor_x, layout.cursor_y],
        "buf": buf_snap,
    })
}

fn build_settings_preview() -> Value {
    let mut cfg = Config {
        provider: "gemini".to_string(),
        model: "gemini-3.5-flash".to_string(),
        effort: EffortLevel::High,
        confirm_mode: ConfirmMode::Auto,
        theme: "aurora".to_string(),
        ..Default::default()
    };
    cfg.set_active_api_key(Some("AIzaSyDemoKeyPlaceholderForPreviewOnly".to_string()));

    let mut st = SettingsState::new(cfg);
    st.list_selected = 3; // Reasoning Effort
    st.time = 1.1;
    st.notice = Some(("Saved · effort high".to_string(), Instant::now()));

    let w = 120u16;
    let h = 14u16;
    let pal = vexo_tui::theme::mascot_palette();
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Idle, pal);
    vex.force_behavior(MicroBehavior::CuriousTiltLeft, pal);
    for _ in 0..12 {
        vex.step(0.05, pal);
    }

    let buf_snap = render_buffer(w, h, |area, buf| {
        st.render_with_vex(area, buf, Some(&mut vex));
    });
    json!({
        "id": "preview_settings",
        "title": "Settings · Live Preview & Vex Beside Panel (120x14 · Aurora)",
        "w": w,
        "h": h,
        "cursor": null,
        "buf": buf_snap,
    })
}

fn build_exit_summary() -> Value {
    let theme = Theme::dark();
    let mut summary = SessionSummary::default();
    summary.record_turn(
        "Hardened worker.service, fixed nginx.conf semicolon, and verified offline exposure 1.6 <= 2.0.",
        6,
        &[
            ("file".to_string(), 2),
            ("logs".to_string(), 2),
            ("bash".to_string(), 2),
        ],
        &[
            FileChange {
                path: "deploy/worker.service".to_string(),
                added: 3,
                removed: 1,
                created: false,
                diff_lines: vec![
                    "- ExecStart=/usr/bin/worker --unsafe-mode".to_string(),
                    "+ ExecStart=/usr/bin/worker --strict-sandbox".to_string(),
                    "+ ProtectSystem=strict".to_string(),
                ],
            },
            FileChange {
                path: "deploy/nginx.conf".to_string(),
                added: 1,
                removed: 1,
                created: false,
                diff_lines: vec![
                    "- server_name app.internal;;".to_string(),
                    "+ server_name app.internal;".to_string(),
                ],
            },
        ],
        6800,
        48_128,
        56,
        Some(12),
    );
    summary.record_turn(
        "Confirmed timer calendar and drafted staging rollout checklist.",
        2,
        &[("todo".to_string(), 1), ("bash".to_string(), 1)],
        &[],
        1900,
        0,
        57,
        Some(12),
    );

    let w = 120u16;
    let h = 14u16;
    let lines = session_summary_lines(&summary, w, theme);
    let buf_snap = render_buffer(w, h, |area, buf| {
        Paragraph::new(lines).render(area, buf);
    });
    json!({
        "id": "preview_exit_summary",
        "title": "Exit Session Summary · Done, Files (+A -R), Colorized Diffs & Undo (120x14)",
        "w": w,
        "h": h,
        "cursor": null,
        "buf": buf_snap,
    })
}

fn main() {
    let _ = (ConfirmMode::Auto, EffortLevel::High);
    let dark = Theme::dark();
    let nord = Theme::by_name("nord");

    let screens = vec![
        preview_idle_tier(
            "preview_idle_wide",
            "Idle Input · Wide (Full Vex, 100% Dynamic Width, Transparent Canvas)",
            120,
            30,
            dark,
        ),
        preview_idle_tier(
            "preview_idle_medium",
            "Idle Input · Medium (Compact Vex)",
            80,
            24,
            dark,
        ),
        preview_idle_tier(
            "preview_idle_small",
            "Idle Input · Small (Mini Vex)",
            56,
            16,
            dark,
        ),
        build_working_confirm(),
        build_followup_screen(
            "preview_followup_scroll",
            "In-Place Scrollable Follow-Up Chat + Scrollbar & Anything else? (Aurora)",
            dark,
        ),
        build_settings_preview(),
        build_followup_screen(
            "preview_theme_nord",
            "Theme Preview · Nord on Follow-Up Chat",
            nord,
        ),
        build_exit_summary(),
    ];

    let scenes = build_vex_scenes();

    let out_path = PathBuf::from(
        "/home/maxim/.gemini/antigravity/brain/799d0248-0bf0-4ccc-ab79-b273ffd8fb9c/scratch/tui_previews.json",
    );
    if let Some(parent) = out_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let payload = json!({
        "screens": screens,
        "scenes": scenes,
    });
    fs::write(&out_path, serde_json::to_string_pretty(&payload).unwrap()).unwrap();
    println!("wrote {}", out_path.display());
}
