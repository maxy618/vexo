use std::fs;
use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use serde_json::{Value, json};
use vexo_fx::{FxPalette, MascotMood, VexEngine};
use vexo_protocol::{RiskLevel, SummaryCard, TodoItem, TodoStatus, ToolBadge, UpdateInfo};
use vexo_tui::text::short_model_name;
use vexo_tui::theme::Theme;
use vexo_tui::ui::{
    ConfirmView, InputView, StepStatus, StepView, UpdatePromptView, UpdateView, WorkingView,
    render_confirm, render_input, render_update, render_working,
};

fn out_dir() -> PathBuf {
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

fn build_hero_demo() -> Value {
    let theme = Theme::dark();
    let w = 100u16;
    let h = 10u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    // 1) Composer idle + typing (slow readable pacing: 70ms per frame)
    let mut vex = VexEngine::new();
    let pal = theme.fx_palette();
    let prompt = "check the error above and fix nginx";
    // Idle warmup (12 frames = 0.84s)
    for _ in 0..12 {
        vex.step(0.07, pal);
        let view = InputView {
            text: String::new(),
            cursor: 0,
            model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
            tick: (vex.time / 0.07) as u64,
            time: vex.time,
            keystroke_glow: 0.0,
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_input(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "composer", "buf": snap}));
        durations.push(70);
    }
    // Typing 2 chars every 2 frames
    let chars: Vec<char> = prompt.chars().collect();
    for step in (2..=chars.len()).step_by(2) {
        let sub: String = chars[..step].iter().collect();
        let cursor = sub.chars().count();
        let ratio = cursor as f32 / chars.len() as f32;
        vex.on_keystroke(ratio);
        for sub_f in 0..2 {
            vex.step(0.07, pal);
            if sub_f == 1 && step < chars.len() {
                vex.on_keystroke(ratio);
            }
            let view = InputView {
                text: sub.clone(),
                cursor,
                model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
                tick: (vex.time / 0.07) as u64,
                time: vex.time,
                keystroke_glow: vex.keystroke_glow(),
            };
            let snap = render_into_snapshot(w, h, |area, buf| {
                render_input(area, buf, &view, &mut vex, theme);
            });
            frames.push(json!({"phase": "typing", "buf": snap}));
            durations.push(70);
        }
    }

    // 2) Thinking (28 frames = 1.96s)
    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::Thinking, pal);
    let mut working = WorkingView::new(prompt.to_string());
    working.thinking = "Reading nginx error and checking server_name directive...".to_string();
    working.mascot_mood = MascotMood::Thinking;
    for f in 0..28 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 800 + f * 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "thinking", "buf": snap}));
        durations.push(70);
    }

    // 3) SysSearch / ctx_search (26 frames = 1.82s)
    working.todos = vec![
        TodoItem {
            id: "1".to_string(),
            title: "Inspect nginx config".to_string(),
            status: TodoStatus::Done,
        },
        TodoItem {
            id: "2".to_string(),
            title: "Fix syntax in nginx.conf".to_string(),
            status: TodoStatus::InProgress,
        },
        TodoItem {
            id: "3".to_string(),
            title: "Verify nginx config".to_string(),
            status: TodoStatus::Pending,
        },
    ];
    working.thinking_active = false;
    working.thinking = "Located stray semicolon at /etc/nginx/nginx.conf:14".to_string();
    working.todos[0].status = TodoStatus::Done;
    working.todos[1].status = TodoStatus::InProgress;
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
        intent: "Searching indexed config: server_name".to_string(),
        command: Some("ctx_search server_name".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    for f in 0..26 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 2760 + f * 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "scan", "buf": snap}));
        durations.push(70);
    }

    // 4) EditingFile (26 frames = 1.82s)
    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 2) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
        s.completed_age_ms = Some(90);
    }
    working.thinking = "Patching stray semicolon and saving atomic backup...".to_string();
    vex.set_mood(MascotMood::EditingFile, pal);
    working.mascot_mood = MascotMood::EditingFile;
    working.steps.push(StepView {
        id: 3,
        tool: ToolBadge::File,
        intent: "Editing /etc/nginx/nginx.conf".to_string(),
        command: Some("edit /etc/nginx/nginx.conf".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    for f in 0..26 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 4580 + f * 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "edit", "buf": snap}));
        durations.push(70);
    }

    // 5) Inline diff confirmation (34 frames = 2.38s)
    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 3) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
    }
    working.todos[1].status = TodoStatus::Done;
    working.todos[2].status = TodoStatus::InProgress;
    vex.set_mood(MascotMood::Confirm, pal);
    let confirm = ConfirmView {
        intent: "Remove stray semicolon in nginx.conf".to_string(),
        command: "edit_file /etc/nginx/nginx.conf".to_string(),
        diff_preview: Some(
            "- L14: server_name example.local;;\n+ L14: server_name example.local;".to_string(),
        ),
        show_command: true,
        risk: RiskLevel::Mutating,
        tick: 0,
        time: 0.0,
    };
    for _ in 0..34 {
        vex.step(0.07, pal);
        let mut c = confirm.clone();
        c.tick = (vex.time / 0.07) as u64;
        c.time = vex.time;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_confirm(area, buf, &c, &mut vex, theme);
        });
        frames.push(json!({"phase": "confirm", "buf": snap}));
        durations.push(70);
    }

    // 6) RunningBash (28 frames = 1.96s)
    vex.set_mood(MascotMood::RunningBash, pal);
    working.mascot_mood = MascotMood::RunningBash;
    working.thinking = "Verifying config syntax before restart...".to_string();
    working.steps.push(StepView {
        id: 4,
        tool: ToolBadge::Bash,
        intent: "Testing nginx config syntax".to_string(),
        command: Some("nginx -t".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    for f in 0..28 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 7200 + f * 70;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "bash", "buf": snap}));
        durations.push(70);
    }

    // 7) Celebrate hop & fireworks (22 frames = 1.54s)
    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 4) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
        s.completed_age_ms = Some(80);
    }
    working.todos[2].status = TodoStatus::Done;
    working.thinking_active = false;
    working.thinking = "nginx -t succeeded".to_string();
    vex.set_mood(MascotMood::Celebrate, pal);
    working.mascot_mood = MascotMood::Celebrate;
    for f in 0..22 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 9100 + f * 70;
        for s in &mut working.steps {
            if let Some(a) = s.completed_age_ms {
                s.completed_age_ms = Some(a.saturating_sub(70));
            }
        }
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "celebrate", "buf": snap}));
        durations.push(70);
    }

    let card = SummaryCard {
        summary: "Fixed nginx startup: removed the stray semicolon in /etc/nginx/nginx.conf:14 and verified syntax.".to_string(),
        details: vec![
            "Checked indexed config lines for server_name directive.".to_string(),
            "Restarted nginx.service cleanly.".to_string(),
        ],
        next_step: None,
        steps_count: 5,
        tool_counts: vec![
            ("logs".to_string(), 1),
            ("ctx".to_string(), 1),
            ("file".to_string(), 1),
            ("bash".to_string(), 2),
        ],
        elapsed_ms: 4200,
        trace_id: 1,
        ctx_saved_bytes: 49_152,
    };

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
        "summary": card,
    })
}

