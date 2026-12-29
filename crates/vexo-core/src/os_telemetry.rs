use std::cmp::Reverse;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime};

use walkdir::WalkDir;

const MAX_OUTPUT_CHARS: usize = 3800;
const MAX_CONFIG_FILES: usize = 12;

pub fn normalize_since(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return "-15m".to_string();
    }
    match trimmed.as_str() {
        "boot" | "current_boot" | "this_boot" => "boot".to_string(),
        "last_boot" | "prev_boot" | "previous_boot" | "last-boot" | "prev-boot" => {
            "last_boot".to_string()
        }
        "today" | "yesterday" => trimmed,
        s if s.starts_with('-') => s.to_string(),
        s if is_compact_duration(s) => format!("-{s}"),
        s if s.contains(' ') => {
            if let Some(ts) = parse_iso_date_prefix(s) {
                ts
            } else {
                format!("-{trimmed}")
            }
        }
        _ => format!("-{trimmed}"),
    }
}

pub fn parse_window_secs(raw: &str) -> u64 {
    let norm = normalize_since(raw);
    if norm == "boot" || norm == "last_boot" {
        return 7200;
    }
    if norm == "today" || norm == "yesterday" {
        return 86_400;
    }
    let trimmed = norm.trim_start_matches('-');
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    let Ok(num) = digits.parse::<u64>() else {
        return 900;
    };
    let unit = trimmed[digits.len()..].to_ascii_lowercase();
    match unit.as_str() {
        "s" | "sec" | "secs" | "second" | "seconds" => num.max(1),
        "m" | "min" | "mins" | "minute" | "minutes" => num.saturating_mul(60).max(60),
        "h" | "hr" | "hrs" | "hour" | "hours" => num.saturating_mul(3600).max(3600),
        "d" | "day" | "days" => num.saturating_mul(86_400).max(86_400),
        "w" | "week" | "weeks" => num.saturating_mul(604_800).max(604_800),
        _ => 900,
    }
}

fn is_compact_duration(s: &str) -> bool {
    if s.len() < 2 {
        return false;
    }
    let digits = &s[..s.len() - 1];
    let unit = &s[s.len() - 1..];
    !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
        && matches!(unit, "s" | "m" | "h" | "d" | "w")
}

fn parse_iso_date_prefix(s: &str) -> Option<String> {
    let first = s.split_whitespace().next()?;
    if first.len() >= 8 && first.chars().take(4).all(|c| c.is_ascii_digit()) && first.contains('-')
    {
        return Some(s.to_string());
    }
    None
}

pub fn parse_query_since_focus(query: &str, focus: Option<&str>) -> (String, Option<String>) {
    if let Some(f) = focus.map(str::trim).filter(|s| !s.is_empty()) {
        return (normalize_since(query), Some(f.to_ascii_lowercase()));
    }
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return ("-15m".to_string(), None);
    }
    let mut parts = trimmed.split_whitespace();
    let first = parts.next().unwrap_or("");
    let first_low = first.to_ascii_lowercase();
    let first_is_window = matches!(
        first_low.as_str(),
        "boot"
            | "current_boot"
            | "this_boot"
            | "last_boot"
            | "prev_boot"
            | "previous_boot"
            | "today"
            | "yesterday"
    ) || is_compact_duration(&first_low)
        || (first_low.starts_with('-') && first_low.len() > 1)
        || (first_low.len() >= 8
            && first_low.chars().take(4).all(|c| c.is_ascii_digit())
            && first_low.contains('-'));

    if first_is_window {
        let since = normalize_since(&first_low);
        let rest: Vec<&str> = parts.collect();
        let focus_val = if rest.is_empty() {
            None
        } else {
            Some(rest.join(" ").to_ascii_lowercase())
        };
        return (since, focus_val);
    }

    // Pure topic query, e.g. "audio" or "pipewire crash".
    ("-15m".to_string(), Some(trimmed.to_ascii_lowercase()))
}

