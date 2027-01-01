use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use serde_json::{Value, json};
use vexo_core::config::Config;
use vexo_fx::{ConfirmBias, MascotMood, MascotTier, MicroBehavior, VexEngine};
use vexo_protocol::{
    ConfirmMode, EffortLevel, RiskLevel, SummaryCard, TodoItem, TodoStatus, ToolBadge, UpdateInfo,
};
use vexo_tui::settings::SettingsState;
use vexo_tui::text::{clean_inline_markdown, short_model_name};
use vexo_tui::theme::Theme;
use vexo_tui::ui::{
    AtPopupState, ConfirmChoice, ConfirmView, InputView, StepStatus, StepView, UpdatePromptView,
    UpdateView, WorkingView, render_input, render_update, render_working,
};

fn demo_dir() -> PathBuf {
    std::env::var_os("VEXO_DEMO_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("vexo-demo"))
}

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
                st.add_modifier.contains(ratatui::style::Modifier::BOLD),
                st.add_modifier.contains(ratatui::style::Modifier::ITALIC),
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

fn render_into_snapshot<F>(w: u16, h: u16, draw: F) -> Value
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

fn parse_tool_badge(tool: &str) -> ToolBadge {
    match tool {
        "bash" => ToolBadge::Bash,
        "code" => ToolBadge::Code,
        "logs" => ToolBadge::Logs,
        "file" => ToolBadge::File,
        "find" => ToolBadge::Find,
        "web" => ToolBadge::Web,
        "ctx" => ToolBadge::Ctx,
        "todo" => ToolBadge::Todo,
        "skil" | "skill" => ToolBadge::Skill,
        "gui" | "desktop" => ToolBadge::Gui,
        "done" => ToolBadge::Finish,
        _ => ToolBadge::Bash,
    }
}

fn build_banner_demo() -> Value {
    let pal = vexo_tui::theme::mascot_palette();
    let stage = Rect::new(0, 0, 32, 10);
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Idle, pal);
    vex.force_behavior(MicroBehavior::PawWaveHello, pal);
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    for idx in 0..64usize {
        if idx == 24 {
            vex.force_behavior(MicroBehavior::DoubleBlinkCalm, pal);
        } else if idx == 34 {
            vex.force_behavior(MicroBehavior::WinkGreetRight, pal);
        } else if idx == 48 {
            vex.force_behavior(MicroBehavior::CuriousTiltLeft, pal);
        }
        vex.step(0.075, pal);
        let snap = render_into_snapshot(32, 10, |_area, buf| {
            vex.render(stage, buf, MascotTier::Full, pal);
        });
        frames.push(snap);
        durations.push(110);
    }

    json!({
        "frames": frames,
        "durations": durations,
    })
}

