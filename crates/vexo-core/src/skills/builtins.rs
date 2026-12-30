use super::{SkillCapabilities, SkillPack, SkillSource};

pub const OPS_HELPERS_PY: &str = include_str!("scripts/ops_helpers.py");

pub fn builtin_skills() -> Vec<SkillPack> {
    vec![
        systemd_ops_skill(),
        net_debug_skill(),
        linux_rescue_skill(),
        sec_audit_skill(),
        data_skill(),
        media_skill(),
    ]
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
- `check_systemd_unit(path)` - runs `systemd-analyze verify` and offline `systemd-analyze security --offline=true --no-pager <path>` directly on the unit file (never copy units into `/etc/systemd/system` just to audit). Returns `{ok, verify_ok, output, security_ok, exposure, failed_checks, security_output}`.
- `check_calendar(expr, iterations=6)` - validates `OnCalendar=` triggers. Returns `{ok, expr, next_runs, raw}`.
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
