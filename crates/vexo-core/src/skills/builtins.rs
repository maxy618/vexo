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
        description: "Builds crisp 16:9 OOXML presentations from a semantic JSON spec and verifies geometry, overlaps, margins, and rendered pixels deterministically without requiring Vision.".to_string(),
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
        instructions: r#"# @pptx - Document Studio Slides

Use `vexo_skill.build_deck(spec, out_path)` and `vexo_skill.verify_deck(out_path, render_dir)`.
Do NOT hand-write raw PresentationML XML or guess font sizes.

## Workflow
1. Design a clean structure: title slide, optional section slides, 1 idea per body slide, 4-5 bullets max, tables/metrics/code via dedicated layouts.
2. Pick a cohesive theme: `midnight`, `executive`, `clean`, or `slate`.
3. Build with `vexo_skill.build_deck(spec, out_pptx)`.
4. Verify with `vexo_skill.verify_deck(out_pptx, render_dir=...)`:
   - Deterministic checks validate bounds, overlap, placeholders, blank slides, and pixel density.
   - If `contact_sheet` is returned and Vision is active, inspect it with `vexo.inspect_image(sheet)`. Without Vision, rely on JSON `errors`/`warnings` and `preflight_warnings`.
5. Fix all `errors` and rebuild until `verify_deck` returns `ok: true`.