fn build_inline_fix_demo() -> Value {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let w = 100u16;
    let h = 14u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    // 1) Composer idle + typing (listening captions + re-centered aurora dots)
    let mut vex = VexEngine::new();
    let prompt = "check the systemd error above and harden worker.service";
    for _ in 0..10 {
        vex.step(0.07, pal);
        let view = InputView {
            text: String::new(),
            cursor: 0,
            model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
            tick: (vex.time / 0.32) as u64,
            time: vex.time,
            keystroke_glow: 0.0,
            popup: AtPopupState::default(),
            known_mentions: vec![
                "systemd-ops".to_string(),
                "net-debug".to_string(),
                "linux-rescue".to_string(),
                "sec-audit".to_string(),
                "data".to_string(),
                "media".to_string(),
            ],
            is_followup: false,
            mode: vexo_protocol::ConfirmMode::Auto,
            effort: vexo_protocol::EffortLevel::Medium,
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
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_input(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "composer", "buf": snap, "time": vex.time}));
        durations.push(75);
    }
    let chars: Vec<char> = prompt.chars().collect();
    for step in (2..=chars.len()).step_by(2) {
        let sub: String = chars[..step].iter().collect();
        let cursor = sub.chars().count();
        let ratio = cursor as f32 / chars.len() as f32;
        vex.on_keystroke(ratio);
        let listening_mood = vex.compute_input_mood(ratio);
        vex.steer_mood(listening_mood, pal);
        for sub_f in 0..2 {
            vex.step(0.07, pal);
            if sub_f == 1 && step < chars.len() {
                vex.on_keystroke(ratio);
                let m = vex.compute_input_mood(ratio);
                vex.steer_mood(m, pal);
            }
            let view = InputView {
                text: sub.clone(),
                cursor,
                model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
                tick: (vex.time / 0.32) as u64,
                time: vex.time,
                keystroke_glow: vex.keystroke_glow(),
                popup: AtPopupState::default(),
                known_mentions: Vec::new(),
                is_followup: false,
                mode: vexo_protocol::ConfirmMode::Auto,
                effort: vexo_protocol::EffortLevel::Medium,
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
            };
            let snap = render_into_snapshot(w, h, |area, buf| {
                render_input(area, buf, &view, &mut vex, theme);
            });
            frames.push(json!({"phase": "typing", "buf": snap, "time": vex.time}));
            durations.push(75);
        }
    }

    // 2) Thinking (continues smoothly from typing/listening composer)
    vex.set_mood(MascotMood::Thinking, pal);
    let mut working = WorkingView::new(prompt.to_string());
    working.thinking =
        "Inspecting systemd unit errors and ArchWiki sandboxing rules...".to_string();
    working.mascot_mood = MascotMood::Thinking;
    for f in 0..26 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 800 + f * 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "thinking", "buf": snap, "time": vex.time}));
        durations.push(75);
    }

    // 3) SysSearch / ctx_search
    working.todos = vec![
        TodoItem {
            id: "1".to_string(),
            title: "Inspect deploy/worker.service errors".to_string(),
            status: TodoStatus::Done,
        },
        TodoItem {
            id: "2".to_string(),
            title: "Harden unit directives and sysctl rules".to_string(),
            status: TodoStatus::InProgress,
        },
        TodoItem {
            id: "3".to_string(),
            title: "Verify exposure <= 2.0 and timer calendar".to_string(),
            status: TodoStatus::Pending,
        },
    ];
    working.thinking_active = false;
    working.thinking =
        "Found unknown BogusFlag and deprecated PermissionsStartOnly in worker.service".to_string();
    vex.set_mood(MascotMood::SysSearch, pal);
    working.mascot_mood = MascotMood::SysSearch;
    working.steps.push(StepView {
        id: 1,
        tool: ToolBadge::Logs,
        intent: "Reading recent terminal output".to_string(),
        command: Some("read_terminal lines=40".to_string()),
        status: StepStatus::Done {
            ok: true,
            preview: String::new(),
        },
        completed_age_ms: Some(140),
        completed_at: None,
    });
    working.steps.push(StepView {
        id: 2,
        tool: ToolBadge::Ctx,
        intent: "Searching indexed config: ProtectSystem".to_string(),
        command: Some("ctx_search ProtectSystem".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    for f in 0..26 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 2680 + f * 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "scan", "buf": snap, "time": vex.time}));
        durations.push(75);
    }

    // 4) EditingFile
    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 2) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
        s.completed_age_ms = Some(90);
    }
    working.thinking =
        "Patching deploy/worker.service with DynamicUser and StateDirectory...".to_string();
    vex.set_mood(MascotMood::EditingFile, pal);
    working.mascot_mood = MascotMood::EditingFile;
    working.steps.push(StepView {
        id: 3,
        tool: ToolBadge::File,
        intent: "Editing deploy/worker.service".to_string(),
        command: Some("edit deploy/worker.service".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    for f in 0..26 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 4500 + f * 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "edit", "buf": snap, "time": vex.time}));
        durations.push(75);
    }

    // 5) RunningBash verify
    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 3) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
    }
    working.todos[1].status = TodoStatus::Done;
    working.todos[2].status = TodoStatus::InProgress;
    working.thinking = "Running systemd-analyze security --offline=true...".to_string();
    vex.set_mood(MascotMood::RunningBash, pal);
    working.mascot_mood = MascotMood::RunningBash;
    working.steps.push(StepView {
        id: 4,
        tool: ToolBadge::Bash,
        intent: "Checking systemd exposure score".to_string(),
        command: Some("systemd-analyze security --offline=true deploy/worker.service".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    for f in 0..26 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 6360 + f * 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "bash", "buf": snap, "time": vex.time}));
        durations.push(75);
    }

    // 6) Celebrate hop & fireworks
    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 4) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
        s.completed_age_ms = Some(80);
    }
    working.todos[2].status = TodoStatus::Done;
    working.thinking_active = false;
    working.thinking = "Offline exposure 1.1 OK, verify clean, timer calendar valid".to_string();
    vex.set_mood(MascotMood::Celebrate, pal);
    working.mascot_mood = MascotMood::Celebrate;
    for f in 0..24 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 8200 + f * 70;
        for s in &mut working.steps {
            if let Some(a) = s.completed_age_ms {
                s.completed_age_ms = Some(a.saturating_sub(70));
            }
        }
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "celebrate", "buf": snap, "time": vex.time}));
        durations.push(75);
    }

    // 7) Post-completion inline follow-up prompt
    vex.steer_mood(MascotMood::Idle, pal);
    for _ in 0..16 {
        vex.step(0.07, pal);
        let view = InputView {
            text: String::new(),
            cursor: 0,
            model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
            tick: (vex.time / 0.32) as u64,
            time: vex.time,
            keystroke_glow: 0.0,
            popup: AtPopupState::default(),
            known_mentions: Vec::new(),
            is_followup: true,
            mode: vexo_protocol::ConfirmMode::Auto,
            effort: vexo_protocol::EffortLevel::Medium,
            last_steps: Vec::new(),
            last_answer: Vec::new(),
            chat_history: Vec::new(),
            chat_cache: std::cell::RefCell::new(None),
            last_elapsed_ms: Some(7300),
            total_turns: 1,
            show_details: false,
            inspector_scroll: None,
            all_session_steps: Vec::new(),
            chat_scroll: None,
            status_notice: None,
            cwd_label: "~/Projects/vexo".to_string(),
            provider_label: "OpenRouter".to_string(),
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_input(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "followup", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn build_vex_showcase_demo() -> Value {
    let pal = vexo_tui::theme::mascot_palette();
    let panel_w = 32u16;
    let panel_h = 12u16;
    let stage = Rect::new(0, 0, 32, 12);
    let panels = [
        ("idle", "look -> wave -> wink"),
        ("listening", "track -> beat -> nod"),
        ("sleepy", "doze -> twitch -> puff"),
        ("thinking", "gems -> eureka -> chin"),
        ("search", "kitt laser -> crosshair -> scan"),
        ("running", "weld -> turbo -> check"),
        ("editing", "craft -> stitch -> save"),
        ("celebrate", "hop -> cheer -> twirl"),
    ];

    let mut engines: Vec<VexEngine> = (0..8).map(|_| VexEngine::new()).collect();
    engines[0].set_mood(MascotMood::Idle, pal);
    engines[1].set_mood(
        MascotMood::Typing {
            cursor_ratio: 0.5,
            pulse: true,
        },
        pal,
    );
    engines[2].set_mood(MascotMood::Sleepy, pal);
    engines[3].set_mood(MascotMood::Thinking, pal);
    engines[4].set_mood(MascotMood::SysSearch, pal);
    engines[5].set_mood(MascotMood::RunningBash, pal);
    engines[6].set_mood(MascotMood::EditingFile, pal);
    engines[7].set_mood(MascotMood::Celebrate, pal);

    // Expose multiple distinct behaviors per panel during a ~9.6s simulated stretch (96 * 0.1s)
    let mut frames = Vec::new();
    let mut durations = Vec::new();
    for sim_step in 0..96usize {
        for (i, eng) in engines.iter_mut().enumerate() {
            if i == 1 && sim_step % 2 == 0 {
                eng.on_keystroke(((sim_step as f32 / 96.0) % 1.0).clamp(0.0, 1.0));
            }
            if sim_step == 20 {
                match i {
                    0 => eng.force_behavior(MicroBehavior::PawWaveHello, pal),
                    1 => eng.force_behavior(MicroBehavior::ConductorBeat, pal),
                    2 => eng.force_behavior(MicroBehavior::DreamEarFlick, pal),
                    3 => eng.force_behavior(MicroBehavior::IdeaSpark, pal),
                    4 => eng.force_behavior(MicroBehavior::VisorLaser, pal),
                    5 => eng.force_behavior(MicroBehavior::TurboBoost, pal),
                    6 => eng.force_behavior(MicroBehavior::SaveFlash, pal),
                    7 => eng.force_behavior(MicroBehavior::SpinCheer, pal),
                    _ => {}
                }
            } else if sim_step == 48 {
                match i {
                    0 => eng.force_behavior(MicroBehavior::WinkGreetRight, pal),
                    1 => eng.force_behavior(MicroBehavior::ComboCelebrate, pal),
                    2 => eng.force_behavior(MicroBehavior::DozeTiltLeft, pal),
                    3 => eng.force_behavior(MicroBehavior::ChinRestPaw, pal),
                    4 => eng.force_behavior(MicroBehavior::DualTargetScan, pal),
                    5 => eng.force_behavior(MicroBehavior::CheckPulse, pal),
                    6 => eng.force_behavior(MicroBehavior::PawTwinPatch, pal),
                    7 => eng.force_behavior(MicroBehavior::PawClapHappy, pal),
                    _ => {}
                }
            } else if sim_step == 72 {
                match i {
                    0 => eng.force_behavior(MicroBehavior::CuriousTiltLeft, pal),
                    1 => eng.force_behavior(MicroBehavior::PawRightTap, pal),
                    2 => eng.force_behavior(MicroBehavior::SnorePuff, pal),
                    3 => eng.force_behavior(MicroBehavior::EurekaDoubleGem, pal),
                    4 => eng.force_behavior(MicroBehavior::PawBinocularHold, pal),
                    5 => eng.force_behavior(MicroBehavior::PawDoubleHammer, pal),
                    6 => eng.force_behavior(MicroBehavior::PawSaveStamp, pal),
                    7 => eng.force_behavior(MicroBehavior::StarJumpPeak, pal),
                    _ => {}
                }
            }
            // Run two sub-steps at 0.05s per logical step -> 0.10s
            eng.step(0.05, pal);
            eng.step(0.05, pal);
        }
        if sim_step % 2 == 0 {
            let mut panel_bufs = Vec::with_capacity(8);
            for eng in &mut engines {
                let snap = render_into_snapshot(panel_w, panel_h, |_area, buf| {
                    eng.render(stage, buf, MascotTier::Full, pal);
                });
                panel_bufs.push(snap);
            }
            frames.push(json!({"panels": panel_bufs}));
            durations.push(150);
        }
    }

    let panel_meta: Vec<Value> = panels
        .iter()
        .map(|(m, sub)| json!({"mood": m, "sub": sub}))
        .collect();

    json!({
        "panel_w": panel_w,
        "panel_h": panel_h,
        "panels": panel_meta,
        "frames": frames,
        "durations": durations,
    })
}

fn build_context_fts_demo() -> Value {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let w = 100u16;
    let h = 14u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::SysSearch, pal);
    let mut working =
        WorkingView::new("after upgrading this host, our telemetry pipeline broke".to_string());
    working.todos = vec![
        TodoItem {
            id: "1".to_string(),
            title: "Index 460 KB collector.log in FTS5".to_string(),
            status: TodoStatus::Done,
        },
        TodoItem {
            id: "2".to_string(),
            title: "Pinpoint rotated port, secret, and specs".to_string(),
            status: TodoStatus::InProgress,
        },
        TodoItem {
            id: "3".to_string(),
            title: "Patch codec, validator, ingest, and systemd".to_string(),
            status: TodoStatus::Pending,
        },
    ];
    working.thinking_active = false;
    working.thinking =
        "Indexed 5,500 lines (462 KB) as ctx_1; querying CRITICAL entries".to_string();
    working.steps.push(StepView {
        id: 1,
        tool: ToolBadge::File,
        intent: "Reading var/log/collector.log".to_string(),
        command: Some("var/log/collector.log".to_string()),
        status: StepStatus::Done {
            ok: true,
            preview: String::new(),
        },
        completed_age_ms: Some(120),
        completed_at: None,
    });
    working.steps.push(StepView {
        id: 2,
        tool: ToolBadge::Ctx,
        intent: "Searching ctx_1: CRITICAL collector".to_string(),
        command: Some("ctx_search CRITICAL collector ctx_1".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    for f in 0..34 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 1400 + f * 70;
        working.mascot_mood = MascotMood::SysSearch;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "scan", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 2) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
        s.completed_age_ms = Some(40);
    }
    working.todos[1].status = TodoStatus::Done;
    working.todos[2].status = TodoStatus::InProgress;
    working.thinking =
        "Found upstream_port=9440, hmac_secret=vexo-prod-2026, max_batch=50".to_string();
    working.steps.push(StepView {
        id: 3,
        tool: ToolBadge::File,
        intent: "Editing src/collector/codec.py".to_string(),
        command: Some("edit src/collector/codec.py".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    vex.set_mood(MascotMood::EditingFile, pal);
    for f in 0..30 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 4100 + f * 70;
        working.mascot_mood = MascotMood::EditingFile;
        if let Some(s) = working.steps.last_mut()
            && let Some(a) = s.completed_age_ms
        {
            s.completed_age_ms = Some(a.saturating_sub(70));
        }
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "edit", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    if let Some(s) = working.steps.last_mut() {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
        s.completed_age_ms = Some(20);
    }
    working.todos[2].status = TodoStatus::Done;
    vex.set_mood(MascotMood::Celebrate, pal);
    for f in 0..20 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 6200 + f * 70;
        working.mascot_mood = MascotMood::Celebrate;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "celebrate", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn build_research_todo_demo() -> Value {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let w = 100u16;
    let h = 14u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::TodoPlan, pal);
    let mut working = WorkingView::new("migrate archive_tool to python 3.15 stdlib".to_string());
    working.todos = vec![
        TodoItem {
            id: "1".to_string(),
            title: "Check Python 3.15 compression.zstd docs".to_string(),
            status: TodoStatus::InProgress,
        },
        TodoItem {
            id: "2".to_string(),
            title: "Check string.templatelib and annotationlib".to_string(),
            status: TodoStatus::Pending,
        },
        TodoItem {
            id: "3".to_string(),
            title: "Rewrite archive_tool modules".to_string(),
            status: TodoStatus::Pending,
        },
        TodoItem {
            id: "4".to_string(),
            title: "Run unittest suite to verify".to_string(),
            status: TodoStatus::Pending,
        },
    ];
    working.thinking = "Planning stdlib migration checks for Python 3.15...".to_string();
    for f in 0..16 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 500 + f * 70;
        working.mascot_mood = MascotMood::TodoPlan;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "plan", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    vex.set_mood(MascotMood::WebSearch, pal);
    working.thinking_active = false;
    working.thinking = "Querying ArchWiki, Linux man pages, and Python docs...".to_string();
    working.steps.push(StepView {
        id: 1,
        tool: ToolBadge::Todo,
        intent: "Updating task checklist".to_string(),
        command: None,
        status: StepStatus::Done {
            ok: true,
            preview: String::new(),
        },
        completed_age_ms: Some(90),
        completed_at: None,
    });
    working.steps.push(StepView {
        id: 2,
        tool: ToolBadge::Web,
        intent: "Searching web: compression.zstd PEP 784".to_string(),
        command: Some("web_search compression.zstd PEP 784".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    for f in 0..30 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 1620 + f * 70;
        working.mascot_mood = MascotMood::WebSearch;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "web", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    working.todos[0].status = TodoStatus::Done;
    working.todos[1].status = TodoStatus::InProgress;
    if let Some(s) = working.steps.last_mut() {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
    }
    working.thinking = "Fetched docs.python.org/3.15/library/compression.zstd.html".to_string();
    working.steps.push(StepView {
        id: 3,
        tool: ToolBadge::Web,
        intent: "Fetching string.templatelib documentation".to_string(),
        command: Some("web_fetch docs.python.org/3.15/library/string.templatelib.html".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    vex.set_mood(MascotMood::SysSearch, pal);
    for f in 0..24 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 3720 + f * 70;
        working.mascot_mood = MascotMood::SysSearch;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "ctx", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    working.todos[1].status = TodoStatus::Done;
    working.todos[2].status = TodoStatus::InProgress;
    if let Some(s) = working.steps.last_mut() {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
    }
    working.thinking = "Migrating HTML table renderer to template strings...".to_string();
    working.steps.push(StepView {
        id: 4,
        tool: ToolBadge::File,
        intent: "Editing archive_tool/html_report.py".to_string(),
        command: Some("edit archive_tool/html_report.py".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    vex.set_mood(MascotMood::EditingFile, pal);
    for f in 0..24 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 5400 + f * 70;
        working.mascot_mood = MascotMood::EditingFile;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "edit", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    if let Some(s) = working.steps.last_mut() {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
    }
    working.todos[2].status = TodoStatus::Done;
    working.todos[3].status = TodoStatus::Done;
    vex.set_mood(MascotMood::Celebrate, pal);
    for f in 0..20 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 7100 + f * 70;
        working.mascot_mood = MascotMood::Celebrate;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "celebrate", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn build_safety_confirm_demo() -> Value {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let w = 100u16;
    let h = 14u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    // Embedded 3-choice confirmation inside WorkingView with 2 trace steps visible above
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Confirm, pal);
    let mut working = WorkingView::new("harden deploy/worker.service and sysctl".to_string());
    working.thinking_active = false;
    working.steps.push(StepView {
        id: 1,
        tool: ToolBadge::Logs,
        intent: "Inspecting worker.service and recent journal errors".to_string(),
        command: Some("read_terminal lines=30".to_string()),
        status: StepStatus::Done {
            ok: true,
            preview: String::new(),
        },
        completed_age_ms: Some(180),
        completed_at: None,
    });
    working.steps.push(StepView {
        id: 2,
        tool: ToolBadge::File,
        intent: "Backing up unit before applying hardened directives".to_string(),
        command: Some("cp deploy/worker.service deploy/worker.service.bak".to_string()),
        status: StepStatus::Done {
            ok: true,
            preview: String::new(),
        },
        completed_age_ms: Some(90),
        completed_at: None,
    });
    let base_confirm = ConfirmView::new(
        "Replace BogusFlag and deprecated PermissionsStartOnly in worker.service".to_string(),
        "edit_file deploy/worker.service".to_string(),
        RiskLevel::Mutating,
        Some(
            "- L4: PermissionsStartOnly=yes  BogusFlag=1\n+ L4: DynamicUser=yes  ProtectSystem=strict"
                .to_string(),
        ),
    );

    // Cycle Yes -> Guide -> Cancel -> Yes so the GIF shows live Vex reactions and card accent shifts
    let plan = [
        (ConfirmChoice::Yes, 12usize, ""),
        (ConfirmChoice::Guide, 10usize, ""),
        (
            ConfirmChoice::Guide,
            10usize,
            "use Type=notify and keep LogsDirectory",
        ),
        (ConfirmChoice::Cancel, 10usize, ""),
        (ConfirmChoice::Yes, 10usize, ""),
    ];
    let mut step_counter = 0usize;
    for (choice, hold_frames, guide_text) in plan {
        let bias: ConfirmBias = choice.into();
        vex.set_confirm_bias(bias, pal);
        for f in 0..hold_frames {
            vex.step(0.07, pal);
            step_counter += 1;
            let mut c = base_confirm.clone();
            c.selected = choice;
            c.guiding = choice == ConfirmChoice::Guide;
            if c.guiding && (f >= 3 || hold_frames == 12) {
                c.guide_input = guide_text.to_string();
                c.guide_cursor = c.guide_input.chars().count();
            }
            c.tick = (vex.time / 0.07) as u64;
            c.time = vex.time;
            working.pending_confirm = Some(c);
            working.thinking_active = false;
            working.tick = step_counter as u64;
            working.time = vex.time;
            working.elapsed_ms = 3100 + step_counter as u64 * 70;
            working.mascot_mood = vex.mood;
            let snap = render_into_snapshot(w, h, |area, buf| {
                render_working(area, buf, &working, &mut vex, theme);
            });
            frames.push(json!({"phase": "confirm", "buf": snap, "time": vex.time}));
            durations.push(120);
        }
    }

    // After allowing: verify step running, then completion follow-up
    working.pending_confirm = None;
    vex.set_confirm_bias(ConfirmBias::Neutral, pal);
    working.steps.push(StepView {
        id: 3,
        tool: ToolBadge::Bash,
        intent: "Verifying offline exposure score".to_string(),
        command: Some("systemd-analyze security --offline=true deploy/worker.service".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    vex.set_mood(MascotMood::RunningBash, pal);
    for f in 0..24 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 4400 + f * 70;
        working.mascot_mood = MascotMood::RunningBash;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "celebrate", "buf": snap, "time": vex.time}));
        durations.push(85);
    }

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn build_self_update_demo() -> Value {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let w = 100u16;
    let h = 14u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Idle, pal);
    let info = UpdateInfo {
        current: "1.1.0".to_string(),
        latest: "1.1.1".to_string(),
        release_url: "https://github.com/maxy618/vexo/releases/tag/v1.1.1".to_string(),
        asset_url: None,
        checksums_url: None,
    };

    for _ in 0..22 {
        vex.step(0.07, pal);
        let view = UpdatePromptView {
            update: UpdateView {
                info: info.clone(),
                installing: false,
                result: None,
                tick: (vex.time / 0.32) as u64,
                time: vex.time,
            },
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_update(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "prompt", "buf": snap, "time": vex.time}));
        durations.push(95);
    }

    vex.set_mood(MascotMood::Updating, pal);
    for _ in 0..30 {
        vex.step(0.07, pal);
        let view = UpdatePromptView {
            update: UpdateView {
                info: info.clone(),
                installing: true,
                result: None,
                tick: (vex.time / 0.32) as u64,
                time: vex.time,
            },
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_update(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "downloading", "buf": snap, "time": vex.time}));
        durations.push(95);
    }

    vex.set_mood(MascotMood::Celebrate, pal);
    for _ in 0..30 {
        vex.step(0.07, pal);
        let view = UpdatePromptView {
            update: UpdateView {
                info: info.clone(),
                installing: false,
                result: Some(Ok("1.1.1".to_string())),
                tick: (vex.time / 0.32) as u64,
                time: vex.time,
            },
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_update(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "updated", "buf": snap, "time": vex.time}));
        durations.push(95);
    }

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn build_code_mode_demo() -> Value {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let w = 102u16;
    let h = 14u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::RunningBash, pal);
    let mut working =
        WorkingView::new("audit 5 microservices and patch all stale config keys".to_string());

    let chain_todos = |step: u8| -> Vec<TodoItem> {
        vec![
            TodoItem {
                id: "1".to_string(),
                title: "Scan 420 KB deploy.log via vexo.ctx_ingest".to_string(),
                status: if step >= 1 {
                    TodoStatus::Done
                } else {
                    TodoStatus::InProgress
                },
            },
            TodoItem {
                id: "2".to_string(),
                title: "Query FTS5 for host ports and retired flags".to_string(),
                status: match step {
                    0 => TodoStatus::Pending,
                    1 => TodoStatus::InProgress,
                    _ => TodoStatus::Done,
                },
            },
            TodoItem {
                id: "3".to_string(),
                title: "Batch-edit 5 service configs with vexo.edit_file".to_string(),
                status: match step {
                    0 | 1 => TodoStatus::Pending,
                    2 => TodoStatus::InProgress,
                    _ => TodoStatus::Done,
                },
            },
            TodoItem {
                id: "4".to_string(),
                title: "Run verification suite in one execute script".to_string(),
                status: match step {
                    0..=2 => TodoStatus::Pending,
                    3 => TodoStatus::InProgress,
                    _ => TodoStatus::Done,
                },
            },
        ]
    };

    working.todos = chain_todos(0);
    working.thinking =
        "Planning one Python execute() chain across logs and 5 services...".to_string();
    working.mascot_mood = MascotMood::Thinking;
    for _ in 0..16 {
        vex.step(0.08, pal);
        working.tick = (vex.time / 0.08) as u64;
        working.time = vex.time;
        working.elapsed_ms += 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "thinking", "buf": snap, "time": vex.time}));
        durations.push(90);
    }

    working.thinking_active = false;
    working.thinking = clean_inline_markdown(
        "Running Python execute() chain: `import vexo`, FTS5 index, 5 edits, verify...",
    );
    working.steps.push(StepView {
        id: 1,
        tool: ToolBadge::Code,
        intent: "Batch audit logs, patch 5 configs, verify".to_string(),
        command: Some("execute python (38 lines · 420 KB log -> FTS5)".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    vex.set_mood(MascotMood::RunningBash, pal);
    working.mascot_mood = MascotMood::RunningBash;
    for f in 0..30 {
        if f == 10 {
            working.todos = chain_todos(1);
        } else if f == 18 {
            working.todos = chain_todos(2);
        } else if f == 25 {
            working.todos = chain_todos(3);
        }
        vex.step(0.08, pal);
        working.tick = (vex.time / 0.08) as u64;
        working.time = vex.time;
        working.elapsed_ms = 1100 + f as u64 * 85;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "code", "buf": snap, "time": vex.time}));
        durations.push(95);
    }

    if let Some(s) = working.steps.last_mut() {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
        s.completed_age_ms = Some(80);
    }
    working.todos = chain_todos(4);
    working.thinking = "Verified 5/5 configs and pipeline exit_code=0.".to_string();
    vex.set_mood(MascotMood::Celebrate, pal);
    working.mascot_mood = MascotMood::Celebrate;
    for _ in 0..22 {
        vex.step(0.08, pal);
        working.tick = (vex.time / 0.08) as u64;
        working.time = vex.time;
        working.elapsed_ms += 80;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "celebrate", "buf": snap, "time": vex.time}));
        durations.push(90);
    }

    let card = SummaryCard {
        summary: "Audited 420 KB logs and updated 5 microservice configs in one Code Mode chain."
            .to_string(),
        details: vec![
            "1 execute step: 14 bridge calls (file×6, ctx×3, bash×2, find×1, todo×2)".to_string(),
            "Indexed 420 KB log via SQLite FTS5 (418 KB saved from prompt window)".to_string(),
        ],
        next_step: Some("Roll out the 5 updated configs to staging.".to_string()),
        steps_count: 1,
        tool_counts: vec![
            ("code".to_string(), 1),
            ("file".to_string(), 6),
            ("ctx".to_string(), 3),
            ("bash".to_string(), 2),
            ("find".to_string(), 1),
            ("todo".to_string(), 2),
        ],
        elapsed_ms: 5100,
        trace_id: 0,
        ctx_saved_bytes: 428_032,
        file_changes: Vec::new(),
        undo_session_id: None,
    };

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
        "summary": card,
    })
}

fn parse_summary_card(val: &Value) -> SummaryCard {
    let tool_counts = val["tool_counts"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|pair| {
                    let a = pair.as_array()?;
                    Some((
                        a.first()?.as_str()?.to_string(),
                        a.get(1)?.as_u64()? as usize,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let details = val["details"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    SummaryCard {
        summary: val["summary"].as_str().unwrap_or("").to_string(),
        details,
        next_step: val["next_step"].as_str().map(str::to_string),
        steps_count: val["steps_count"].as_u64().unwrap_or(0) as usize,
        tool_counts,
        elapsed_ms: val["elapsed_ms"].as_u64().unwrap_or(0),
        trace_id: val["trace_id"].as_i64().unwrap_or(1),
        ctx_saved_bytes: val["ctx_saved_bytes"].as_u64().unwrap_or(0) as usize,
        file_changes: Vec::new(),
        undo_session_id: None,
    }
}

fn build_task_trace_demos() -> Vec<Value> {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let dir = demo_dir();
    let w = 96u16;
    let h = 14u16;
    let mut out = Vec::new();

    for tier in 1..=10usize {
        let path = dir.join(format!("live_trace_t{tier}.json"));
        let Ok(raw) = fs::read_to_string(&path) else {
            eprintln!("skipping task {tier}: missing {}", path.display());
            continue;
        };
        let Ok(trace) = serde_json::from_str::<Value>(&raw) else {
            eprintln!("skipping task {tier}: invalid json");
            continue;
        };
        let prompt = trace["prompt"].as_str().unwrap_or("").to_string();
        let title = trace["title"].as_str().unwrap_or("").to_string();
        let passed = trace["passed"].as_bool().unwrap_or(false);
        let score = trace["score"].as_str().unwrap_or("").to_string();
        let elapsed_real = trace["elapsed_ms"].as_u64().unwrap_or(2000);
        let raw_steps = trace["steps"].as_array().cloned().unwrap_or_default();
        let raw_todos = trace["todos"].as_array().cloned().unwrap_or_default();
        let todo_hist = trace["todo_history"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let thinking_notes: Vec<String> = trace["thinking_notes"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(clean_inline_markdown))
                    .collect()
            })
            .unwrap_or_default();

        let mut selected_indices: Vec<usize> = Vec::new();
        if raw_steps.len() <= 6 {
            selected_indices = (0..raw_steps.len()).collect();
        } else {
            for slot in 0..6 {
                let idx = (slot * (raw_steps.len() - 1)) / 5;
                if selected_indices.last().copied() != Some(idx) {
                    selected_indices.push(idx);
                }
            }
        }

        let mut frames = Vec::new();
        let mut durations = Vec::new();

        // Phase 0: Real prompt in composer
        let mut vex = VexEngine::new();
        let prompt_display: String = prompt.chars().take(82).collect();
        for f in 0..12 {
            vex.on_keystroke((f as f32 / 11.0).clamp(0.0, 1.0));
            vex.step(0.07, pal);
            let view = InputView {
                text: prompt_display.clone(),
                cursor: prompt_display.chars().count(),
                model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
                tick: (vex.time / 0.32) as u64,
                time: vex.time,
                keystroke_glow: vex.keystroke_glow(),
                popup: AtPopupState::default(),
                known_mentions: Vec::new(),
                is_followup: false,
                mode: vexo_protocol::ConfirmMode::Auto,
                effort: vexo_protocol::EffortLevel::Medium,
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
            };
            let snap = render_into_snapshot(w, h, |area, buf| {
                render_input(area, buf, &view, &mut vex, theme);
            });
            frames.push(json!({"phase": "prompt", "buf": snap, "time": vex.time}));
            durations.push(95);
        }

        // Phase 1: Real step progression
        let mut vex = VexEngine::new();
        vex.set_mood(MascotMood::Thinking, pal);
        let mut working = WorkingView::new(prompt.clone());

        let step_started_at_ms = |step_idx: usize| -> u64 {
            raw_steps
                .get(step_idx)
                .and_then(|s| s["started_ms"].as_u64())
                .unwrap_or(0)
        };
        let to_todo = |v: &Value| -> TodoItem {
            let status = match v["status"].as_str().unwrap_or("pending") {
                "done" => TodoStatus::Done,
                "in_progress" => TodoStatus::InProgress,
                "skipped" => TodoStatus::Skipped,
                _ => TodoStatus::Pending,
            };
            TodoItem {
                id: v["id"].as_str().unwrap_or("1").to_string(),
                title: v["title"].as_str().unwrap_or("").to_string(),
                status,
            }
        };

        for (seg_i, &real_idx) in selected_indices.iter().enumerate() {
            let step = &raw_steps[real_idx];
            let badge = parse_tool_badge(step["tool"].as_str().unwrap_or("bash"));
            let intent = step["intent"]
                .as_str()
                .unwrap_or("Running step")
                .to_string();
            let ok = step["ok"].as_bool().unwrap_or(true);
            let start_ms = step_started_at_ms(real_idx);

            let mut cur_todos: Vec<TodoItem> = Vec::new();
            for snap in &todo_hist {
                let at = snap["at_ms"].as_u64().unwrap_or(0);
                if at <= start_ms
                    && let Some(items) = snap["items"].as_array()
                {
                    cur_todos = items.iter().map(to_todo).collect();
                }
            }
            if cur_todos.is_empty() && real_idx == *selected_indices.last().unwrap() {
                cur_todos = raw_todos.iter().map(to_todo).collect();
            }
            working.todos = cur_todos;
            working.show_details = false;
            working.thinking_active = false;
            working.thinking = if !thinking_notes.is_empty() {
                let note = &thinking_notes[seg_i.min(thinking_notes.len() - 1)];
                note.lines().next().unwrap_or("").chars().take(84).collect()
            } else {
                format!("Executing {}...", intent)
            };

            let win_start = real_idx.saturating_sub(2);
            working.steps.clear();
            for (s_i, rs) in raw_steps
                .iter()
                .enumerate()
                .take(real_idx + 1)
                .skip(win_start)
            {
                let st = if s_i == real_idx {
                    StepStatus::Running
                } else {
                    StepStatus::Done {
                        ok: rs["ok"].as_bool().unwrap_or(true),
                        preview: String::new(),
                    }
                };
                working.steps.push(StepView {
                    id: s_i + 1,
                    tool: parse_tool_badge(rs["tool"].as_str().unwrap_or("bash")),
                    intent: rs["intent"].as_str().unwrap_or("").to_string(),
                    command: rs["command"].as_str().map(str::to_string),
                    status: st,
                    completed_age_ms: if s_i == real_idx { None } else { Some(140) },
                    completed_at: None,
                });
            }

            let mood = match badge {
                ToolBadge::Web => MascotMood::WebSearch,
                ToolBadge::Find | ToolBadge::Ctx | ToolBadge::Logs | ToolBadge::Gui => {
                    MascotMood::SysSearch
                }
                ToolBadge::Bash | ToolBadge::Code => MascotMood::RunningBash,
                ToolBadge::File => MascotMood::EditingFile,
                ToolBadge::Todo | ToolBadge::Skill => MascotMood::TodoPlan,
                ToolBadge::Finish => MascotMood::Celebrate,
            };
            vex.set_mood(mood, pal);
            working.mascot_mood = mood;

            for f in 0..12 {
                if f == 3 {
                    if let Some(last) = working.steps.last_mut() {
                        last.status = StepStatus::Done {
                            ok,
                            preview: String::new(),
                        };
                        last.completed_age_ms = Some(0);
                    }
                    if seg_i == 2 && !raw_todos.is_empty() && !working.todos.is_empty() {
                        working.todos = raw_todos
                            .iter()
                            .take(working.todos.len())
                            .map(to_todo)
                            .collect();
                    }
                } else if f > 3
                    && let Some(last) = working.steps.last_mut()
                    && let Some(a) = last.completed_age_ms
                {
                    last.completed_age_ms = Some(a + 70);
                }
                vex.step(0.07, pal);
                working.tick = (vex.time / 0.07) as u64;
                working.time = vex.time;
                let frac = (seg_i as f64 + f as f64 / 12.0) / selected_indices.len().max(1) as f64;
                working.elapsed_ms = ((elapsed_real as f64 * frac) as u64).max(100);
                let snap = render_into_snapshot(w, h, |area, buf| {
                    render_working(area, buf, &working, &mut vex, theme);
                });
                let phase = if f < 3 { "step_run" } else { "step_done" };
                frames.push(json!({"phase": phase, "buf": snap, "time": vex.time}));
                durations.push(90);
            }
        }

        working.todos = raw_todos.iter().map(to_todo).collect();
        working.elapsed_ms = elapsed_real;
        let end_mood = if passed {
            MascotMood::Celebrate
        } else {
            MascotMood::Error
        };
        vex.set_mood(end_mood, pal);
        working.mascot_mood = end_mood;
        for f in 0..20 {
            vex.step(0.07, pal);
            working.tick = (vex.time / 0.07) as u64;
            working.time = vex.time;
            working.elapsed_ms = elapsed_real + (f as u64 * 70);
            let snap = render_into_snapshot(w, h, |area, buf| {
                render_working(area, buf, &working, &mut vex, theme);
            });
            frames.push(json!({
                "phase": if passed { "celebrate" } else { "error" },
                "buf": snap,
                "time": vex.time
            }));
            durations.push(90);
        }

        let card = parse_summary_card(&trace["summary"]);
        let demo = json!({
            "tier": tier,
            "title": title,
            "prompt": prompt,
            "passed": passed,
            "score": score,
            "elapsed_ms": elapsed_real,
            "ctx_saved_bytes": trace["ctx_saved_bytes"].as_u64().unwrap_or(0),
            "width": w,
            "height": h,
            "frames": frames,
            "durations": durations,
            "summary": card,
        });
        out.push(demo);
    }
    out
}

fn build_skills_autocomplete_demo() -> Value {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let w = 100u16;
    let h = 14u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    let popup_items: Vec<vexo_tui::ui::AtCandidate> = [
        ("@systemd-ops", "Systemd Units & Services"),
        ("@net-debug", "Network Diagnostics"),
        ("@linux-rescue", "Linux Rescue"),
        ("@sec-audit", "Security Audit"),
        ("@data", "Data Analysis"),
        ("@media", "Media Processing"),
    ]
    .into_iter()
    .map(|(m, t)| vexo_tui::ui::AtCandidate {
        mention: m.to_string(),
        title: t.to_string(),
        kind: "skill",
    })
    .collect();

    // Phase 1: @ popup navigation directly below composer
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Idle, pal);
    let selections = [0usize, 0, 1, 2, 1, 0];
    for sel in selections {
        for _ in 0..6 {
            vex.step(0.07, pal);
            let view = InputView {
                text: "check worker.service with @".to_string(),
                cursor: 28,
                model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
                tick: (vex.time / 0.32) as u64,
                time: vex.time,
                keystroke_glow: vex.keystroke_glow(),
                popup: AtPopupState {
                    items: popup_items.clone(),
                    selected: sel,
                    scroll: 0,
                },
                known_mentions: vec![
                    "systemd-ops".to_string(),
                    "net-debug".to_string(),
                    "linux-rescue".to_string(),
                ],
                is_followup: false,
                mode: vexo_protocol::ConfirmMode::Auto,
                effort: vexo_protocol::EffortLevel::Medium,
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
            };
            let snap = render_into_snapshot(w, h, |area, buf| {
                render_input(area, buf, &view, &mut vex, theme);
            });
            frames.push(json!({"phase": "popup", "buf": snap, "time": vex.time}));
            durations.push(95);
        }
    }

    // Phase 2: Accepted inline background pill inside composer
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Idle, pal);
    let full = "check @systemd-ops worker.service and verify exposure";
    for step in 20..=full.len() {
        if !full.is_char_boundary(step) {
            continue;
        }
        if step % 2 != 0 && step < full.len() {
            continue;
        }
        let sub = &full[..step];
        vex.on_keystroke(step as f32 / full.len() as f32);
        vex.step(0.07, pal);
        let view = InputView {
            text: sub.to_string(),
            cursor: sub.chars().count(),
            model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
            tick: (vex.time / 0.32) as u64,
            time: vex.time,
            keystroke_glow: vex.keystroke_glow(),
            popup: AtPopupState::default(),
            known_mentions: vec![
                "systemd-ops".to_string(),
                "net-debug".to_string(),
                "linux-rescue".to_string(),
            ],
            is_followup: false,
            mode: vexo_protocol::ConfirmMode::Auto,
            effort: vexo_protocol::EffortLevel::Medium,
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
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_input(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "pill", "buf": snap, "time": vex.time}));
        durations.push(85);
    }
    for _ in 0..10 {
        vex.step(0.07, pal);
        let view = InputView {
            text: full.to_string(),
            cursor: full.chars().count(),
            model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
            tick: (vex.time / 0.32) as u64,
            time: vex.time,
            keystroke_glow: vex.keystroke_glow(),
            popup: AtPopupState::default(),
            known_mentions: vec![
                "systemd-ops".to_string(),
                "net-debug".to_string(),
                "linux-rescue".to_string(),
            ],
            is_followup: false,
            mode: vexo_protocol::ConfirmMode::Auto,
            effort: vexo_protocol::EffortLevel::Medium,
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
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_input(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "pill", "buf": snap, "time": vex.time}));
        durations.push(95);
    }

    // Phase 3: Loading @systemd-ops skill
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Thinking, pal);
    vex.trigger_skill_loading("systemd-ops", pal);
    let mut working = WorkingView::new(full.to_string());
    working.active_skill_banner = Some(("systemd-ops".to_string(), false));
    working.loaded_skills = vec!["systemd-ops".to_string()];
    working.thinking_active = true;
    working.thinking = "Loading @systemd-ops rules and unit baseline...".to_string();
    working.todos = vec![
        TodoItem {
            id: "1".to_string(),
            title: "Load @systemd-ops skill pack and inspect unit".to_string(),
            status: TodoStatus::InProgress,
        },
        TodoItem {
            id: "2".to_string(),
            title: "Run offline systemd-analyze security verification".to_string(),
            status: TodoStatus::Pending,
        },
    ];
    for _ in 0..24 {
        vex.step(0.065, pal);
        working.tick = (vex.time / 0.08) as u64;
        working.time = vex.time;
        working.elapsed_ms += 65;
        working.mascot_mood = MascotMood::Thinking;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "skill_loading", "buf": snap, "time": vex.time}));
        durations.push(95);
    }

    // Phase 4: Skill loaded + Code Mode hardening and verifying unit
    vex.trigger_skill_loaded("systemd-ops", pal);
    working.active_skill_banner = Some(("systemd-ops".to_string(), true));
    working.thinking_active = false;
    working.thinking = "Hardening worker.service and verifying with systemd-analyze...".to_string();
    working.steps.push(StepView {
        id: 1,
        tool: ToolBadge::Bash,
        intent: "Verify worker.service exposure <= 2.0".to_string(),
        command: Some("systemd-analyze security --offline=true worker.service".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    vex.set_mood(MascotMood::RunningBash, pal);
    for f in 0..24 {
        if f == 14 {
            working.todos[0].status = TodoStatus::Done;
            working.todos[1].status = TodoStatus::Done;
            if let Some(st) = working.steps.last_mut() {
                st.status = StepStatus::Done {
                    ok: true,
                    preview: String::new(),
                };
                st.completed_age_ms = Some(0);
            }
        }
        vex.step(0.065, pal);
        working.tick = (vex.time / 0.08) as u64;
        working.time = vex.time;
        working.elapsed_ms += 70;
        working.mascot_mood = MascotMood::RunningBash;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "skill_loaded", "buf": snap, "time": vex.time}));
        durations.push(95);
    }

    // Phase 5: Celebrate with deck verified
    working.active_skill_banner = None;
    vex.set_mood(MascotMood::Celebrate, pal);
    working.mascot_mood = MascotMood::Celebrate;
    for _ in 0..16 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.08) as u64;
        working.time = vex.time;
        working.elapsed_ms += 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "celebrate", "buf": snap, "time": vex.time}));
        durations.push(90);
    }

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn build_skill_fx_showcase_demo() -> Value {
    let pal = vexo_tui::theme::mascot_palette();
    let panel_w = 32u16;
    let panel_h = 12u16;
    let specs = [
        ("systemd-ops", "Unit Ignition Gears"),
        ("net-debug", "Packet Radar Sweep"),
        ("linux-rescue", "Boot Recovery Arc"),
        ("sec-audit", "Vault Lock Dial"),
        ("data", "Animated Charts"),
        ("media", "Audio VU Panner"),
    ];

    let mut engines: Vec<VexEngine> = specs
        .iter()
        .map(|(slug, _)| {
            let mut e = VexEngine::new();
            e.set_mood(MascotMood::Thinking, pal);
            e.trigger_skill_loading(slug, pal);
            e
        })
        .collect();

    let mut panels = Vec::new();
    for (idx, (slug, sub)) in specs.iter().enumerate() {
        panels.push(json!({"idx": idx, "slug": slug, "sub": sub}));
    }

    let mut frames = Vec::new();
    let mut durations = Vec::new();
    let mut loaded_triggered = vec![false; specs.len()];
    let stage = Rect::new(0, 0, panel_w, panel_h);

    for f in 0..48usize {
        if f == 16 {
            for (i, (slug, _)) in specs.iter().enumerate() {
                engines[i].trigger_skill_loaded(slug, pal);
                loaded_triggered[i] = true;
            }
        }
        let mut frame_panels = Vec::new();
        for engine in engines.iter_mut() {
            engine.step(0.065, pal);
            let snap = render_into_snapshot(panel_w, panel_h, |_area, buf| {
                engine.render(stage, buf, MascotTier::Full, pal);
            });
            frame_panels.push(snap);
        }
        let phase = if f < 16 {
            "skill_loading"
        } else if f == 16 {
            "skill_loaded"
        } else {
            "skill_ready"
        };
        frames.push(json!({"phase": phase, "panels": frame_panels}));
        durations.push(125);
    }

    let _ = loaded_triggered;
    json!({
        "panel_w": panel_w,
        "panel_h": panel_h,
        "panels": panels,
        "frames": frames,
        "durations": durations,
    })
}

