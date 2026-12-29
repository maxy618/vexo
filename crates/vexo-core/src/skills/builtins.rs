use super::{SkillCapabilities, SkillPack, SkillSource};

pub const PPTX_HELPER_PY: &str = include_str!("scripts/pptx_helper.py");
pub const DOCX_HELPER_PY: &str = include_str!("scripts/docx_helper.py");
pub const PDF_HELPER_PY: &str = include_str!("scripts/pdf_helper.py");
pub const OPS_HELPERS_PY: &str = include_str!("scripts/ops_helpers.py");

pub fn builtin_skills() -> Vec<SkillPack> {
    vec![
        pptx_skill(),
        docx_skill(),
        pdf_skill(),
        media_skill(),
        systemd_ops_skill(),
        net_debug_skill(),
        data_skill(),
        linux_rescue_skill(),
        sec_audit_skill(),
    ]
}

fn pptx_skill() -> SkillPack {
    SkillPack {
        name: "pptx".to_string(),
        title: "Document Studio: Slides (.pptx)".to_string(),
        description: "Builds studio-grade 16:9 OOXML presentations with 6 gradient themes, 13 designer layouts (cards, stats, timeline, process, comparison, chart, quote, table, code, image_split), embedded images, and deterministic verification without Vision.".to_string(),
        triggers: vec![
            ".pptx".into(),
            "pptx".into(),
            "powerpoint".into(),
            "presentation".into(),
            "slides".into(),
            "slide deck".into(),
            "deck".into(),
            "презентац".into(),
            "слайд".into(),
            "колоду".into(),
            "колода".into(),
        ],
        capabilities: SkillCapabilities {
            net: false,
            fs_scope: "workspace".into(),
            requires_bins: vec!["python3".into()],
            py_packages: vec![],
        },
        instructions: r#"# @pptx - Studio Slides (.pptx)

Use `vexo_skill.build_deck(spec, out_path)` and `vexo_skill.verify_deck(out_path, render_dir)`.
Never hand-write raw PresentationML XML or dump plain bullet walls.

## Design Standards (Non-Negotiable)
- Write all slide copy in the user's language with concrete substance (no generic filler or placeholders).
- Plan 7-12 slides for real presentations: Title -> Section/Big Idea -> varied body layouts -> Takeaways / Next Steps.
- NEVER repeat the same layout back-to-back. Mix at least 4 distinct layout types across a deck.
- Keep slides scannable: max 4-5 concise items per card/column; lead each bullet with `"Bold Lead: concrete detail"` so `build_deck` auto-bolds the lead phrase.
- Use real numbers in `stats` and `chart` layouts (never dummy values unless explicitly labeled as estimates).
- Pick a coherent theme: `midnight`, `obsidian`, `slate`, `executive`, `editorial`, or `clean`.

## 13 Visual Layouts
- `title`: title slide (gradient backdrop, glow orb, kicker pill): `title`, `subtitle`, `section_label`, optional `notes`.
- `section`: chapter divider with large numeral: `title`, `subtitle`, `section_label`.
- `cards` / `grid` (3-col for 3 cards, 2x2 for 4 cards): `title`, `cards: [{"title": "Short Head", "text": "Bold Lead: detail..."}]`. Upgraded numbered cards with colored stripes and rounded borders.
- `bullets`: upgrades automatically to numbered 3- or 4-card grid (`title`, `bullets: ["Lead: detail", ...]`).
- `two_col`: side-by-side cards (`title`, `columns: [{"heading": "A", "bullets": ["..."]}, {"heading": "B", "bullets": ["..."]}]`).
- `stats`: bold KPI cards + bottom takeaway bar (`title`, `metrics: [{"value": "42%", "label": "...", "unit": "YoY", "delta": "+8pt"}]`, `takeaway`).
- `timeline`: connected horizontal milestones (`title`, `steps: [{"phase": "Q1", "title": "...", "text": "..."}]`, 3-5 steps).
- `process` / `flow`: step cards with top step header (`title`, `steps: [{"title": "...", "text": "..."}]`, 3-4 steps).
- `comparison`: contrast cards A vs B (`title`, `sides: [{"heading": "Before", "bullets": ["..."]}, {"heading": "After", "bullets": ["..."]}]`).
- `chart`: rendered antialiased bar/column PNG chart + insights card (`title`, `chart_type: "bar"|"columns"`, `bars: [{"label": "A", "value": 64, "unit": "%"}]`, optional `insights_title`, `insights: ["..."]`).
- `quote`: large typographic pull-quote (`quote`, `author`).
- `table`: framed alternating-row table (`title`, `headers`, `rows`).
- `code`: IDE window panel with titlebar dots (`title`, `filename`, `code`).
- `image` / `image_split`: embed local PNG/JPG (`title`, `image`, `caption`, optional `bullets`).

## Workflow
1. Draft structured JSON spec tailored to the user's topic, audience, and requested slide count.
2. Call `vexo_skill.build_deck(spec, out_pptx)`.
3. Call `vexo_skill.verify_deck(out_pptx, render_dir=...)` and fix every `errors` entry until `ok: true`.
4. Report the output path, slide breakdown, theme, and verification status."#.to_string(),
        helper_py: Some(PPTX_HELPER_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn docx_skill() -> SkillPack {
    SkillPack {
        name: "docx".to_string(),
        title: "Document Studio: Word (.docx)".to_string(),
        description: "Builds polished OOXML Word documents with GOST 30/15/20/20mm or modern/executive presets, inline bold/italic/code runs, running header + PAGE footer, KPI tables, timelines, quotes, embedded images, and LibreOffice layout checks.".to_string(),
        triggers: vec![
            ".docx".into(),
            "docx".into(),
            "word doc".into(),
            "word document".into(),
            "гост".into(),
            "gost".into(),
            "реферат".into(),
            "отчет в ворд".into(),
            "отчёт в ворд".into(),
            "документ".into(),
        ],
        capabilities: SkillCapabilities {
            net: false,
            fs_scope: "workspace".into(),
            requires_bins: vec!["python3".into()],
            py_packages: vec![],
        },
        instructions: r#"# @docx - Document Studio Word

Use `vexo_skill.build_docx(spec, out_docx)` and `vexo_skill.verify_docx(out_docx, ...)`.
Never emit raw Markdown inside Word XML; inline `**bold**`, `*italic*`, and `` `code` `` are converted automatically.

## Design Standards
- Match the user's language and writing style. Preserve structure with crisp headings (`w:keepNext`), readable paragraphs, and structured tables/cards.
- Presets: `gost` (A4, 30/15/20/20mm, 14pt Liberation Serif, 1.5 spacing, 12.5mm indent), `modern` (11pt sans), `executive` (tight margins, 11pt).
- Document includes a crisp running header and automatic `Page N` footer; using a `cover` block gives a clean title page without header/footer clutter.

## Blocks Schema
- `{"type": "cover", "kicker": "REPORT", "title": "...", "subtitle": "...", "meta": ["Author: ...", "Date: ..."]}`
- `{"type": "heading", "level": 1, "text": "1. Overview"}`
- `{"type": "paragraph", "text": "Text with **bold**, *italic*, and `code`."}`
- `{"type": "bullets", "items": ["..."]}` / `{"type": "numbered", "items": ["..."]}`
- `{"type": "kpi_row", "items": [{"value": "99.9%", "label": "Uptime"}]}` (2-4 KPI cells)
- `{"type": "table", "headers": ["A", "B"], "rows": [["1", "2"]]}`
- `{"type": "callout", "title": "Key Note", "text": "..."}`
- `{"type": "quote", "text": "...", "author": "..."}`
- `{"type": "code", "text": "..."}` / `{"type": "divider"}`
- `{"type": "image", "path": "/abs/path.png", "caption": "..."}`

## Workflow
1. Compose structured spec with rich prose, tables, and KPI/visual blocks.
2. Call `vexo_skill.build_docx(spec, out_docx)`.
3. Call `vexo_skill.verify_docx(out_docx, expected_margins_mm=..., render_dir=...)` and fix any `errors` until `ok: true`."#.to_string(),
        helper_py: Some(DOCX_HELPER_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn pdf_skill() -> SkillPack {
    SkillPack {
        name: "pdf".to_string(),
        title: "Document Studio: PDF".to_string(),
        description: "Builds formatted A4 PDF documents with running headers, page/pages footers, KPI cards, 2-column panels, vector SVG charts, timelines, quotes, images, and automated verification.".to_string(),
        triggers: vec![
            ".pdf".into(),
            "pdf".into(),
            "отчет pdf".into(),
            "отчёт pdf".into(),
            "договор".into(),
            "report pdf".into(),
        ],
        capabilities: SkillCapabilities {
            net: false,
            fs_scope: "workspace".into(),
            requires_bins: vec!["python3".into()],
            py_packages: vec![],
        },
        instructions: r#"# @pdf - Document Studio PDF

Use `vexo_skill.build_pdf(spec, out_pdf)` and `vexo_skill.verify_pdf(out_pdf, required_text=[...], render_dir=...)`.
Presets: `modern`, `report`, `executive`, `gost` plus custom `margins_mm`.

## Craft & Schema
- Write in the user's language with clear structure: `cover` -> numbered sections -> supporting tables/charts/callouts -> conclusion.
- Supports inline `**bold**`, `*italic*`, `` `code` ``.
- Blocks: `cover`, `heading`, `paragraph`, `bullets`, `numbered`, `kpi_row`, `two_col`, `chart` (inline SVG bar chart with `items: [{"label": "...", "value": 80}]`), `timeline`, `quote`, `divider`, `image` (`path`, `caption`), `table`, `code`, `callout`, `page_break`.

## Workflow
1. Compose spec with rich, concrete information and visual blocks.
2. Call `vexo_skill.build_pdf(spec, out_pdf)`.
3. Call `vexo_skill.verify_pdf(out_pdf, required_text=[...], render_dir=...)` and confirm `ok: true`."#.to_string(),
        helper_py: Some(PDF_HELPER_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn media_skill() -> SkillPack {
    SkillPack {
        name: "media".to_string(),
        title: "Media & Audio Processing".to_string(),
        description: "Probes, trims, transcodes, extracts audio/frames, converts video to optimized GIFs, and concatenates streams with ffmpeg/ffprobe while preserving stream quality.".to_string(),
        triggers: vec![
            "ffmpeg".into(),
            "ffprobe".into(),
            "convert video".into(),
            "audio".into(),
            "видео".into(),
            "звук".into(),
            "mp4".into(),
            "mkv".into(),
            "webm".into(),
            "gif".into(),
        ],
        capabilities: SkillCapabilities {
            net: false,
            fs_scope: "workspace".into(),
            requires_bins: vec!["ffmpeg".into(), "ffprobe".into()],
            py_packages: vec![],
        },
        instructions: r#"# @media - Media Processing

## Available Helpers (`vexo_skill.*`)
- `probe_media(path)` - ffprobe summary (duration, codec, width/height, fps, streams).
- `trim_media(src, dst, start="00:00:05", duration="10")` - frame-accurate clip.
- `transcode_video(src, dst, crf=22, scale=None)` - H.264/AAC with `+faststart`.
- `extract_audio(src, dst, bitrate="192k")` - extract `.mp3` or `.m4a`/`.wav`.
- `extract_frames(src, out_dir, fps="1", max_frames=40)` - periodic PNG frames.
- `video_to_gif(src, dst, fps=12, width=640, start="00:00:00", duration=None)` - 2-pass palette GIF.
- `concat_media(parts, dst)` - lossless stream-copy concatenation.

## Workflow
1. Always call `vexo_skill.probe_media(src)` first and inspect duration/codecs/streams.
2. Choose the matching helper (or explicit `-map 0:v:0 -map 0:a:0?` ffmpeg flags).
3. Re-probe the output file to confirm non-zero duration, dimensions, and codec."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn systemd_ops_skill() -> SkillPack {
    SkillPack {
        name: "systemd-ops".to_string(),
        title: "Systemd Units & Services".to_string(),
        description: "Creates, hardens, and debugs system and user systemd units with template generation, offline security exposure scoring, calendar validation, and journal triage.".to_string(),
        triggers: vec![
            "systemd".into(),
            "systemctl".into(),
            "systemd unit".into(),
            ".service".into(),
            ".timer".into(),
            "сервис".into(),
            "демон".into(),
            "автозапуск".into(),
        ],
        capabilities: SkillCapabilities {
            net: false,
            fs_scope: "system".into(),
            requires_bins: vec!["systemctl".into()],
            py_packages: vec![],
        },
        instructions: r#"# @systemd-ops - Systemd Unit Operations

## Available Helpers (`vexo_skill.*`)
- `unit_status_and_logs(unit, lines=40)` - status + recent journal lines.
- `list_failed_units()` - all currently failed units.
- `check_systemd_unit(path)` - runs `systemd-analyze verify` and offline `systemd-analyze security --offline=true --no-pager <path>` directly on the unit file (never copy units into `/etc/systemd/system` just to audit).
- `check_calendar(expr, iterations=6)` - validates `OnCalendar=` triggers.
- `generate_hardened_service(name, exec_start, description="", writable_paths=[...], out_path=...)` - produces a hardened DynamicUser + sandboxed `.service` unit.
- `boot_blame(lines=12)` - slowest boot services.

## Workflow
1. Inspect existing unit state (`unit_status_and_logs`) and failed units.
2. Patch unit files with `config_set` / `edit_file` or generate a hardened unit via `generate_hardened_service`.
3. Validate offline with `check_systemd_unit(path)` (aim for exposure <= 2.0) and `check_calendar` for timers.
4. Reload (`systemctl --user daemon-reload` or `sudo systemctl daemon-reload` when needed) and verify active state after restart."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn net_debug_skill() -> SkillPack {
    SkillPack {
        name: "net-debug".to_string(),
        title: "Network & WireGuard Diagnostics".to_string(),
        description: "Diagnoses DNS, routing, firewall, TLS certificates, sockets, and WireGuard tunnels with structured helper evidence.".to_string(),
        triggers: vec![
            "wireguard".into(),
            "wg0".into(),
            "dns".into(),
            "network".into(),
            "сеть".into(),
            "интернет".into(),
            "порт".into(),
            "firewall".into(),
            "nftables".into(),
            "iptables".into(),
            "vpn".into(),
            "socket".into(),
        ],
        capabilities: SkillCapabilities {
            net: true,
            fs_scope: "system".into(),
            requires_bins: vec!["ss".into()],
            py_packages: vec![],
        },
        instructions: r#"# @net-debug - Network Diagnostics

## Available Helpers (`vexo_skill.*`)
- `network_snapshot()` - interfaces, routes, and DNS resolver state.
- `audit_listening_ports()` - listening sockets with `exposed_public` highlight (0.0.0.0 / [::]).
- `dns_probe(host)` - resolves host via `getent ahosts`.
- `http_probe(url, timeout=6)` - HTTP/HTTPS status headers check.
- `tls_cert_info(host, port=443)` - OpenSSL TLS handshake/certificate brief.
- `firewall_snapshot()` - `nft list ruleset` with `iptables -S` fallback.
- `wireguard_audit()` - `wg show all` tunnel handshake and peer state.

## Workflow
1. Gather evidence cleanly with `network_snapshot()`, `audit_listening_ports()`, `dns_probe()`, and `http_probe()` / `tls_cert_info()` / `wireguard_audit()` / `firewall_snapshot()` as relevant.
2. Isolate the exact layer failing (link, route, DNS, firewall, cert, or peer endpoint).
3. Apply minimal reversible fixes and re-test the failing probe to prove resolution."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn data_skill() -> SkillPack {
    SkillPack {
        name: "data".to_string(),
        title: "Tabular Data & SQLite Analysis".to_string(),
        description: "Profiles, aggregates, and audits CSV/JSON/SQLite datasets accurately with stdlib analysis, anomaly detection, and chart export.".to_string(),
        triggers: vec![
            ".csv".into(),
            ".tsv".into(),
            ".sqlite".into(),
            ".db".into(),
            "csv".into(),
            "таблиц".into(),
            "статистик".into(),
            "sqlite".into(),
            "json report".into(),
        ],
        capabilities: SkillCapabilities {
            net: false,
            fs_scope: "workspace".into(),
            requires_bins: vec!["python3".into()],
            py_packages: vec![],
        },
        instructions: r#"# @data - Data & SQLite Analysis

## Available Helpers (`vexo_skill.*`)
- `profile_csv(path)` - auto-detects delimiter (`;`, `,`, tab, `|`), row/col counts, ragged rows, per-column nulls, numeric min/max/mean/median, and top categorical values.
- `aggregate_csv(path, group_by, sum_col)` - exact grouped totals, counts, means, and min/max ranked descending.
- `detect_anomalies_csv(path, numeric_col, z_threshold=2.0)` - z-score outlier report with original rows.
- `profile_sqlite(path)` - read-only schema + table row counts.
- `query_sqlite(path, sql, limit=100)` - safe read-only `SELECT`/`WITH`/`PRAGMA` query.
- `render_bar_chart_png(labels, values, out_path, title="")` - crisp PNG bar chart.

## Workflow
1. Profile structure first (`profile_csv` or `profile_sqlite`), noting ragged rows and empty cells.
2. Run exact aggregations / anomaly checks; generate a chart PNG when presenting results visually.
3. Report verified metrics, anomalies, and generated artifact paths with concrete numbers."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn linux_rescue_skill() -> SkillPack {
    SkillPack {
        name: "linux-rescue".to_string(),
        title: "Linux Desktop & Boot Rescue".to_string(),
        description: "Diagnoses PipeWire audio, Wayland sessions, SELinux denials, storage/fstab health, boot errors, and package updates.".to_string(),
        triggers: vec![
            "selinux".into(),
            "pipewire".into(),
            "pulseaudio".into(),
            "wayland".into(),
            "btrfs".into(),
            "ext4".into(),
            "fstab".into(),
            "boot".into(),
            "загруз".into(),
            "звук не".into(),
            "grub".into(),
        ],
        capabilities: SkillCapabilities {
            net: false,
            fs_scope: "system".into(),
            requires_bins: vec![],
            py_packages: vec![],
        },
        instructions: r#"# @linux-rescue - Linux Desktop & Boot Rescue

## Available Helpers (`vexo_skill.*`)
- `rescue_triage()` - kernel, failed systemd units, recent boot error logs, `df`, and memory.
- `audio_diag()` - `wpctl status`, `pactl info`, `aplay -l`.
- `storage_health()` - `df -hT`, `lsblk -f`, `btrfs filesystem df`.
- `selinux_recent()` - `getenforce`, recent AVC denials, kernel journal.
- `wayland_session_diag()` - session environment variables.
- `recent_package_changes(hours=72)` - recent package history.

## Workflow
1. Run `rescue_triage()` (or target `audio_diag()` / `storage_health()` / `selinux_recent()`) first to establish evidence.
2. Backup or patch configs via `config_set` / `edit_file` so every change is reversible with `vexo undo`.
3. Re-verify the failing service/command and log delta after the fix."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn sec_audit_skill() -> SkillPack {
    SkillPack {
        name: "sec-audit".to_string(),
        title: "Security & Hardening Audit".to_string(),
        description: "Audits listening ports, SSH configuration, sysctl flags, SUID binaries, file permissions, firewall rules, and systemd sandboxing.".to_string(),
        triggers: vec![
            "hardening".into(),
            "security audit".into(),
            "аудит безопас".into(),
            "ssh".into(),
            "sshd".into(),
            "vulnerab".into(),
            "suid".into(),
            "firewall".into(),
        ],
        capabilities: SkillCapabilities {
            net: false,
            fs_scope: "system".into(),
            requires_bins: vec![],
            py_packages: vec![],
        },
        instructions: r#"# @sec-audit - Security & Hardening Audit

## Available Helpers (`vexo_skill.*`)
- `full_security_report()` - consolidated ports, sshd, sysctl, SUID in `/usr`, and firewall.
- `audit_listening_ports()` - listening sockets + `exposed_public`.
- `audit_sshd()` - checks `PermitRootLogin`, `PasswordAuthentication`, `PubkeyAuthentication`, `X11Forwarding`.
- `audit_sysctl(keys=None)` - inspects key kernel and IPv4 hardening sysctls.
- `audit_suid(search_root="/usr")` - finds SUID binaries bounded to root path.
- `audit_permissions(paths)` - octal mode and uid/gid for sensitive files.
- `check_systemd_unit(path)` - offline `systemd-analyze security` exposure score.

## Workflow
1. Inspect read-only baselines first (`full_security_report()` or targeted helpers).
2. Rank concrete findings by actual risk (do not invent false positives).
3. Apply targeted reversible hardening (`config_set` / `edit_file`), and verify syntax (`sshd -t`, `check_systemd_unit`) before reporting."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}