fn build_todo_web_demo() -> Value {
    let theme = Theme::dark();
    let pal = theme.fx_palette();
    let w = 100u16;
    let h = 10u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    let mut vex = VexEngine::new();
    vex.set_mood(MascotMood::TodoPlan, pal);
    let mut working = WorkingView::new("research ratatui and update README".to_string());
    working.todos = vec![
        TodoItem {
            id: "1".to_string(),
            title: "Search web for Ratatui docs".to_string(),
            status: TodoStatus::InProgress,
        },
        TodoItem {
            id: "2".to_string(),
            title: "Fetch and index docs".to_string(),
            status: TodoStatus::Pending,
        },
        TodoItem {
            id: "3".to_string(),
            title: "Update README section".to_string(),
            status: TodoStatus::Pending,
        },
        TodoItem {
            id: "4".to_string(),
            title: "Verify final diff".to_string(),
            status: TodoStatus::Pending,
        },
    ];
    working.thinking = "Building search plan for Ratatui docs...".to_string();
    for f in 0..18 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 500 + f * 70;
        working.mascot_mood = MascotMood::TodoPlan;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "plan", "buf": snap}));
        durations.push(70);
    }

    // WebSearch radar waves (30 frames = 2.1s)
    vex.set_mood(MascotMood::WebSearch, pal);
    working.thinking_active = false;
    working.thinking = "Querying docs, GitHub, and wiki sources...".to_string();
    working.steps.push(StepView {
        id: 1,
        tool: ToolBadge::Todo,
        intent: "Updating task checklist".to_string(),
        command: None,
        status: StepStatus::Done {
            ok: true,
            preview: String::new(),
        },
        completed_age_ms: Some(100),
        completed_at: None,
    });
    working.steps.push(StepView {
        id: 2,
        tool: ToolBadge::Web,
        intent: "Searching web: ratatui inline viewport".to_string(),
        command: Some("web_search ratatui inline viewport".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    for f in 0..30 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 1760 + f * 70;
        working.mascot_mood = MascotMood::WebSearch;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "web", "buf": snap}));
        durations.push(70);
    }

    // SysSearch ctx index + expanded todos (28 frames = 1.96s)
    working.show_details = true;
    working.todos[0].status = TodoStatus::Done;
    working.todos[1].status = TodoStatus::InProgress;
    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 2) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
    }
    working.thinking = "Indexed 31 KB docs into ctx_1".to_string();
    working.steps.push(StepView {
        id: 3,
        tool: ToolBadge::Ctx,
        intent: "Searching indexed docs: inline viewport".to_string(),
        command: Some("ctx_search inline viewport".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    vex.set_mood(MascotMood::SysSearch, pal);
    for f in 0..28 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 3860 + f * 70;
        working.mascot_mood = MascotMood::SysSearch;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "ctx", "buf": snap}));
        durations.push(70);
    }

    // EditingFile (28 frames = 1.96s)
    working.todos[1].status = TodoStatus::Done;
    working.todos[2].status = TodoStatus::InProgress;
    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 3) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
    }
    working.thinking = "Updating README inline companion section...".to_string();
    working.steps.push(StepView {
        id: 4,
        tool: ToolBadge::File,
        intent: "Editing README.md".to_string(),
        command: Some("edit README.md".to_string()),
        status: StepStatus::Running,
        completed_age_ms: None,
        completed_at: None,
    });
    vex.set_mood(MascotMood::EditingFile, pal);
    for f in 0..28 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 5820 + f * 70;
        working.mascot_mood = MascotMood::EditingFile;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "edit", "buf": snap}));
        durations.push(70);
    }

    // Celebrate (20 frames = 1.4s)
    working.todos[2].status = TodoStatus::Done;
    working.todos[3].status = TodoStatus::Done;
    if let Some(s) = working.steps.iter_mut().find(|s| s.id == 4) {
        s.status = StepStatus::Done {
            ok: true,
            preview: String::new(),
        };
    }
    vex.set_mood(MascotMood::Celebrate, pal);
    for f in 0..20 {
        vex.step(0.07, pal);
        working.tick = (vex.time / 0.07) as u64;
        working.time = vex.time;
        working.elapsed_ms = 7780 + f * 70;
        working.mascot_mood = MascotMood::Celebrate;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_working(area, buf, &working, &mut vex, theme);
        });
        frames.push(json!({"phase": "celebrate", "buf": snap}));
        durations.push(70);
    }

    let card = SummaryCard {
        summary:
            "Researched Ratatui inline viewport docs and updated README.md with verified details."
                .to_string(),
        details: vec!["Indexed 31 KB of docs via Context Mode.".to_string()],
        next_step: None,
        steps_count: 5,
        tool_counts: vec![
            ("web".to_string(), 2),
            ("ctx".to_string(), 1),
            ("file".to_string(), 1),
            ("todo".to_string(), 2),
        ],
        elapsed_ms: 6800,
        trace_id: 14,
        ctx_saved_bytes: 31_744,
    };

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
        "summary": card,
    })
}