fn build_live_steer_inspector_demo() -> Value {
    let theme = Theme::dark();
    let pal = vexo_tui::theme::mascot_palette();
    let w = 100u16;
    let h = 15u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    let base_steps = |n: usize| -> Vec<StepView> {
        vec![
            StepView {
                id: 1,
                tool: ToolBadge::Code,
                intent: "Index 460 KB collector.log via FTS5".to_string(),
                command: Some("vexo.ctx_ingest + ctx_search".to_string()),
                status: if n >= 1 {
                    StepStatus::Done {
                        ok: true,
                        preview: "Indexed 5,500 lines -> ctx_1".to_string(),
                    }
                } else {
                    StepStatus::Running
                },
                completed_age_ms: Some(180),
                completed_at: None,
            },
            StepView {
                id: 2,
                tool: ToolBadge::File,
                intent: "Patch collector.toml upstream_port and HMAC".to_string(),
                command: Some("config_set config/collector.toml".to_string()),
                status: if n >= 2 {
                    StepStatus::Done {
                        ok: true,
                        preview: "Patched 3 keys (backup saved)".to_string(),
                    }
                } else if n == 1 {
                    StepStatus::Running
                } else {
                    StepStatus::Done {
                        ok: true,
                        preview: String::new(),
                    }
                },
                completed_age_ms: Some(140),
                completed_at: None,
            },
            StepView {
                id: 3,
                tool: ToolBadge::Bash,
                intent: "Verify systemd unit exposure <= 2.5".to_string(),
                command: Some("systemd-analyze security --offline=true".to_string()),
                status: if n >= 3 {
                    StepStatus::Done {
                        ok: true,
                        preview: "Exposure 1.6 OK".to_string(),
                    }
                } else if n == 2 {
                    StepStatus::Running
                } else {
                    StepStatus::Done {
                        ok: true,
                        preview: String::new(),
                    }
                },
                completed_age_ms: Some(120),
                completed_at: None,
            },
            StepView {
                id: 4,
                tool: ToolBadge::Bash,
                intent: "Check worker.service systemd directives".to_string(),
                command: Some("systemd-analyze verify deploy/worker.service".to_string()),
                status: StepStatus::Done {
                    ok: true,
                    preview: "verify exit 0".to_string(),
                },
                completed_age_ms: Some(110),
                completed_at: None,
            },
        ]
    };

    // Phase 1: Live follow-up composer with inline @systemd-ops pill while agent works
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::RunningBash, pal);
    let mut working = WorkingView::new("fix telemetry collector pipeline".to_string());
    working.loaded_skills = vec!["systemd-ops".to_string()];
    working.todos = vec![
        TodoItem {
            id: "1".to_string(),
            title: "Diagnose collector.log and patch config".to_string(),
            status: TodoStatus::InProgress,
        },
        TodoItem {
            id: "2".to_string(),
            title: "Harden collector.service and verify pipeline".to_string(),
            status: TodoStatus::Pending,
        },
    ];
    working.known_mentions = vec!["systemd-ops".to_string(), "net-debug".to_string()];
    working.thinking_active = true;
    working.thinking =
        "Running offline security audit while user queues a follow-up...".to_string();
    working.steps = base_steps(2);
    working.elapsed_ms = 1800;

    let compose_full = "also check @systemd-ops";
    for step in 0..=compose_full.len() {
        if !compose_full.is_char_boundary(step) {
            continue;
        }
        if step % 3 != 0 && step < compose_full.len() {
            continue;
        }
        let sub = &compose_full[..step];
        working.composer = sub.to_string();
        working.composer_cursor = sub.chars().count();
        for _ in 0..3 {
            vex.step(0.07, pal);
            working.tick = (vex.time / 0.08) as u64;
            working.time = vex.time;
            working.elapsed_ms += 70;
            working.mascot_mood = MascotMood::RunningBash;
            let snap = render_into_snapshot(w, h, |area, buf| {
                render_working(area, buf, &working, &mut vex, theme);
            });
            frames.push(json!({"phase": "compose", "buf": snap, "time": vex.time}));
            durations.push(90);
        }
    }

    // Phase 2: Queued follow-up banner
    working.composer.clear();
    working.composer_cursor = 0;
    working.queued = vec!["also check @systemd-ops".to_string()];
    for _ in 0..14 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.08) as u64;
        working.time = vex.time;
        working.elapsed_ms += 70;
        working.mascot_mood = MascotMood::RunningBash;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "queued", "buf": snap, "time": vex.time}));
        durations.push(110);
    }

    // Phase 3: Immediate interrupt-and-steer
    working.queued.clear();
    working.status_flash = Some("Steering agent immediately...".to_string());
    working.steps = base_steps(3);
    for f in 0..12 {
        if f == 5 {
            working.status_flash = None;
            working.steps.push(StepView {
                id: 5,
                tool: ToolBadge::Skill,
                intent: "Audit worker.service via @systemd-ops".to_string(),
                command: Some("systemd-analyze security --offline=true".to_string()),
                status: StepStatus::Running,
                completed_age_ms: None,
                completed_at: None,
            });
        }
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.08) as u64;
        working.time = vex.time;
        working.elapsed_ms += 70;
        working.mascot_mood = MascotMood::RunningBash;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "steer", "buf": snap, "time": vex.time}));
        durations.push(100);
    }

    // Phase 4: Bounded Ctrl+O scrollable inspector with moving scrollbar thumb
    working.show_details = true;
    working.contract_criteria = vec![
        "pipeline verify_pipeline.py exits 0 (6/6)".to_string(),
        "offline exposure <= 2.0 on service".to_string(),
    ];
    working.loaded_skills = vec!["systemd-ops".to_string(), "net-debug".to_string()];
    working.bridge_notes = vec![
        (1, "ctx_ingest: 460 KB -> ctx_1 (474 KB saved)".to_string()),
        (
            2,
            "config_set x3: upstream_port, hmac_secret, max_batch".to_string(),
        ),
        (5, "exposure reduced from 9.4 to 1.5 OK".to_string()),
    ];
    working.steps.push(StepView {
        id: 5,
        tool: ToolBadge::Skill,
        intent: "Audit worker.service via @systemd-ops".to_string(),
        command: Some("systemd-analyze security --offline=true".to_string()),
        status: StepStatus::Done {
            ok: true,
            preview: "Exposure 1.5 OK (<= 2.0)".to_string(),
        },
        completed_age_ms: Some(120),
        completed_at: None,
    });
    working.todos = vec![
        TodoItem {
            id: "1".to_string(),
            title: "Diagnose collector.log and patch config".to_string(),
            status: TodoStatus::Done,
        },
        TodoItem {
            id: "2".to_string(),
            title: "Harden collector.service and verify pipeline".to_string(),
            status: TodoStatus::Done,
        },
    ];

    let scroll_stops = [0usize, 2, 5, 8, 10];
    for &scroll in &scroll_stops {
        working.inspector_scroll = Some(scroll);
        for _ in 0..10 {
            vex.step(0.07, pal);
            working.tick = (vex.time / 0.08) as u64;
            working.time = vex.time;
            working.elapsed_ms += 70;
            working.mascot_mood = MascotMood::RunningBash;
            let snap = render_into_snapshot(w, h, |area, buf| {
                render_working(area, buf, &working, &mut vex, theme);
            });
            frames.push(json!({"phase": "inspector", "buf": snap, "time": vex.time}));
            durations.push(110);
        }
    }

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn write_json(name: &str, val: &Value) {
    let dir = demo_dir();
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, serde_json::to_string(val).unwrap()).unwrap();
    eprintln!("wrote {}", path.display());
}