## Spec Schema
```json
{
  "title": "Deck Title",
  "theme": "midnight",
  "slides": [
    {"layout": "title", "title": "...", "subtitle": "...", "section_label": "TAG"},
    {"layout": "bullets", "title": "...", "bullets": ["..."]},
    {"layout": "two_col", "title": "...", "columns": [{"heading": "A", "bullets": ["..."]}, {"heading": "B", "bullets": ["..."]}]},
    {"layout": "stats", "title": "...", "metrics": [{"value": "42%", "label": "..."}], "takeaway": "..."},
    {"layout": "table", "title": "...", "headers": ["Col1", "Col2"], "rows": [["a", "b"]]},
    {"layout": "code", "title": "...", "code": "echo ok"},
    {"layout": "section", "title": "...", "subtitle": "..."}
  ]
}
```"#.to_string(),
        helper_py: Some(PPTX_HELPER_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn docx_skill() -> SkillPack {
    SkillPack {
        name: "docx".to_string(),
        title: "Document Studio: Word (.docx)".to_string(),
        description: "Builds clean OOXML Word documents with exact millimeter margins (including GOST 30/15/20/20mm), keepNext headings, cantSplit tables, and LibreOffice PDF layout checks.".to_string(),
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
Never emit raw Markdown inside a Word document.

## Workflow
1. Choose `preset: "gost"` (A4, 30/15/20/20mm, 14pt serif, 1.5 spacing, 12.5mm indent) or `"modern"` (11pt sans).
2. Compose semantic `blocks`: `heading`, `paragraph`, `bullets`, `table`, `code`, `callout`, `page_break`.
3. Build with `vexo_skill.build_docx(spec, out_docx)`.
4. Verify with `vexo_skill.verify_docx(out_docx, expected_margins_mm=..., render_dir=...)` to confirm margins, no raw markdown leaks, page count, and non-blank LibreOffice render.
5. Fix any reported errors and re-verify until `ok: true`.

## Spec Schema
```json
{
  "preset": "gost",
  "title": "Document Title",
  "subtitle": "Subtitle",
  "margins_mm": {"left": 30, "right": 15, "top": 20, "bottom": 20},
  "blocks": [
    {"type": "heading", "level": 1, "text": "1. Introduction"},
    {"type": "paragraph", "text": "..."},
    {"type": "bullets", "items": ["..."]},
    {"type": "table", "headers": ["A", "B"], "rows": [["1", "2"]]},
    {"type": "callout", "title": "Note", "text": "..."},
    {"type": "code", "text": "..."},
    {"type": "page_break"}
  ]
}
```"#.to_string(),
        helper_py: Some(DOCX_HELPER_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn pdf_skill() -> SkillPack {
    SkillPack {
        name: "pdf".to_string(),
        title: "Document Studio: PDF".to_string(),
        description: "Builds clean A4 PDF documents via HTML/LibreOffice/WeasyPrint and verifies page count, required text, and rendered pixels.".to_string(),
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
Supports presets `modern`, `report`, `gost` and custom `margins_mm`.

## Workflow
1. Compose `title`, optional `subtitle`, `blocks` (same block schema as `@docx`).
2. Call `vexo_skill.build_pdf(spec, out_pdf)`.
3. Call `vexo_skill.verify_pdf(out_pdf, required_text=[...], render_dir=...)` to check `%PDF-` header, page bounds, text presence, and non-blank renders.
4. Fix errors until `ok: true`."#.to_string(),
        helper_py: Some(PDF_HELPER_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn media_skill() -> SkillPack {
    SkillPack {
        name: "media".to_string(),
        title: "Media & Audio Processing".to_string(),
        description: "Probes, trims, transcodes, and extracts frames/audio with ffmpeg/ffprobe without losing streams.".to_string(),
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

1. Probe input first with `vexo_skill.probe_media(path)` or `ffprobe`.
2. Prefer explicit stream mapping (`-map 0:v:0 -map 0:a:0?`) and `-c:v libx264 -crf 20 -preset medium` or `-c copy` when remuxing.
3. Verify the output exists, has non-zero duration, and probe it again after transcode."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn systemd_ops_skill() -> SkillPack {
    SkillPack {
        name: "systemd-ops".to_string(),
        title: "Systemd Units & Services".to_string(),
        description: "Creates, hardens, and debugs system and user systemd units using verify + journalctl checks.".to_string(),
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

1. Inspect existing unit state (`systemctl status`, `journalctl -u <unit> -n 40`).
2. Patch unit configs with `config_set` (`Key=Value`, no spaces) or write minimal `[Unit]/[Service]/[Install]`.
3. Validate local unit files directly with `systemd-analyze verify <path>` and `systemd-analyze security --offline=true --no-pager <path>` (or `vexo_skill.check_systemd_unit(path)` in `execute`) - never copy sandbox units into /etc/systemd/system or ~/.config/systemd/user just to audit exposure.
4. For user services use `systemctl --user daemon-reload`; only use `sudo` when system scope is required.
5. Verify active state (`systemctl is-active`) and recent logs after restart."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn net_debug_skill() -> SkillPack {
    SkillPack {
        name: "net-debug".to_string(),
        title: "Network & WireGuard Diagnostics".to_string(),
        description: "Diagnoses DNS, routing, firewall, and WireGuard tunnels with structured evidence.".to_string(),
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

1. Gather evidence: `ss -tulpn`, `ip -br addr`, `ip route`, `resolvectl status` (or `/etc/resolv.conf`), `wg show` if WireGuard is present.
2. Check listening sockets with `vexo_skill.audit_listening_ports()` and `inspect_os(since="1h", focus="network")`.
3. Test reachability with short timeouts (`curl -I --max-time 5`, `ping -c 2`).
4. If a firewall or DNS rule is changed, re-test immediately and verify with `ss` / `curl`."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn data_skill() -> SkillPack {
    SkillPack {
        name: "data".to_string(),
        title: "Tabular Data & SQLite Analysis".to_string(),
        description: "Profiles CSV/JSON/SQLite datasets accurately with stdlib tools.".to_string(),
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

1. Profile structure before computing aggregates: `vexo_skill.profile_csv(path)` or `sqlite3` schema (`SELECT sql FROM sqlite_master`).
2. Watch for ragged rows, missing headers, encoding glitches, and empty values.
3. Compute exact totals/means/medians in Python with stdlib (`csv`, `sqlite3`, `statistics`, `json`).
4. Print verified summary metrics and artifact paths."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn linux_rescue_skill() -> SkillPack {
    SkillPack {
        name: "linux-rescue".to_string(),
        title: "Linux Desktop & Boot Rescue".to_string(),
        description: "Diagnoses PipeWire audio, Wayland sessions, SELinux denials, storage/fstab, and package issues.".to_string(),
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

1. Run `inspect_os(since="1h", focus=...)` (or `"boot"` / `"last_boot"`) first to capture causal deltas before editing.
2. Backup or patch configs via `config_set` / `edit_file` so every change is reversible.
3. Check SELinux denials (`ausearch -m avc -ts recent`) and recent `~/.config` edits.
4. Re-verify with the failing command and `inspect_os` after the fix."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}

fn sec_audit_skill() -> SkillPack {
    SkillPack {
        name: "sec-audit".to_string(),
        title: "Security & Hardening Audit".to_string(),
        description: "Audits listening ports, SSH hardening, sysctl flags, SUID files, and systemd sandboxing.".to_string(),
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

1. Inspect read-only baselines first: `ss -tulpn` via `vexo_skill.audit_listening_ports()`, `/etc/ssh/sshd_config`, `/etc/sysctl.d/`, SUID binaries (`find / -perm -4000` scoped to `/usr`).
2. Check systemd unit sandboxing with `systemd-analyze security --offline=true --no-pager <unit>` directly on the unit file path.
3. Apply targeted reversible patches with `config_set` (preserving comments and existing settings).
4. Validate syntax (`sshd -t` if sshd available) before applying changes."#.to_string(),
        helper_py: Some(OPS_HELPERS_PY.to_string()),
        verify_py: None,
        source: SkillSource::BuiltIn,
    }
}