fn build_mascot_demo() -> Value {
    let theme = Theme::dark();
    let pal = theme.fx_palette();
    let panel_w = 28u16;
    let panel_h = 10u16;
    let stage = Rect::new(0, 0, 28, 10);
    let panels = [
        ("idle", "blink, glance & ear flick"),
        ("typing", "tracks cursor & paw taps"),
        ("sleepy", "dozing with zZz"),
        ("thinking", "orbiting 3D crystals"),
        ("radar", "web radar shockwaves"),
        ("scanning", "holo laser scan"),
        ("bash", "weld sparks & >_"),
        ("celebrate", "victory hop & fireworks"),
    ];

    // Run 8 independent VexEngines simultaneously for 50 frames (~3.75s)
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
    engines[4].set_mood(MascotMood::WebSearch, pal);
    engines[5].set_mood(MascotMood::SysSearch, pal);
    engines[6].set_mood(MascotMood::RunningBash, pal);
    engines[7].set_mood(MascotMood::Celebrate, pal);

    // Pre-seed sleepy (12.8s idle so zZz is active!), thinking, radar, scan, bash, celebrate
    for _ in 0..182 {
        engines[2].step(0.07, pal);
    }
    for _ in 0..25 {
        engines[3].step(0.07, pal);
        engines[4].step(0.07, pal);
        engines[5].step(0.07, pal);
        engines[6].step(0.07, pal);
        engines[7].step(0.07, pal);
    }

    let mut frames = Vec::new();
    let mut durations = Vec::new();
    for frame_idx in 0..50 {
        for (i, eng) in engines.iter_mut().enumerate() {
            if i == 1 && frame_idx % 3 == 0 {
                eng.on_keystroke(((frame_idx as f32 / 50.0) % 1.0).clamp(0.0, 1.0));
            }
            if i == 2 && frame_idx == 34 {
                // Dozing wakes up with spring perk & exclamation!
                eng.on_keystroke(0.2);
            } else if i == 2 && frame_idx > 34 {
                eng.steer_mood(MascotMood::WakePerk, pal);
            }
            eng.step(0.075, pal);
        }
        let mut panel_bufs = Vec::with_capacity(8);
        for eng in &mut engines {
            let snap = render_into_snapshot(panel_w, panel_h, |_area, buf| {
                eng.render(stage, buf, vexo_fx::MascotTier::Full, pal);
            });
            panel_bufs.push(snap);
        }
        frames.push(json!({"panels": panel_bufs}));
        durations.push(75);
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

fn build_update_demo() -> Value {
    let theme = Theme::dark();
    let pal = theme.fx_palette();
    let w = 100u16;
    let h = 10u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    let mut vex = VexEngine::new();
    let info = UpdateInfo {
        current: "0.0.4".to_string(),
        latest: "0.0.5".to_string(),
        release_url: "https://github.com/maxy618/vexo/releases/tag/v0.0.5".to_string(),
        asset_url: None,
        checksums_url: None,
    };

    // 1) Prompt waiting [y] update  [n] skip (22 frames = 1.54s)
    for f in 0..22 {
        vex.step(0.07, pal);
        let view = UpdatePromptView {
            update: UpdateView {
                info: info.clone(),
                installing: false,
                result: None,
                tick: (vex.time / 0.07) as u64,
                time: vex.time,
            },
        };
        let _ = f;
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_update(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "prompt", "buf": snap}));
        durations.push(70);
    }

    // 2) Updating download rain (32 frames = 2.24s)
    vex.set_mood(MascotMood::Updating, pal);
    for _ in 0..32 {
        vex.step(0.07, pal);
        let view = UpdatePromptView {
            update: UpdateView {
                info: info.clone(),
                installing: true,
                result: None,
                tick: (vex.time / 0.07) as u64,
                time: vex.time,
            },
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_update(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "downloading", "buf": snap}));
        durations.push(70);
    }

    // 3) Celebrating updated (36 frames = 2.52s)
    vex.set_mood(MascotMood::Celebrate, pal);
    for _ in 0..36 {
        vex.step(0.07, pal);
        let view = UpdatePromptView {
            update: UpdateView {
                info: info.clone(),
                installing: false,
                result: Some(Ok("0.0.5".to_string())),
                tick: (vex.time / 0.07) as u64,
                time: vex.time,
            },
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_update(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "updated", "buf": snap}));
        durations.push(70);
    }

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn write_json(name: &str, val: &Value) {
    let dir = out_dir();
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, serde_json::to_string(val).unwrap()).unwrap();
    eprintln!("wrote {}", path.display());
}

fn main() {
    let pal = FxPalette::dark();
    let _ = pal;
    write_json("demo_hero.json", &build_hero_demo());
    write_json("demo_todo_web.json", &build_todo_web_demo());
    write_json("demo_mascot.json", &build_mascot_demo());
    write_json("demo_update.json", &build_update_demo());
}