fn build_settings_demo() -> Value {
    let mut cfg = Config {
        provider: "gemini".to_string(),
        model: "gemini-3.5-flash".to_string(),
        effort: EffortLevel::High,
        confirm_mode: ConfirmMode::Auto,
        theme: "aurora".to_string(),
        ..Default::default()
    };
    cfg.set_active_api_key(Some("AIzaSyDemoKeyPlaceholderForPreviewOnly".to_string()));

    let w = 104u16;
    let h = 14u16;
    let mut st = SettingsState::new(cfg);
    let pal = vexo_tui::theme::mascot_palette();
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Idle, pal);
    vex.force_behavior(MicroBehavior::CuriousTiltLeft, pal);

    let mut frames = Vec::new();
    let mut durations = Vec::new();

    // Phase 1: Settings list focused on Reasoning Effort (live effort pill)
    for _ in 0..18 {
        vex.step(0.07, pal);
        st.time = vex.time;
        st.tick = (vex.time / 0.08) as u64;
        st.list_selected = 3;
        st.notice = None;
        let snap = render_into_snapshot(w, h, |area, buf| {
            st.render_with_vex(area, buf, Some(&mut vex));
        });
        frames.push(json!({"phase": "list", "buf": snap, "time": vex.time}));
        durations.push(105);
    }

    // Phase 2: Provider picker showing all 16 providers incl. Google Gemini & Anthropic
    vex.force_behavior(MicroBehavior::ChinRestPaw, pal);
    for step in 0..26 {
        vex.step(0.07, pal);
        st.time = vex.time;
        st.tick = (vex.time / 0.08) as u64;
        st.list_selected = 0;
        let mut key = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        );
        if step == 0 {
            let _ = st.handle_key(key);
        }
        if step > 0 && step < 18 {
            key = crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Down,
                crossterm::event::KeyModifiers::NONE,
            );
            let _ = st.handle_key(key);
        }
        let snap = render_into_snapshot(w, h, |area, buf| {
            st.render_with_vex(area, buf, Some(&mut vex));
        });
        frames.push(json!({"phase": "provider", "buf": snap, "time": vex.time}));
        durations.push(98);
    }

    // Phase 3: Back to list with live saved notice + mode/effort pills
    let _ = st.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    ));
    vex.force_behavior(MicroBehavior::PawWaveHello, pal);
    for _ in 0..18 {
        vex.step(0.07, pal);
        st.time = vex.time;
        st.tick = (vex.time / 0.08) as u64;
        st.list_selected = 4; // Safety Mode
        st.notice = Some(("Saved · provider Google Gemini".to_string(), Instant::now()));
        let snap = render_into_snapshot(w, h, |area, buf| {
            st.render_with_vex(area, buf, Some(&mut vex));
        });
        frames.push(json!({"phase": "saved", "buf": snap, "time": vex.time}));
        durations.push(105);
    }

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn main() {
    write_json("demo_banner.json", &build_banner_demo());
    write_json("demo_settings.json", &build_settings_demo());
    write_json("demo_inline_fix.json", &build_inline_fix_demo());
    write_json("demo_vex_showcase.json", &build_vex_showcase_demo());
    write_json("demo_context_fts.json", &build_context_fts_demo());
    write_json("demo_research_todo.json", &build_research_todo_demo());
    write_json("demo_safety_confirm.json", &build_safety_confirm_demo());
    write_json("demo_self_update.json", &build_self_update_demo());
    write_json("demo_code_mode.json", &build_code_mode_demo());
    write_json(
        "demo_skills_autocomplete.json",
        &build_skills_autocomplete_demo(),
    );
    write_json(
        "demo_skill_fx_showcase.json",
        &build_skill_fx_showcase_demo(),
    );
    write_json(
        "demo_live_steer_inspector.json",
        &build_live_steer_inspector_demo(),
    );
    for demo in build_task_trace_demos() {
        let tier = demo["tier"].as_u64().unwrap_or(0);
        write_json(&format!("demo_bench_task_{tier}.json"), &demo);
    }
}
