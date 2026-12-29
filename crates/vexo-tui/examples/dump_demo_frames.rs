use std::fs;
use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use serde_json::{Value, json};
use vexo_fx::{MascotMood, MascotTier, VexEngine};
use vexo_protocol::{RiskLevel, SummaryCard, TodoItem, TodoStatus, ToolBadge, UpdateInfo};
use vexo_tui::text::short_model_name;
use vexo_tui::theme::Theme;
use vexo_tui::ui::{
    ConfirmView, InputView, StepStatus, StepView, UpdatePromptView, UpdateView, WorkingView,
    render_confirm, render_input, render_update, render_working,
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
        "logs" => ToolBadge::Logs,
        "file" => ToolBadge::File,
        "find" => ToolBadge::Find,
        "web" => ToolBadge::Web,
        "ctx" => ToolBadge::Ctx,
        "todo" => ToolBadge::Todo,
        "done" => ToolBadge::Finish,
        _ => ToolBadge::Bash,
    }
}

fn build_hero_demo() -> Value {
    let theme = Theme::dark();
    let w = 100u16;
    let h = 12u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    // 1) Composer idle + typing (slow readable pacing: 70ms per frame)
    let mut vex = VexEngine::new();
    let pal = theme.fx_palette();
    let prompt = "check the error above and fix nginx";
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

    // 5) Inline diff confirmation (34 frames)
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

    // 6) RunningBash (28 frames)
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

    // 7) Celebrate hop & fireworks (22 frames)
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

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn build_todo_web_demo() -> Value {
    let theme = Theme::dark();
    let pal = theme.fx_palette();
    let w = 100u16;
    let h = 12u16;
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

    json!({
        "width": w,
        "height": h,
        "frames": frames,
        "durations": durations,
    })
}

fn build_mascot_demo() -> Value {
    let theme = Theme::dark();
    let pal = theme.fx_palette();
    let panel_w = 32u16;
    let panel_h = 12u16;
    let stage = Rect::new(0, 0, 32, 12);
    let panels = [
        ("idle", "curious -> wink -> bounce"),
        ("typing", "tracks cursor & combo nod"),
        ("sleepy", "dozes, snore & wake jump"),
        ("thinking", "orbit gems -> eureka spark"),
        ("scanning", "visor laser -> target lock"),
        ("running", "weld sparks -> turbo boost"),
        ("celebrate", "hop -> spin dance -> fireworks"),
        ("oops", "X X shudder -> sweat drop"),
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
    engines[6].set_mood(MascotMood::Celebrate, pal);
    engines[7].set_mood(MascotMood::Error, pal);

    // Pre-seed sleepy (13.6s idle so zZz is active)
    for _ in 0..170 {
        engines[2].step(0.08, pal);
    }

    let mut frames = Vec::new();
    let mut durations = Vec::new();
    for frame_idx in 0..64 {
        for (i, eng) in engines.iter_mut().enumerate() {
            if i == 1 && frame_idx % 2 == 0 {
                eng.on_keystroke(((frame_idx as f32 / 64.0) % 1.0).clamp(0.0, 1.0));
            }
            if i == 2 && frame_idx == 38 {
                eng.on_keystroke(0.25);
            } else if i == 2 && frame_idx > 38 {
                eng.steer_mood(MascotMood::WakePerk, pal);
            }
            eng.step(0.08, pal);
        }
        if frame_idx % 2 == 0 {
            let mut panel_bufs = Vec::with_capacity(8);
            for eng in &mut engines {
                let snap = render_into_snapshot(panel_w, panel_h, |_area, buf| {
                    eng.render(stage, buf, MascotTier::Full, pal);
                });
                panel_bufs.push(snap);
            }
            frames.push(json!({"panels": panel_bufs}));
            durations.push(160);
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

fn build_update_demo() -> Value {
    let theme = Theme::dark();
    let pal = theme.fx_palette();
    let w = 100u16;
    let h = 12u16;
    let mut frames = Vec::new();
    let mut durations = Vec::new();

    let mut vex = VexEngine::new();
    let info = UpdateInfo {
        current: "0.0.5".to_string(),
        latest: "0.0.6".to_string(),
        release_url: "https://github.com/maxy618/vexo/releases/tag/v0.0.6".to_string(),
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
                tick: (vex.time / 0.07) as u64,
                time: vex.time,
            },
        };
        let snap = render_into_snapshot(w, h, |area, buf| {
            render_update(area, buf, &view, &mut vex, theme);
        });
        frames.push(json!({"phase": "prompt", "buf": snap}));
        durations.push(70);
    }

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

    vex.set_mood(MascotMood::Celebrate, pal);
    for _ in 0..36 {
        vex.step(0.07, pal);
        let view = UpdatePromptView {
            update: UpdateView {
                info: info.clone(),
                installing: false,
                result: Some(Ok("0.0.6".to_string())),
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
    }
}

fn build_task_trace_demos() -> Vec<Value> {
    let theme = Theme::dark();
    let pal = theme.fx_palette();
    let dir = demo_dir();
    let w = 96u16;
    let h = 12u16;
    let mut out = Vec::new();

    for tier in 1..=5usize {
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
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        // Choose up to 6 chronological steps representing the real run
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
        let prompt_display: String = prompt.chars().take(80).collect();
        for f in 0..12 {
            vex.on_keystroke((f as f32 / 11.0).clamp(0.0, 1.0));
            vex.step(0.07, pal);
            let view = InputView {
                text: prompt_display.clone(),
                cursor: prompt_display.chars().count(),
                model_label: short_model_name("nvidia/nemotron-3.5-super-vl:free"),
                tick: (vex.time / 0.07) as u64,
                time: vex.time,
                keystroke_glow: vex.keystroke_glow(),
            };
            let snap = render_into_snapshot(w, h, |area, buf| {
                render_input(area, buf, &view, &mut vex, theme);
            });
            frames.push(json!({"phase": "prompt", "buf": snap}));
            durations.push(90);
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

            // Sync todos from closest real todo snapshot at or before this step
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
                note.lines().next().unwrap_or("").chars().take(90).collect()
            } else {
                format!("Executing {}...", intent)
            };

            // Show up to 3 recent steps strictly up to real_idx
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

            // Establish mood per tool + activity
            let mood = match badge {
                ToolBadge::Web => MascotMood::WebSearch,
                ToolBadge::Find | ToolBadge::Ctx | ToolBadge::Logs => MascotMood::SysSearch,
                ToolBadge::Bash => MascotMood::RunningBash,
                ToolBadge::File => MascotMood::EditingFile,
                ToolBadge::Todo => MascotMood::TodoPlan,
                ToolBadge::Finish => MascotMood::Celebrate,
            };
            vex.set_mood(mood, pal);
            working.mascot_mood = mood;

            for f in 0..12 {
                // First 3 frames show running state, last 9 show done state with ripple
                if f == 3 {
                    if let Some(last) = working.steps.last_mut() {
                        last.status = StepStatus::Done {
                            ok,
                            preview: String::new(),
                        };
                        last.completed_age_ms = Some(0);
                    }
                    // Occasionally nudge todo progression midway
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
                frames.push(json!({"phase": phase, "buf": snap}));
                durations.push(80);
            }
        }

        // Final ending phase: celebrate or error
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
                "buf": snap
            }));
            durations.push(80);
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

fn write_json(name: &str, val: &Value) {
    let dir = demo_dir();
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, serde_json::to_string(val).unwrap()).unwrap();
    eprintln!("wrote {}", path.display());
}

fn main() {
    write_json("demo_hero.json", &build_hero_demo());
    write_json("demo_todo_web.json", &build_todo_web_demo());
    write_json("demo_mascot.json", &build_mascot_demo());
    write_json("demo_update.json", &build_update_demo());
    for demo in build_task_trace_demos() {
        let tier = demo["tier"].as_u64().unwrap_or(0);
        write_json(&format!("demo_task_{tier}.json"), &demo);
    }
}
