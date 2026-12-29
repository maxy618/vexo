use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};
use regex::RegexBuilder;
use walkdir::{DirEntry, WalkDir};

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "__pycache__",
    ".venv",
    "venv",
];
const MAX_GREP_RESULTS: usize = 40;
const MAX_GREP_FILE_BYTES: u64 = 2 * 1024 * 1024;

pub fn search_system(
    mode: &str,
    query: &str,
    path: Option<&str>,
    max_results: usize,
) -> Result<String> {
    let limit = max_results.clamp(1, 80);
    match mode.trim().to_ascii_lowercase().as_str() {
        "files" => search_files(query, path, limit),
        "grep" => search_grep(query, path, limit),
        "system" => search_linux_system(query, limit),
        "os_delta" => Ok(crate::os_telemetry::inspect_os_delta(query, path)),
        "docs_local" => crate::local_docs::search_local_docs(query, limit),
        other => anyhow::bail!(
            "unknown search_system mode '{other}': use files, grep, system, os_delta, or docs_local"
        ),
    }
}

fn search_files(query: &str, path: Option<&str>, limit: usize) -> Result<String> {
    let root = path.unwrap_or(".");
    let q_lower = query.trim().to_ascii_lowercase();
    let glob_pat = glob_to_regex(&q_lower)?;
    let mut hits = Vec::new();

    for entry in WalkDir::new(root)
        .max_depth(8)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !is_skipped_dir(e))
        .flatten()
    {
        let name = entry.file_name().to_string_lossy();
        let name_lower = name.to_ascii_lowercase();
        let matches = if let Some(re) = &glob_pat {
            re.is_match(&name_lower)
        } else {
            name_lower.contains(&q_lower)
        };
        if matches {
            let kind = if entry.file_type().is_dir() {
                "dir"
            } else {
                "file"
            };
            hits.push(format!("[{kind}] {}", entry.path().display()));
            if hits.len() >= limit {
                break;
            }
        }
    }

    if hits.is_empty() {
        Ok(format!(
            "No files or directories matching '{query}' under {root}"
        ))
    } else {
        Ok(hits.join("\n"))
    }
}

fn search_grep(query: &str, path: Option<&str>, limit: usize) -> Result<String> {
    let root = path.unwrap_or(".");
    let trimmed = query.trim();
    if trimmed.is_empty() {
        anyhow::bail!("grep query cannot be empty");
    }
    let re = RegexBuilder::new(trimmed)
        .case_insensitive(true)
        .build()
        .ok();

    let mut hits = Vec::new();
    let max_hits = limit.min(MAX_GREP_RESULTS);

    for entry in WalkDir::new(root)
        .max_depth(8)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !is_skipped_dir(e))
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        if fs::metadata(entry.path()).map(|m| m.len()).unwrap_or(0) > MAX_GREP_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path()) else {
            continue;
        };
        if bytes.iter().take(1024).any(|&b| b == 0) {
            continue;
        }
        let content = String::from_utf8_lossy(&bytes);
        for (idx, line) in content.lines().enumerate() {
            let matched = match &re {
                Some(r) => r.is_match(line),
                None => line.to_lowercase().contains(&trimmed.to_lowercase()),
            };
            if matched {
                let clipped = clip_cols(line.trim(), 160);
                hits.push(format!("{}:{}: {clipped}", entry.path().display(), idx + 1));
                if hits.len() >= max_hits {
                    return Ok(hits.join("\n"));
                }
            }
        }
    }

    if hits.is_empty() {
        Ok(format!("No matches for '{trimmed}' under {root}"))
    } else {
        Ok(hits.join("\n"))
    }
}

