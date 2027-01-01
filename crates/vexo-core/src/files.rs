use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::Local;

const MAX_READ_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_EDIT_BYTES: usize = 256 * 1024;

const FORBIDDEN_PREFIXES: &[&str] = &["/boot/", "/dev/", "/proc/", "/sys/"];
const FORBIDDEN_EXACT: &[&str] = &["/etc/shadow", "/etc/gshadow", "/etc/sudoers"];

pub(crate) fn expand_user_path(path: &str) -> PathBuf {
    expand_user_path_with_home(path, dirs::home_dir().as_deref())
}

fn expand_user_path_with_home(path: &str, home: Option<&Path>) -> PathBuf {
    let raw = path.trim();
    if raw == "~" {
        return home
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("~"));
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = home
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn resolve_existing_target(p: &Path) -> PathBuf {
    let is_symlink = fs::symlink_metadata(p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if is_symlink {
        fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
    } else {
        p.to_path_buf()
    }
}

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
    read_file_impl(path, start_line, end_line, true)
}

pub fn read_file_raw(
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<String> {
    read_file_impl(path, start_line, end_line, false)
}

fn read_file_impl(
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
    numbered: bool,
) -> Result<String> {
    let expanded = expand_user_path(path);
    let p = expanded.as_path();
    if !p.exists() {
        anyhow::bail!("file not found: {path}");
    }
    if p.is_dir() {
        return Ok(list_directory_text(p));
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

    let s = start_line.unwrap_or(1);
    if s == 0 {
        anyhow::bail!("read_file error: start_line must be >= 1 (file has {total} lines)");
    }
    if s > total {
        anyhow::bail!(
            "read_file error: start_line {s} is beyond end of file (file has {total} lines)"
        );
    }
    if let Some(end) = end_line
        && end < s
    {
        anyhow::bail!(
            "read_file error: end_line {end} is before start_line {s} (file has {total} lines)"
        );
    }
    let explicit_range = start_line.is_some() || end_line.is_some();
    let e = if explicit_range {
        end_line
            .unwrap_or_else(|| s.saturating_add(1999))
            .max(s)
            .min(total)
    } else {
        total
    };
    if !numbered {
        let mut out = all[s - 1..e].join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        return Ok(out);
    }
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

fn list_directory_text(root: &Path) -> String {
    let mut entries: Vec<(usize, bool, String)> = Vec::new();
    collect_dir_entries(root, 0, 3, 80, &mut entries);
    let mut out = format!(
        "Directory {} ({} entries):\n",
        root.display(),
        entries.len()
    );
    for (depth, is_dir, name) in entries {
        let indent = "  ".repeat(depth);
        let kind = if is_dir { "[dir] " } else { "[file]" };
        out.push_str(&format!("{indent}{kind} {name}\n"));
    }
    out
}

fn collect_dir_entries(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_entries: usize,
    out: &mut Vec<(usize, bool, String)>,
) {
    if depth > max_depth || out.len() >= max_entries {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = rd.filter_map(Result::ok).collect();
    items.sort_by(|a, b| {
        let a_dir = a.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let b_dir = b.file_type().map(|t| t.is_dir()).unwrap_or(false);
        b_dir
            .cmp(&a_dir)
            .then_with(|| a.file_name().cmp(&b.file_name()))
    });
    for entry in items {
        if out.len() >= max_entries {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(
            name.as_str(),
            ".git" | "target" | "node_modules" | "__pycache__"
        ) {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        out.push((depth, is_dir, name.clone()));
        if is_dir {
            collect_dir_entries(&entry.path(), depth + 1, max_depth, max_entries, out);
        }
    }
}

pub struct EditRequest<'a> {
    pub path: &'a str,
    pub target: Option<&'a str>,
    pub replacement: &'a str,
    pub replace_all: bool,
    pub create: bool,
    pub symbol: Option<&'a str>,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
}

pub fn plan_edit(
    path: &str,
    target: Option<&str>,
    replacement: &str,
    replace_all: bool,
    create: bool,
) -> Result<EditPlan> {
    plan_edit_smart(&EditRequest {
        path,
        target,
        replacement,
        replace_all,
        create,
        symbol: None,
        start_line: None,
        end_line: None,
    })
}

pub fn plan_edit_smart(req: &EditRequest<'_>) -> Result<EditPlan> {
    let path = req.path;
    let replacement = req.replacement;
    let expanded = expand_user_path(path);
    let p = resolve_existing_target(&expanded);
    let canonical_guard = normalize_lexical(&lexical_abs(&p));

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
        let original_valid = validate_syntax(&p, &original).is_ok();

        // Explicit create/overwrite is a whole-file write and takes precedence
        // over any stale target/symbol/range fields left in the tool call.
        let (updated, changes_count, preview_limit) = if req.create {
            (replacement.to_string(), 1, 14)
        } else if let Some(sym) = req.symbol.map(str::trim).filter(|s| !s.is_empty()) {
            let (updated, changes) = replace_symbol_block(&p, &original, sym, replacement)?;
            (updated, changes, 12)
        } else if let Some(start) = req.start_line
            && req.target.filter(|t| !t.is_empty()).is_none()
        {
            let end = req.end_line.unwrap_or(start);
            let (updated, changes) = replace_line_range(&original, start, end, replacement)?;
            (updated, changes, 14)
        } else if let Some(target_str) = req.target.filter(|t| !t.is_empty()) {
            if let Some((updated, changes)) =
                try_exact_or_fuzzy_replace(&original, target_str, replacement, req.replace_all)?
            {
                (updated, changes, 10)
            } else {
                let hint = closest_line_hint(&original, target_str);
                if hint.is_empty() {
                    anyhow::bail!("target text not found in {path}");
                }
                anyhow::bail!("target text not found in {path}. Nearby lines:\n{hint}");
            }
        } else {
            anyhow::bail!(
                "edit_file on an existing file requires 'target', 'symbol', 'start_line', or create=true to overwrite"
            );
        };

        if original_valid {
            validate_syntax(&p, &updated)?;
        }
        let diff_preview = build_diff_preview(&original, &updated, preview_limit);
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
        if !req.create && !p.parent().map(Path::exists).unwrap_or(false) {
            anyhow::bail!(
                "parent directory does not exist: {parent}. Set create=true to create it."
            );
        }
        if req.target.filter(|t| !t.is_empty()).is_some() && !req.create {
            anyhow::bail!("file does not exist: {path}. Set create=true to create a new file.");
        }
        let updated = replacement.to_string();
        validate_syntax(&p, &updated)?;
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

fn try_exact_or_fuzzy_replace(
    original: &str,
    target: &str,
    replacement: &str,
    replace_all: bool,
) -> Result<Option<(String, usize)>> {
    let matches: Vec<usize> = original
        .match_indices(target)
        .map(|(byte_idx, _)| original[..byte_idx].lines().count() + 1)
        .collect();

    if !matches.is_empty() {
        if matches.len() > 1 && !replace_all {
            anyhow::bail!(
                "target text matched {} times (lines {:?}). Add surrounding context to make it unique or set replace_all=true.",
                matches.len(),
                matches.iter().take(6).collect::<Vec<_>>()
            );
        }
        let updated = if replace_all {
            original.replace(target, replacement)
        } else {
            original.replacen(target, replacement, 1)
        };
        let count = if replace_all { matches.len() } else { 1 };
        return Ok(Some((updated, count)));
    }

    let target_norm: Vec<&str> = target.lines().map(str::trim).collect();
    let target_lines: Vec<&str> = target.lines().collect();
    if target_norm.is_empty() {
        return Ok(None);
    }
    let file_lines: Vec<&str> = original.lines().collect();
    let file_norm: Vec<&str> = file_lines.iter().map(|l| l.trim()).collect();

    let mut found: Vec<usize> = Vec::new();
    if target_norm.len() <= file_norm.len() {
        for start in 0..=file_norm.len() - target_norm.len() {
            if file_norm[start..start + target_norm.len()] == target_norm[..] {
                found.push(start);
            }
        }
    }

    if found.is_empty() {
        let trimmed_indices: Vec<usize> = target_norm
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.is_empty())
            .map(|(i, _)| i)
            .collect();
        if !trimmed_indices.is_empty() {
            let core: Vec<&str> = trimmed_indices.iter().map(|&i| target_norm[i]).collect();
            if core.len() <= file_norm.len() {
                for start in 0..=file_norm.len() - core.len() {
                    if file_norm[start..start + core.len()] == core[..] {
                        found.push(start.saturating_sub(trimmed_indices[0]));
                    }
                }
            }
        }
    }

    if found.is_empty() {
        return Ok(None);
    }
    if found.len() > 1 && !replace_all {
        let lines: Vec<usize> = found.iter().map(|&i| i + 1).collect();
        anyhow::bail!(
            "target text matched {} times after indentation normalization (lines {:?}). Add surrounding context or set replace_all=true.",
            found.len(),
            lines.iter().take(6).collect::<Vec<_>>()
        );
    }

    let target_indent = target_lines
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| leading_ws_count(l))
        .unwrap_or(0);
    let span = target_lines.len();

    let mut out_lines: Vec<String> = file_lines.iter().map(|s| (*s).to_string()).collect();
    let mut replace_positions: Vec<usize> = found.to_vec();
    replace_positions.sort_unstable();
    replace_positions.dedup();
    for &start in replace_positions.iter().rev() {
        if start + span > out_lines.len() {
            continue;
        }
        let file_indent = leading_ws_count(&out_lines[start]);
        let adjusted = reindent_replacement(replacement, file_indent, target_indent);
        let rep_lines: Vec<String> = adjusted.lines().map(str::to_string).collect();
        out_lines.splice(start..start + span, rep_lines);
    }
    let mut updated = out_lines.join("\n");
    if original.ends_with('\n') {
        updated.push('\n');
    }
    let count = replace_positions.len();
    Ok(Some((updated, count.max(1))))
}

fn leading_ws_count(line: &str) -> usize {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

fn reindent_replacement(replacement: &str, file_indent: usize, target_indent: usize) -> String {
    if file_indent == target_indent {
        return replacement.to_string();
    }
    let mut out = Vec::new();
    for line in replacement.lines() {
        if line.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let cur = leading_ws_count(line);
        let stripped = line.trim_start_matches([' ', '\t']);
        let new_indent = if file_indent >= target_indent {
            let extra = file_indent.saturating_sub(target_indent);
            if cur > target_indent {
                cur + extra
            } else {
                file_indent
            }
        } else {
            cur.saturating_sub(target_indent.saturating_sub(file_indent))
        };
        out.push(format!("{}{}", " ".repeat(new_indent), stripped));
    }
    let mut s = out.join("\n");
    if replacement.ends_with('\n') {
        s.push('\n');
    }
    s
}

fn replace_line_range(
    original: &str,
    start: usize,
    end: usize,
    replacement: &str,
) -> Result<(String, usize)> {
    let lines: Vec<&str> = original.lines().collect();
    if start == 0 || start > lines.len() {
        anyhow::bail!(
            "start_line {start} out of bounds (file has {} lines)",
            lines.len()
        );
    }
    if end < start || end > lines.len() {
        anyhow::bail!(
            "end_line {end} out of bounds (start={start}, file has {} lines)",
            lines.len()
        );
    }
    let mut out = Vec::with_capacity(lines.len() + 8);
    out.extend_from_slice(&lines[..start - 1]);
    for l in replacement.lines() {
        out.push(l);
    }
    out.extend_from_slice(&lines[end..]);
    let mut updated = out.join("\n");
    if original.ends_with('\n') {
        updated.push('\n');
    }
    Ok((updated, end - start + 1))
}

fn replace_symbol_block(
    path: &Path,
    original: &str,
    symbol: &str,
    replacement: &str,
) -> Result<(String, usize)> {
    let lines: Vec<&str> = original.lines().collect();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let is_py = ext == "py";
    let is_sh = matches!(ext.as_str(), "sh" | "bash");

    let start_idx = if is_py {
        lines.iter().position(|l| {
            let t = l.trim_start();
            t.starts_with(&format!("def {symbol}("))
                || t.starts_with(&format!("def {symbol}:"))
                || t.starts_with(&format!("async def {symbol}("))
                || t.starts_with(&format!("async def {symbol}:"))
                || t.starts_with(&format!("class {symbol}("))
                || t.starts_with(&format!("class {symbol}:"))
                || t.starts_with(&format!("{symbol}:"))
                || t.starts_with(&format!("{symbol} ="))
        })
    } else if is_sh {
        lines.iter().position(|l| {
            let t = l.trim_start();
            t.starts_with(&format!("function {symbol}"))
                || t.starts_with(&format!("{symbol}()"))
                || t.starts_with(&format!("function {symbol}()"))
        })
    } else {
        lines.iter().position(|l| line_declares_symbol(l, symbol))
    };

    let Some(start) = start_idx else {
        anyhow::bail!("symbol '{symbol}' not found in {}", path.display());
    };

    let end_excl = if is_py {
        let base_indent = original_indent(lines[start]);
        let mut i = start + 1;
        while i < lines.len() {
            let t = lines[i].trim();
            if t.is_empty() {
                i += 1;
                continue;
            }
            let ind = original_indent(lines[i]);
            if ind <= base_indent && !t.starts_with('#') {
                break;
            }
            if ind <= base_indent && t.starts_with('#') && i + 1 < lines.len() {
                let next_nonempty = lines[i + 1..].iter().find(|l| !l.trim().is_empty());
                if next_nonempty.is_some_and(|nl| original_indent(nl) <= base_indent) {
                    break;
                }
            }
            i += 1;
        }
        i
    } else if is_sh {
        let mut depth = 0i32;
        let mut seen_open = false;
        let mut i = start;
        while i < lines.len() {
            for ch in lines[i].chars() {
                if ch == '{' {
                    depth += 1;
                    seen_open = true;
                } else if ch == '}' {
                    depth -= 1;
                }
            }
            i += 1;
            if seen_open && depth <= 0 {
                break;
            }
            if !seen_open && i < lines.len() && lines[i].starts_with('}') {
                i += 1;
                break;
            }
        }
        i
    } else {
        find_brace_block_end(&lines, start)
    };

    let mut out = Vec::with_capacity(lines.len() + 8);
    out.extend_from_slice(&lines[..start]);
    for l in replacement.lines() {
        out.push(l);
    }
    out.extend_from_slice(&lines[end_excl..]);
    let mut updated = out.join("\n");
    if original.ends_with('\n') {
        updated.push('\n');
    }
    Ok((updated, end_excl - start))
}

fn original_indent(line: &str) -> usize {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

fn line_declares_symbol(line: &str, symbol: &str) -> bool {
    let t = line.trim_start();
    for kw in [
        "pub fn ",
        "async fn ",
        "pub async fn ",
        "fn ",
        "def ",
        "function ",
        "func ",
        "class ",
        "struct ",
        "enum ",
        "trait ",
        "impl ",
        "const ",
        "type ",
        "interface ",
        "export function ",
        "export class ",
        "export const ",
    ] {
        if let Some(rest) = t.strip_prefix(kw) {
            let after = rest
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next()
                .unwrap_or("");
            if after == symbol {
                return true;
            }
        }
    }
    false
}

fn find_brace_block_end(lines: &[&str], start: usize) -> usize {
    let mut depth = 0i32;
    let mut seen_open = false;
    let mut i = start;
    while i < lines.len() {
        for ch in lines[i].chars() {
            if ch == '{' {
                depth += 1;
                seen_open = true;
            } else if ch == '}' {
                depth -= 1;
            }
        }
        i += 1;
        if seen_open && depth <= 0 {
            break;
        }
        if !seen_open && lines[i - 1].trim_end().ends_with(';') {
            break;
        }
    }
    i
}

pub fn validate_syntax(path: &Path, content: &str) -> Result<()> {
    if content.trim().is_empty() {
        return Ok(());
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "json" => {
            serde_json::from_str::<serde_json::Value>(content)
                .map_err(|e| anyhow::anyhow!("pre-write syntax check failed for .json: {e}"))?;
        }
        "toml" => {
            toml::from_str::<toml::Value>(content)
                .map_err(|e| anyhow::anyhow!("pre-write syntax check failed for .toml: {e}"))?;
        }
        "py" => {
            use std::io::Write;
            use std::process::{Command, Stdio};
            let mut child = match Command::new("python3")
                .args([
                    "-c",
                    "import ast, sys; ast.parse(sys.stdin.read(), filename=sys.argv[1])",
                ])
                .arg(path)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(c) => c,
                Err(_) => return Ok(()),
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(content.as_bytes());
            }
            let out = child.wait_with_output()?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                anyhow::bail!(
                    "pre-write Python syntax check failed (edit rejected before disk write): {}",
                    err.trim()
                );
            }
        }
        "sh" | "bash" => {
            use std::io::Write;
            use std::process::{Command, Stdio};
            let mut child = match Command::new("bash")
                .arg("-n")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(c) => c,
                Err(_) => return Ok(()),
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(content.as_bytes());
            }
            let out = child.wait_with_output()?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                anyhow::bail!(
                    "pre-write shell syntax check failed (edit rejected before disk write): {}",
                    err.trim()
                );
            }
        }
        "rs" => validate_delimiters(content, true)?,
        "js" | "ts" | "jsx" | "tsx" | "c" | "cpp" | "h" | "hpp" | "go" | "java" => {
            validate_delimiters(content, false)?;
        }
        _ => {}
    }
    Ok(())
}

fn validate_delimiters(content: &str, rust_mode: bool) -> Result<()> {
    let mut stack = Vec::new();
    let mut chars = content.chars().peekable();
    let mut in_line_comment = false;
    let mut block_comment_depth = 0usize;
    let mut in_dquote = false;
    let mut in_squote = false;
    let mut in_backtick = false;
    let mut escaped = false;

    while let Some(c) = chars.next() {
        if in_line_comment {
            if c == '\n' {
                in_line_comment = false;
            }
            continue;
        }
        if block_comment_depth > 0 {
            if c == '*' && chars.peek() == Some(&'/') {
                chars.next();
                block_comment_depth -= 1;
            } else if c == '/' && chars.peek() == Some(&'*') {
                chars.next();
                block_comment_depth += 1;
            }
            continue;
        }
        if in_dquote || in_squote || in_backtick {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if (in_dquote && c == '"')
                || (in_squote && c == '\'')
                || (in_backtick && c == '`')
            {
                in_dquote = false;
                in_squote = false;
                in_backtick = false;
            }
            continue;
        }
        if c == '/' && chars.peek() == Some(&'/') {
            chars.next();
            in_line_comment = true;
            continue;
        }
        if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            block_comment_depth = 1;
            continue;
        }
        if c == '"' {
            in_dquote = true;
            continue;
        }
        if c == '`' {
            in_backtick = true;
            continue;
        }
        if c == '\'' {
            if rust_mode {
                // Rust: only treat as a char literal when it closes after one
                // character or escape; otherwise it is a lifetime.
                let mut look = chars.clone();
                let next = look.next();
                let next2 = look.next();
                let char_literal = matches!((next, next2), (Some('\\'), _) | (Some(_), Some('\'')));
                if !char_literal {
                    continue;
                }
            }
            in_squote = true;
            continue;
        }
        match c {
            '(' | '[' | '{' => stack.push(c),
            ')' | ']' | '}' => {
                let expected = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if stack.pop() != Some(expected) {
                    anyhow::bail!("pre-write syntax check failed: unmatched '{c}'");
                }
            }
            _ => {}
        }
    }
    if in_dquote || in_squote || in_backtick {
        anyhow::bail!("pre-write syntax check failed: unclosed string literal");
    }
    if let Some(open) = stack.last() {
        anyhow::bail!("pre-write syntax check failed: unclosed '{open}'");
    }
    Ok(())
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

pub(crate) fn is_forbidden_path(abs: &Path) -> bool {
    let s = abs.to_string_lossy();
    if FORBIDDEN_EXACT.iter().any(|p| s == *p) {
        return true;
    }
    FORBIDDEN_PREFIXES.iter().any(|pref| s.starts_with(pref))
}

pub(crate) fn is_forbidden_abs(abs: &Path) -> bool {
    is_forbidden_path(abs)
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

pub(crate) fn build_diff_preview(old: &str, new: &str, max_lines: usize) -> String {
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

    #[test]
    fn reads_raw_file_without_line_numbers_and_slices() {
        let dir = std::env::temp_dir().join(format!("vexo-raw-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("sample.txt");
        fs::write(&p, "line1\nline2\nline3\n").unwrap();

        let full = read_file_raw(p.to_str().unwrap(), None, None).unwrap();
        assert_eq!(full, "line1\nline2\nline3\n");
        let sliced = read_file_raw(p.to_str().unwrap(), Some(2), Some(3)).unwrap();
        assert_eq!(sliced, "line2\nline3\n");
        assert!(read_file_raw("/nonexistent-vexo-file", None, None).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn smart_edit_handles_indent_normalization_symbol_and_line_range() {
        let dir = std::env::temp_dir().join(format!("vexo-smart-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();

        let py = dir.join("mod.py");
        fs::write(&py, "class A:\n    def calc(x):\n        return x + 1\n").unwrap();
        let plan = plan_edit_smart(&EditRequest {
            path: py.to_str().unwrap(),
            target: Some("def calc(x):\n    return x + 1"),
            replacement: "def calc(x):\n    return x + 2",
            replace_all: false,
            create: false,
            symbol: None,
            start_line: None,
            end_line: None,
        })
        .unwrap();
        assert!(plan.updated.contains("        return x + 2"));

        fs::write(
            &py,
            "def keep():\n    return 0\n\ndef target(a):\n    return a * 2\n\ndef tail():\n    return 9\n",
        )
        .unwrap();
        let plan_sym = plan_edit_smart(&EditRequest {
            path: py.to_str().unwrap(),
            target: None,
            replacement: "def target(a):\n    return a * 3\n",
            replace_all: false,
            create: false,
            symbol: Some("target"),
            start_line: None,
            end_line: None,
        })
        .unwrap();
        assert!(plan_sym.updated.contains("return a * 3"));
        assert!(plan_sym.updated.contains("def keep()"));
        assert!(plan_sym.updated.contains("def tail()"));

        let plan_range = plan_edit_smart(&EditRequest {
            path: py.to_str().unwrap(),
            target: None,
            replacement: "    return 42",
            replace_all: false,
            create: false,
            symbol: None,
            start_line: Some(2),
            end_line: Some(2),
        })
        .unwrap();
        assert!(plan_range.updated.contains("    return 42"));

        let rs = dir.join("lib.rs");
        fs::write(
            &rs,
            "pub fn a() { 1 }\npub fn b() {\n    2\n}\nfn c() { 3 }\n",
        )
        .unwrap();
        let plan_rs = plan_edit_smart(&EditRequest {
            path: rs.to_str().unwrap(),
            target: None,
            replacement: "pub fn b() {\n    20\n}",
            replace_all: false,
            create: false,
            symbol: Some("b"),
            start_line: None,
            end_line: None,
        })
        .unwrap();
        assert!(plan_rs.updated.contains("20"));
        assert!(plan_rs.updated.contains("fn c()"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pre_write_validation_rejects_broken_syntax_before_disk() {
        let dir = std::env::temp_dir().join(format!("vexo-syntax-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let py = dir.join("bad.py");
        fs::write(&py, "x = 1\n").unwrap();
        let err = plan_edit_smart(&EditRequest {
            path: py.to_str().unwrap(),
            target: Some("x = 1"),
            replacement: "def broken(:\n    pass",
            replace_all: false,
            create: false,
            symbol: None,
            start_line: None,
            end_line: None,
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("syntax"), "err={err}");

        let js = dir.join("bad.json");
        fs::write(&js, "{\"a\": 1}").unwrap();
        assert!(
            plan_edit_smart(&EditRequest {
                path: js.to_str().unwrap(),
                target: Some("1"),
                replacement: "{",
                replace_all: false,
                create: false,
                symbol: None,
                start_line: None,
                end_line: None,
            })
            .is_err()
        );

        let tm = dir.join("bad.toml");
        fs::write(&tm, "a = 1\n").unwrap();
        assert!(
            plan_edit_smart(&EditRequest {
                path: tm.to_str().unwrap(),
                target: Some("a = 1"),
                replacement: "a = [unterminated",
                replace_all: false,
                create: false,
                symbol: None,
                start_line: None,
                end_line: None,
            })
            .is_err()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_overwrite_ignores_stale_target_fields() {
        let dir = std::env::temp_dir().join(format!("vexo-create-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("codec.py");
        fs::write(&file, "old line one\nold line two\n").unwrap();
        let req = EditRequest {
            path: file.to_str().unwrap(),
            target: Some("old line one"),
            replacement: "brand new content\n",
            replace_all: false,
            create: true,
            symbol: None,
            start_line: None,
            end_line: None,
        };
        let plan = plan_edit_smart(&req).unwrap();
        assert_eq!(plan.updated, "brand new content\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_edit_allows_full_file_rewrite_when_create_is_true() {
        let dir = std::env::temp_dir().join(format!("vexo-overwrite-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();

        let py = dir.join("mod.py");
        fs::write(&py, "def old():\n    return 1\n").unwrap();
        let plan = plan_edit_smart(&EditRequest {
            path: py.to_str().unwrap(),
            target: None,
            replacement: "def fresh():\n    return 2\n",
            replace_all: false,
            create: true,
            symbol: None,
            start_line: None,
            end_line: None,
        })
        .unwrap();
        assert!(plan.existed);
        assert_eq!(plan.updated, "def fresh():\n    return 2\n");
        assert_eq!(plan.changes_count, 1);

        let bad = plan_edit_smart(&EditRequest {
            path: py.to_str().unwrap(),
            target: None,
            replacement: "def broken(:\n    pass\n",
            replace_all: false,
            create: true,
            symbol: None,
            start_line: None,
            end_line: None,
        })
        .unwrap_err()
        .to_string();
        assert!(bad.contains("syntax"), "expected syntax error, got: {bad}");

        let err = plan_edit_smart(&EditRequest {
            path: py.to_str().unwrap(),
            target: None,
            replacement: "def nope():\n    return 3\n",
            replace_all: false,
            create: false,
            symbol: None,
            start_line: None,
            end_line: None,
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("create=true"), "unexpected error: {err}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_file_on_directory_returns_listing() {
        let dir = std::env::temp_dir().join(format!("vexo-dirlist-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "hello").unwrap();
        fs::write(dir.join("sub/b.py"), "x = 1").unwrap();
        let out = read_file_impl(dir.to_str().unwrap(), None, None, true).unwrap();
        assert!(out.contains("Directory "));
        assert!(out.contains("[dir]  sub"));
        assert!(out.contains("[file] a.txt"));
        assert!(out.contains("[file] b.py"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tilde_paths_expand_and_symlinks_edit_target() {
        let home = Path::new("/tmp/fake-home");
        assert_eq!(
            expand_user_path_with_home("~/real.txt", Some(home)),
            home.join("real.txt")
        );
        assert_eq!(
            expand_user_path_with_home("~", Some(home)),
            home.to_path_buf()
        );
        let dir = std::env::temp_dir().join(format!("vexo-symlink-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real.txt");
        fs::write(&target, "alpha\nbeta\n").unwrap();
        let link = dir.join("link.txt");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let raw = read_file_raw(link.to_str().unwrap(), None, None).unwrap();
        assert_eq!(raw, "alpha\nbeta\n");
        let plan = plan_edit_smart(&EditRequest {
            path: link.to_str().unwrap(),
            target: Some("beta"),
            replacement: "gamma",
            replace_all: false,
            create: false,
            symbol: None,
            start_line: None,
            end_line: None,
        })
        .unwrap();
        apply_edit(&plan).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(fs::read_to_string(&target).unwrap().contains("gamma"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_file_rejects_inverted_and_out_of_range_lines_without_panicking() {
        let dir = std::env::temp_dir().join(format!("vexo-range-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("lines.txt");
        fs::write(&p, "1\n2\n3\n").unwrap();
        let path = p.to_str().unwrap();
        assert!(read_file_lines(path, Some(3), Some(2)).is_err());
        assert!(read_file_lines(path, Some(9), None).is_err());
        assert!(read_file_lines(path, Some(0), Some(1)).is_err());
        assert!(
            read_file_lines(path, Some(2), Some(99))
                .unwrap()
                .contains("2 | 2")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delimiters_allow_quote_and_jsonc_edits_when_source_already_has_them() {
        let dir = std::env::temp_dir().join(format!("vexo-syn2-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ts = dir.join("app.ts");
        fs::write(&ts, "const s = '}'\nconst t = `{`\n").unwrap();
        let plan = plan_edit_smart(&EditRequest {
            path: ts.to_str().unwrap(),
            target: Some("const t = `{`"),
            replacement: "const t = `x`",
            replace_all: false,
            create: false,
            symbol: None,
            start_line: None,
            end_line: None,
        })
        .unwrap();
        assert!(plan.updated.contains("const t = `x`"));
        let jsonc = dir.join("tsconfig.json");
        fs::write(&jsonc, "{\n  // keep this comment\n  \"a\": 1\n}\n").unwrap();
        let plan2 = plan_edit_smart(&EditRequest {
            path: jsonc.to_str().unwrap(),
            target: Some("\"a\": 1"),
            replacement: "\"a\": 2",
            replace_all: false,
            create: false,
            symbol: None,
            start_line: None,
            end_line: None,
        })
        .unwrap();
        assert!(plan2.updated.contains("\"a\": 2"));
        let _ = fs::remove_dir_all(&dir);
    }
}