pub fn inspect_os_delta(since_or_query: &str, focus: Option<&str>) -> String {
    let (since_norm, focus_low) = parse_query_since_focus(since_or_query, focus);
    let window_secs = parse_window_secs(&since_norm);
    let mut sections = Vec::new();

    // 1. Failed systemd units (system + user).
    let mut failed_lines = Vec::new();
    if let Some(out) = run_cmd("systemctl", &["--failed", "--no-pager", "--no-legend"]) {
        for line in out.lines().filter(|l| !l.trim().is_empty()).take(12) {
            failed_lines.push(format!("sys: {}", clip(line.trim(), 140)));
        }
    }
    if let Some(out) = run_cmd(
        "systemctl",
        &["--user", "--failed", "--no-pager", "--no-legend"],
    ) {
        for line in out.lines().filter(|l| !l.trim().is_empty()).take(10) {
            failed_lines.push(format!("user: {}", clip(line.trim(), 140)));
        }
    }
    if !failed_lines.is_empty() {
        sections.push(format!(
            "Failed systemd units:\n{}",
            failed_lines.join("\n")
        ));
    }

    // 2. Journal errors within window.
    let mut j_args = vec![
        "-p",
        "err..emerg",
        "-n",
        "20",
        "--no-pager",
        "--output=short-iso",
    ];
    if since_norm == "boot" {
        j_args.extend(["-b", "--no-pager"]);
        // deduplicate --no-pager safely
        j_args.clear();
        j_args.extend([
            "-p",
            "err..emerg",
            "-n",
            "20",
            "-b",
            "--no-pager",
            "--output=short-iso",
        ]);
    } else if since_norm == "last_boot" {
        j_args.clear();
        j_args.extend([
            "-p",
            "err..emerg",
            "-n",
            "20",
            "-b",
            "-1",
            "--no-pager",
            "--output=short-iso",
        ]);
    } else {
        j_args = vec![
            "-p",
            "err..emerg",
            "-n",
            "20",
            "--since",
            since_norm.as_str(),
            "--no-pager",
            "--output=short-iso",
        ];
    }
    if let Some(out) = run_cmd("journalctl", &j_args)
        && let Some(lines) = non_noise_lines(&out, 14)
    {
        sections.push(format!(
            "Journal errors ({since_norm}):\n{}",
            lines.join("\n")
        ));
    }

    // 3. Recent coredumps (skipped for non-standard boot tokens if coredumpctl fails).
    if !matches!(since_norm.as_str(), "boot" | "last_boot")
        && let Some(out) = run_cmd(
            "coredumpctl",
            &[
                "list",
                "--since",
                since_norm.as_str(),
                "--no-pager",
                "--no-legend",
            ],
        )
        && let Some(lines) = non_noise_lines(&out, 8)
    {
        sections.push(format!("Recent coredumps:\n{}", lines.join("\n")));
    }

    // 4. Disk + inode pressure.
    let mut storage_lines = Vec::new();
    if let Some(out) = run_cmd("df", &["-hP"])
        && let Some(lines) = filter_df_pressure(&out, false)
    {
        storage_lines.extend(lines);
    }
    if let Some(out) = run_cmd("df", &["-iP"])
        && let Some(lines) = filter_df_pressure(&out, true)
    {
        storage_lines.extend(lines);
    }
    if !storage_lines.is_empty() {
        sections.push(format!(
            "Disk/inode pressure:\n{}",
            storage_lines.join("\n")
        ));
    }

    // 5. Listening sockets (ss -tulpn).
    if let Some(out) = run_cmd("ss", &["-tulpn"]) {
        let header = out.lines().next();
        let matched: Vec<String> = out
            .lines()
            .skip(1)
            .filter(|l| {
                focus_low
                    .as_deref()
                    .is_none_or(|f| l.to_ascii_lowercase().contains(f))
            })
            .take(15)
            .map(|l| clip(l.trim(), 140))
            .collect();
        if !matched.is_empty() {
            let mut block = Vec::new();
            if let Some(h) = header {
                block.push(clip(h.trim(), 120));
            }
            block.extend(matched);
            sections.push(format!("Listening sockets:\n{}", block.join("\n")));
        }
    }

    // 6. Recently modified configs under ~/.config.
    let recent_cfg = find_recent_configs(window_secs, MAX_CONFIG_FILES);
    if !recent_cfg.is_empty() {
        sections.push(format!(
            "Recent ~/.config edits (within {window_secs}s):\n{}",
            recent_cfg.join("\n")
        ));
    }

    // 7. Focus-specific probes.
    if let Some(ref f) = focus_low {
        if f.contains("audio")
            || f.contains("sound")
            || f.contains("mic")
            || f.contains("pipewire")
            || f.contains("speaker")
        {
            if let Some(out) = run_cmd("wpctl", &["status"]) {
                let lines: Vec<String> = out
                    .lines()
                    .take(30)
                    .map(|l| clip(l.trim_end(), 130))
                    .collect();
                sections.push(format!("Audio / PipeWire (wpctl):\n{}", lines.join("\n")));
            } else if let Some(out) = run_cmd("pactl", &["info"])
                && let Some(lines) = non_noise_lines(&out, 12)
            {
                sections.push(format!("Audio (pactl):\n{}", lines.join("\n")));
            }
        }
        if f.contains("selinux") || f.contains("avc") || f.contains("denied") || f.contains("audit")
        {
            if let Some(out) = run_cmd("ausearch", &["-m", "avc", "-ts", "recent"])
                && let Some(lines) = non_noise_lines(&out, 12)
            {
                sections.push(format!("SELinux AVC denials:\n{}", lines.join("\n")));
            } else if let Ok(raw) = fs::read_to_string("/var/log/audit/audit.log") {
                let hits: Vec<String> = raw
                    .lines()
                    .rev()
                    .filter(|l| l.contains("avc:") && l.contains("denied"))
                    .take(8)
                    .map(|l| clip(l, 150))
                    .collect();
                if !hits.is_empty() {
                    sections.push(format!("SELinux AVC denials (tail):\n{}", hits.join("\n")));
                }
            }
        }
    }

    if sections.is_empty() {
        format!(
            "OS delta ({since_norm}): no failed units, critical journal errors, or disk pressure detected"
        )
    } else {
        let joined = format!("OS delta (since={since_norm}):\n{}", sections.join("\n\n"));
        clip(&joined, MAX_OUTPUT_CHARS)
    }
}