fn search_linux_system(query: &str, limit: usize) -> Result<String> {
    let q = query.trim();
    if q.is_empty() {
        anyhow::bail!("system query cannot be empty");
    }
    let q_lower = q.to_ascii_lowercase();
    let per_cat = (limit / 4).max(3);
    let mut sections = Vec::new();

    // 1. PATH binaries
    let mut bins = Vec::new();
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.to_ascii_lowercase().contains(&q_lower) {
                    bins.push(entry.path().display().to_string());
                    if bins.len() >= per_cat {
                        break;
                    }
                }
            }
            if bins.len() >= per_cat {
                break;
            }
        }
    }
    if !bins.is_empty() {
        bins.sort();
        sections.push(format!("Binaries:\n{}", bins.join("\n")));
    }

    // 2. /etc configs
    let mut etc_hits = Vec::new();
    for entry in WalkDir::new("/etc")
        .max_depth(3)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.contains(&q_lower) {
            etc_hits.push(entry.path().display().to_string());
            if etc_hits.len() >= per_cat {
                break;
            }
        }
    }
    if !etc_hits.is_empty() {
        sections.push(format!("/etc configs:\n{}", etc_hits.join("\n")));
    }

    // 3. systemd units
    if let Some(out) = run_cmd(
        "systemctl",
        &["list-unit-files", "--no-pager", "--no-legend"],
    ) {
        let units: Vec<&str> = out
            .lines()
            .filter(|l| l.to_ascii_lowercase().contains(&q_lower))
            .take(per_cat)
            .collect();
        if !units.is_empty() {
            sections.push(format!("Systemd units:\n{}", units.join("\n")));
        }
    }

    // 4. Listening ports
    if let Some(out) = run_cmd("ss", &["-tuln"]) {
        let ports: Vec<&str> = out
            .lines()
            .filter(|l| l.to_ascii_lowercase().contains(&q_lower))
            .take(per_cat)
            .collect();
        if !ports.is_empty() {
            sections.push(format!("Listening sockets:\n{}", ports.join("\n")));
        }
    }

    // 5. Installed packages
    let pkg_cmd =
        if Path::new("/usr/bin/dpkg-query").exists() || Path::new("/bin/dpkg-query").exists() {
            Some(("dpkg-query", vec!["-W", "-f=${Package}\t${Version}\n"]))
        } else if Path::new("/usr/bin/rpm").exists() {
            Some(("rpm", vec!["-qa"]))
        } else if Path::new("/usr/bin/pacman").exists() {
            Some(("pacman", vec!["-Q"]))
        } else {
            None
        };
    if let Some((cmd, args)) = pkg_cmd
        && let Some(out) = run_cmd(cmd, &args)
    {
        let pkgs: Vec<&str> = out
            .lines()
            .filter(|l| l.to_ascii_lowercase().contains(&q_lower))
            .take(per_cat)
            .collect();
        if !pkgs.is_empty() {
            sections.push(format!("Packages:\n{}", pkgs.join("\n")));
        }
    }

    if sections.is_empty() {
        Ok(format!("No system entries matching '{q}'"))
    } else {
        Ok(sections.join("\n\n"))
    }
}

fn run_cmd(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn is_skipped_dir(entry: &DirEntry) -> bool {
    if entry.depth() == 0 {
        return false;
    }
    entry.file_type().is_dir()
        && SKIP_DIRS
            .iter()
            .any(|skip| entry.file_name().to_string_lossy() == *skip)
}

fn glob_to_regex(pat: &str) -> Result<Option<regex::Regex>> {
    if !pat.contains('*') && !pat.contains('?') {
        return Ok(None);
    }
    let escaped = regex::escape(pat).replace(r"\*", ".*").replace(r"\?", ".");
    let re = regex::RegexBuilder::new(&format!("^{escaped}$"))
        .case_insensitive(true)
        .build()
        .context("invalid glob pattern")?;
    Ok(Some(re))
}

fn clip_cols(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_files_and_grep_matches_in_temp_dir() {
        let dir = std::env::temp_dir().join(format!("vexo-syssearch-{}", std::process::id()));
        let sub = dir.join("nested");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("service.conf"), "port=8080\nmode=strict\n").unwrap();

        let files_out = search_system("files", "*.conf", Some(dir.to_str().unwrap()), 10).unwrap();
        assert!(files_out.contains("service.conf"));

        let grep_out =
            search_system("grep", "mode=strict", Some(dir.to_str().unwrap()), 10).unwrap();
        assert!(grep_out.contains("service.conf:2"));

        let _ = fs::remove_dir_all(&dir);
    }
}
