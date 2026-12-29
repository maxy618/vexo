use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::Local;

const MAX_READ_BYTES: usize = 4 * 1024 * 1024;
const MAX_EDIT_BYTES: usize = 256 * 1024;

const FORBIDDEN_PREFIXES: &[&str] = &["/boot/", "/dev/", "/proc/", "/sys/"];
const FORBIDDEN_EXACT: &[&str] = &["/etc/shadow", "/etc/gshadow", "/etc/sudoers"];

#[derive(Debug, Clone)]
pub struct EditPlan {
    pub path: PathBuf,
    pub existed: bool,
    pub original: Option<String>,
    pub updated: String,
    pub diff_preview: String,
    pub changes_count: usize,
}

pub fn read_file_lines(
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<String> {
    let p = Path::new(path);
    if !p.exists() {
        anyhow::bail!("file not found: {path}");
    }
    if p.is_dir() {
        anyhow::bail!("{path} is a directory, not a file");
    }
    let meta = fs::metadata(p)?;
    if meta.len() > MAX_READ_BYTES as u64 {
        anyhow::bail!(
            "file {path} is too large ({} KB). Use search_system(mode=\"grep\") or run_shell with head/tail.",
            meta.len() / 1024
        );
    }
    let bytes = fs::read(p)?;
    if bytes.iter().take(4096).any(|&b| b == 0) {
        anyhow::bail!("{path} appears to be a binary file");
    }
    let raw = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = raw.lines().collect();
    let total = all.len();
    if total == 0 {
        return Ok(format!("(empty file, 0 lines): {path}"));
    }

    let s = start_line.unwrap_or(1).max(1);
    let explicit_range = start_line.is_some() || end_line.is_some();
    let e = if explicit_range {
        end_line
            .unwrap_or_else(|| s.saturating_add(1999))
            .min(total)
    } else {
        total
    };
    let s = s.min(total);
    let width = total.to_string().len().max(4);

    let mut out = format!("File {path} (showing lines {s}-{e} of {total}):\n");
    for (idx, line) in all[s - 1..e].iter().enumerate() {
        let ln = s + idx;
        out.push_str(&format!("{ln:>width$} | {line}\n"));
    }
    if e < total {
        out.push_str(&format!(
            "[{} more lines not shown. Request start_line={} end_line={} to inspect.]\n",
            total - e,
            e + 1,
            (e + 2000).min(total)
        ));
    }
    Ok(out)
}

pub fn plan_edit(
    path: &str,
    target: Option<&str>,
    replacement: &str,
    replace_all: bool,
    create: bool,
) -> Result<EditPlan> {
    let p = PathBuf::from(path);
    let canonical_guard = lexical_abs(&p);

    if is_forbidden_path(&canonical_guard) {
        anyhow::bail!("refusing to modify protected system path: {path}");
    }

    if p.exists() {
        if p.is_dir() {
            anyhow::bail!("{path} is a directory");
        }
        let meta = fs::metadata(&p)?;
        if meta.len() > MAX_EDIT_BYTES as u64 {
            anyhow::bail!("{path} is too large to edit safely");
        }
        let original =
            fs::read_to_string(&p).with_context(|| format!("cannot read text file {path}"))?;
        let target_str = target
            .filter(|t| !t.is_empty())
            .context("edit_file on an existing file requires a non-empty 'target' string")?;

        let matches: Vec<usize> = original
            .match_indices(target_str)
            .map(|(byte_idx, _)| original[..byte_idx].lines().count() + 1)
            .collect();

        if matches.is_empty() {
            let hint = closest_line_hint(&original, target_str);
            if hint.is_empty() {
                anyhow::bail!("target text not found in {path}");
            }
            anyhow::bail!("target text not found in {path}. Nearby lines:\n{hint}");
        }
        if matches.len() > 1 && !replace_all {
            anyhow::bail!(
                "target text matched {} times in {path} (lines {:?}). Add surrounding context to make it unique or set replace_all=true.",
                matches.len(),
                matches.iter().take(6).collect::<Vec<_>>()
            );
        }

        let updated = if replace_all {
            original.replace(target_str, replacement)
        } else {
            original.replacen(target_str, replacement, 1)
        };
        let changes_count = if replace_all { matches.len() } else { 1 };
        let diff_preview = build_diff_preview(&original, &updated, 10);
        Ok(EditPlan {
            path: p,
            existed: true,
            original: Some(original),
            updated,
            diff_preview,
            changes_count,
        })
    } else {
        let parent = p
            .parent()
            .context("target path has no parent directory")?
            .to_string_lossy()
            .to_string();
        if !create && !p.parent().map(Path::exists).unwrap_or(false) {
            anyhow::bail!(
                "parent directory does not exist: {parent}. Set create=true to create it."
            );
        }
        if target.filter(|t| !t.is_empty()).is_some() && !create {
            anyhow::bail!("file does not exist: {path}. Set create=true to create a new file.");
        }
        let updated = replacement.to_string();
        let preview_lines: Vec<String> =
            updated.lines().take(8).map(|l| format!("+ {l}")).collect();
        Ok(EditPlan {
            path: p,
            existed: false,
            original: None,
            updated,
            diff_preview: preview_lines.join("\n"),
            changes_count: 1,
        })
    }
}

pub fn apply_edit(plan: &EditPlan) -> Result<String> {
    let backup_note = if plan.existed {
        let backup = write_backup(&plan.path)?;
        format!("backup: {}", backup.display())
    } else {
        if let Some(parent) = plan.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        "created new file".to_string()
    };

    let parent = plan
        .path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let tmp_name = format!(
        ".vexo-edit-{}-{}",
        plan.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        std::process::id()
    );
    let tmp_path = parent.join(tmp_name);
    {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(plan.updated.as_bytes())?;
        f.sync_all()?;
    }
    if plan.existed {
        let mode = fs::metadata(&plan.path)?.permissions().mode() & 0o777;
        let mut perms = fs::metadata(&tmp_path)?.permissions();
        perms.set_mode(mode);
        fs::set_permissions(&tmp_path, perms)?;
    }
    fs::rename(&tmp_path, &plan.path)?;

    Ok(format!(
        "Edited {} ({} change(s), {backup_note})\n{}",
        plan.path.display(),
        plan.changes_count,
        plan.diff_preview
    ))
}

fn write_backup(path: &Path) -> Result<PathBuf> {
    let dir = dirs::data_local_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("vexo")
        .join("backups");
    fs::create_dir_all(&dir)?;
    let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let stamp = Local::now().format("%Y%m%d-%H%M%S");
    let dest = dir.join(format!("{stamp}-{}-{stem}", std::process::id()));
    fs::copy(path, &dest)?;
    Ok(dest)
}

fn lexical_abs(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn is_forbidden_path(abs: &Path) -> bool {
    let s = abs.to_string_lossy();
    if FORBIDDEN_EXACT.iter().any(|p| s == *p) {
        return true;
    }
    FORBIDDEN_PREFIXES.iter().any(|pref| s.starts_with(pref))
}

fn closest_line_hint(content: &str, target: &str) -> String {
    let needle = target
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .find(|w| w.len() >= 3)
        .unwrap_or("");
    if needle.is_empty() {
        return String::new();
    }
    content
        .lines()
        .enumerate()
        .filter(|(_, l)| l.contains(needle))
        .take(3)
        .map(|(i, l)| format!("  L{}: {}", i + 1, l))
        .collect::<Vec<_>>()
        .join("\n")
}

fn build_diff_preview(old: &str, new: &str, max_lines: usize) -> String {
    let mut out = Vec::new();
    for (i, (a, b)) in old.lines().zip(new.lines()).enumerate() {
        if a != b {
            out.push(format!("- L{}: {a}", i + 1));
            out.push(format!("+ L{}: {b}", i + 1));
            if out.len() >= max_lines {
                return out.join("\n");
            }
        }
    }
    let old_n = old.lines().count();
    let new_n = new.lines().count();
    match old_n.cmp(&new_n) {
        std::cmp::Ordering::Greater => {
            for (idx, l) in old.lines().skip(new_n).enumerate() {
                out.push(format!("- L{}: {l}", new_n + idx + 1));
            }
        }
        std::cmp::Ordering::Less => {
            for (idx, l) in new.lines().skip(old_n).enumerate() {
                out.push(format!("+ L{}: {l}", old_n + idx + 1));
            }
        }
        std::cmp::Ordering::Equal => {}
    }
    if out.is_empty() {
        return "no textual change".to_string();
    }
    if out.len() > max_lines {
        out.truncate(max_lines);
        out.push("...".to_string());
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_sensitive_system_paths() {
        assert!(plan_edit("/etc/shadow", Some("a"), "b", false, false).is_err());
        assert!(plan_edit("/proc/1/cmdline", Some("a"), "b", false, false).is_err());
        assert!(plan_edit("/boot/grub/grub.cfg", Some("a"), "b", false, false).is_err());
    }

    #[test]
    fn detects_ambiguous_and_missing_targets() {
        let dir = std::env::temp_dir().join(format!("vexo-files-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("sample.txt");
        fs::write(&p, "alpha\nbeta\nrepeat\nrepeat\n").unwrap();

        let err_ambig = plan_edit(p.to_str().unwrap(), Some("repeat"), "done", false, false)
            .unwrap_err()
            .to_string();
        assert!(err_ambig.contains("matched 2 times"));

        let err_missing = plan_edit(
            p.to_str().unwrap(),
            Some("missing_token_xyz"),
            "x",
            false,
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err_missing.contains("not found"));

        let plan = plan_edit(p.to_str().unwrap(), Some("beta"), "gamma", false, false).unwrap();
        assert!(plan.diff_preview.contains("- L2: beta"));
        assert!(plan.diff_preview.contains("+ L2: gamma"));
        apply_edit(&plan).unwrap();
        let updated = fs::read_to_string(&p).unwrap();
        assert!(updated.contains("gamma"));
        assert!(!updated.contains("beta"));

        let _ = fs::remove_dir_all(&dir);
    }
}