fn run_cmd(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stdout.trim().is_empty() && stderr.trim().is_empty() {
        return None;
    }
    Some(stdout.into_owned())
}

fn non_noise_lines(out: &str, limit: usize) -> Option<Vec<String>> {
    let lines: Vec<String> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter(|l| !l.starts_with("-- No entries --"))
        .filter(|l| !l.starts_with("-- Logs begin at"))
        .take(limit)
        .map(|l| format!("  {}", clip(l, 150)))
        .collect();
    if lines.is_empty() { None } else { Some(lines) }
}

fn filter_df_pressure(out: &str, inodes: bool) -> Option<Vec<String>> {
    let label = if inodes { "inode" } else { "disk" };
    let mut rows = Vec::new();
    for (idx, line) in out.lines().enumerate() {
        let trimmed = line.trim();
        if idx == 0 || trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        let mount = cols[cols.len() - 1];
        if mount.starts_with("/run/") && mount != "/run/media" {
            continue;
        }
        let pct = cols
            .iter()
            .rev()
            .nth(1)
            .and_then(|s| s.trim_end_matches('%').parse::<u32>().ok())
            .unwrap_or(0);
        if pct >= 80 {
            let warn = if pct >= 90 { "CRITICAL" } else { "HIGH" };
            rows.push(format!("  [{warn} {label} {pct}%] {}", clip(trimmed, 130)));
        }
    }
    if rows.is_empty() {
        // Surface top mounts summary only once (actual usage snapshot).
        let top: Vec<String> = out
            .lines()
            .skip(1)
            .filter(|l| {
                let t = l.trim();
                !t.is_empty() && !t.ends_with(" /run") && !t.ends_with(" /dev")
            })
            .take(4)
            .map(|l| format!("  {}", clip(l.trim(), 130)))
            .collect();
        if top.is_empty() { None } else { Some(top) }
    } else {
        rows.truncate(8);
        Some(rows)
    }
}

fn find_recent_configs(window_secs: u64, limit: usize) -> Vec<String> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let cfg_root: PathBuf = home.join(".config");
    if !cfg_root.exists() {
        return Vec::new();
    }
    let now = SystemTime::now();
    let cutoff = Duration::from_secs(window_secs);
    let mut hits: Vec<(SystemTime, String)> = Vec::new();

    for entry in WalkDir::new(&cfg_root)
        .max_depth(3)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(mtime) = meta.modified() else {
            continue;
        };
        if let Ok(age) = now.duration_since(mtime)
            && age <= cutoff
        {
            let rel = entry
                .path()
                .strip_prefix(&cfg_root)
                .map(|p| format!("~/.config/{}", p.display()))
                .unwrap_or_else(|_| entry.path().display().to_string());
            hits.push((mtime, rel));
        }
    }
    hits.sort_by_key(|a| Reverse(a.0));
    hits.truncate(limit);
    hits.into_iter()
        .map(|(mtime, rel)| {
            let age_s = now.duration_since(mtime).map(|d| d.as_secs()).unwrap_or(0);
            if age_s < 120 {
                format!("  {rel} ({age_s}s ago)")
            } else if age_s < 7200 {
                format!("  {rel} ({}m ago)", age_s / 60)
            } else {
                format!("  {rel} ({}h ago)", age_s / 3600)
            }
        })
        .collect()
}

fn clip(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_flexible_time_windows() {
        assert_eq!(normalize_since(""), "-15m");
        assert_eq!(normalize_since("15m"), "-15m");
        assert_eq!(normalize_since("2h"), "-2h");
        assert_eq!(normalize_since("boot"), "boot");
        assert_eq!(normalize_since("last_boot"), "last_boot");
        assert_eq!(normalize_since("today"), "today");
        assert_eq!(normalize_since("-45m"), "-45m");
        assert_eq!(parse_window_secs("15m"), 900);
        assert_eq!(parse_window_secs("1h"), 3600);
        assert_eq!(parse_window_secs("boot"), 7200);
    }

    #[test]
    fn parses_combined_window_and_focus_query() {
        let (since, focus) = parse_query_since_focus("1h audio", None);
        assert_eq!(since, "-1h");
        assert_eq!(focus.as_deref(), Some("audio"));

        let (since2, focus2) = parse_query_since_focus("pipewire", None);
        assert_eq!(since2, "-15m");
        assert_eq!(focus2.as_deref(), Some("pipewire"));

        let (since3, focus3) = parse_query_since_focus("boot", Some("SELinux"));
        assert_eq!(since3, "boot");
        assert_eq!(focus3.as_deref(), Some("selinux"));
    }

    #[test]
    fn inspect_os_delta_runs_cleanly_on_host() {
        let out = inspect_os_delta("15m", None);
        assert!(!out.trim().is_empty());
        assert!(out.contains("OS delta"));
    }
}
