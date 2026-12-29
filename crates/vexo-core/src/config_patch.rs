use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::files::{self, EditPlan, MAX_EDIT_BYTES, build_diff_preview};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigAction {
    Set,
    Delete,
    Append,
}

impl ConfigAction {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "set" | "update" | "replace" | "upsert" => Ok(Self::Set),
            "delete" | "remove" | "del" | "unset" => Ok(Self::Delete),
            "append" | "add" => Ok(Self::Append),
            other => bail!("unsupported config action '{other}': use set, delete, or append"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfigPatchOp {
    pub section: Option<String>,
    pub key: String,
    pub value: Option<String>,
    pub action: ConfigAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigFormat {
    Json,
    Toml,
    SystemdOrIni,
    EnvOrSysctl,
}

pub fn plan_config_patch(
    path: &str,
    format_hint: Option<&str>,
    ops: &[ConfigPatchOp],
) -> Result<EditPlan> {
    if ops.is_empty() {
        bail!("config_set requires at least one operation");
    }
    let p = Path::new(path);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join(p)
    };
    if files::is_forbidden_abs(&abs) {
        bail!("refusing to modify protected system path: {path}");
    }

    let existed = p.exists();
    let original = if existed {
        if p.is_dir() {
            bail!("{path} is a directory");
        }
        let meta = fs::metadata(p)?;
        if meta.len() > MAX_EDIT_BYTES as u64 {
            bail!("{path} is too large to patch safely");
        }
        Some(fs::read_to_string(p).with_context(|| format!("cannot read text file {path}"))?)
    } else {
        None
    };

    let fmt = detect_format(path, format_hint, original.as_deref());
    let base = original.clone().unwrap_or_default();
    let updated = match fmt {
        ConfigFormat::Json => patch_json(&base, ops)?,
        ConfigFormat::Toml => patch_sections(&base, ops, SectionStyle::Toml)?,
        ConfigFormat::SystemdOrIni => patch_sections(&base, ops, SectionStyle::Ini)?,
        ConfigFormat::EnvOrSysctl => patch_kv(&base, ops)?,
    };

    if !existed && updated.trim().is_empty() {
        bail!("config_set produced an empty file for new path {path}");
    }

    let diff_preview = build_diff_preview(&base, &updated, 16);
    let changes_count = ops.len();
    Ok(EditPlan {
        path: p.to_path_buf(),
        existed,
        original,
        updated,
        diff_preview,
        changes_count,
    })
}

fn detect_format(path: &str, hint: Option<&str>, original: Option<&str>) -> ConfigFormat {
    if let Some(h) = hint.map(|s| s.trim().to_ascii_lowercase())
        && !h.is_empty()
        && h != "auto"
    {
        return match h.as_str() {
            "json" => ConfigFormat::Json,
            "toml" => ConfigFormat::Toml,
            "ini" | "systemd" | "service" | "unit" => ConfigFormat::SystemdOrIni,
            "env" | "dotenv" | "sysctl" | "kv" | "conf" => ConfigFormat::EnvOrSysctl,
            _ => ConfigFormat::EnvOrSysctl,
        };
    }
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".json") {
        ConfigFormat::Json
    } else if lower.ends_with(".toml") {
        ConfigFormat::Toml
    } else if lower.ends_with(".ini")
        || lower.ends_with(".service")
        || lower.ends_with(".timer")
        || lower.ends_with(".socket")
        || lower.ends_with(".mount")
        || lower.ends_with(".target")
    {
        ConfigFormat::SystemdOrIni
    } else if lower.ends_with(".env") || lower.ends_with(".conf") || lower.ends_with(".properties")
    {
        ConfigFormat::EnvOrSysctl
    } else if let Some(text) = original {
        let trimmed = text.trim_start();
        if trimmed.starts_with('{') {
            ConfigFormat::Json
        } else if trimmed.lines().any(|l| {
            let t = l.trim_start();
            t.starts_with('[') && !t.starts_with("[[") && t.contains(']')
        }) {
            ConfigFormat::SystemdOrIni
        } else {
            ConfigFormat::Toml
        }
    } else {
        ConfigFormat::EnvOrSysctl
    }
}

fn patch_json(base: &str, ops: &[ConfigPatchOp]) -> Result<String> {
    let mut root: Value = if base.trim().is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(base).context("existing JSON config is invalid")?
    };

    for op in ops {
        let path_parts: Vec<&str> = match op.section.as_deref() {
            Some(sec) if !sec.trim().is_empty() => sec
                .split('.')
                .chain(std::iter::once(op.key.as_str()))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect(),
            _ => vec![op.key.trim()],
        };
        if path_parts.is_empty() {
            bail!("JSON config key cannot be empty");
        }
        let parsed_val = match (&op.value, op.action) {
            (Some(raw), _) => parse_json_scalar_or_literal(raw),
            (None, ConfigAction::Delete) => Value::Null,
            (None, _) => bail!("key '{}' requires a value", op.key),
        };
        match op.action {
            ConfigAction::Delete => {
                delete_json_path(&mut root, &path_parts);
            }
            ConfigAction::Set | ConfigAction::Append => {
                set_json_path(&mut root, &path_parts, parsed_val)?;
            }
        }
    }

    let mut rendered = serde_json::to_string_pretty(&root)?;
    rendered.push('\n');
    serde_json::from_str::<Value>(&rendered).context("patched JSON failed validation")?;
    Ok(rendered)
}

fn parse_json_scalar_or_literal(raw: &str) -> Value {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return v;
    }
    Value::String(raw.to_string())
}

fn set_json_path(root: &mut Value, path: &[&str], value: Value) -> Result<()> {
    if path.is_empty() {
        bail!("empty JSON path");
    }
    if !root.is_object() {
        *root = Value::Object(serde_json::Map::new());
    }
    let mut cur = root;
    for seg in &path[..path.len() - 1] {
        let obj = cur.as_object_mut().context("JSON parent must be object")?;
        let entry = obj
            .entry((*seg).to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(serde_json::Map::new());
        }
        cur = entry;
    }
    let obj = cur.as_object_mut().context("JSON target must be object")?;
    obj.insert(path[path.len() - 1].to_string(), value);
    Ok(())
}

fn delete_json_path(root: &mut Value, path: &[&str]) {
    if path.is_empty() {
        return;
    }
    let mut cur = root;
    for seg in &path[..path.len() - 1] {
        let Some(next) = cur.get_mut(*seg) else {
            return;
        };
        cur = next;
    }
    if let Some(obj) = cur.as_object_mut() {
        obj.remove(path[path.len() - 1]);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SectionStyle {
    Toml,
    Ini,
}

fn patch_sections(base: &str, ops: &[ConfigPatchOp], style: SectionStyle) -> Result<String> {
    let mut current = base.to_string();
    for op in ops {
        current = apply_section_op(&current, op, style)?;
    }
    match style {
        SectionStyle::Toml => {
            toml::from_str::<toml::Value>(&current).context("patched TOML failed validation")?;
        }
        SectionStyle::Ini => {}
    }
    Ok(current)
}

fn apply_section_op(src: &str, op: &ConfigPatchOp, style: SectionStyle) -> Result<String> {
    let key = op.key.trim();
    if key.is_empty() {
        bail!("config key cannot be empty");
    }
    let had_trailing_nl = src.ends_with('\n');
    let mut lines: Vec<String> = src.lines().map(str::to_string).collect();

    let target_section = op
        .section
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let section_header = target_section.map(|s| format!("[{s}]"));

    let parsed = match (&op.value, op.action) {
        (Some(raw), ConfigAction::Set | ConfigAction::Append) => {
            Some(format_section_value(raw, style))
        }
        (_, ConfigAction::Delete) => None,
        (None, _) => bail!("key '{key}' requires a value"),
    };

    // Find the active section range [start..end] in lines.
    let (sec_start, _) = find_section_range(&lines, target_section);

    let key_matches = |line: &str| -> bool {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') || t.starts_with('[') {
            return false;
        }
        let Some((lhs, _)) = t.split_once('=') else {
            return false;
        };
        lhs.trim().eq_ignore_ascii_case(key)
    };

    let sep = match style {
        SectionStyle::Toml => " = ",
        SectionStyle::Ini => "=",
    };
    let val_str = parsed.as_deref().unwrap_or("");

    if let Some((s, e)) = sec_start {
        match op.action {
            ConfigAction::Delete => {
                // Remove all matching keys inside section body [s+1..e].
                let mut idx = s + 1;
                while idx < e && idx < lines.len() {
                    if key_matches(&lines[idx]) {
                        lines.remove(idx);
                        return Ok(rejoin(lines, had_trailing_nl));
                    }
                    idx += 1;
                }
            }
            ConfigAction::Set => {
                let new_line = format!("{key}{sep}{val_str}");
                for line in lines.iter_mut().take(e).skip(s + 1) {
                    if key_matches(line) {
                        *line = new_line;
                        return Ok(rejoin(lines, had_trailing_nl));
                    }
                }
                // Insert before next section or at end of file if section is last.
                let insert_at = if e == lines.len() {
                    trim_trailing_blanks(&lines)
                } else {
                    e
                };
                lines.insert(insert_at, new_line);
            }
            ConfigAction::Append => {
                let new_line = format!("{key}{sep}{val_str}");
                let insert_at = if e == lines.len() {
                    trim_trailing_blanks(&lines)
                } else {
                    e
                };
                lines.insert(insert_at, new_line);
            }
        }
    } else if let Some(ref header) = section_header {
        // Section doesn't exist yet.
        match op.action {
            ConfigAction::Delete => return Ok(src.to_string()),
            ConfigAction::Set | ConfigAction::Append => {
                let ins = trim_trailing_blanks(&lines);
                lines.truncate(ins);
                if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
                    lines.push(String::new());
                }
                lines.push(header.clone());
                lines.push(format!("{key}{sep}{val_str}"));
            }
        }
    } else {
        // Root (no section): operate across whole file before first section.
        let root_end = find_first_section(&lines).unwrap_or(lines.len());
        match op.action {
            ConfigAction::Delete => {
                for idx in 0..root_end {
                    if key_matches(&lines[idx]) {
                        lines.remove(idx);
                        return Ok(rejoin(lines, had_trailing_nl));
                    }
                }
            }
            ConfigAction::Set => {
                let new_line = format!("{key}{sep}{val_str}");
                for line in lines.iter_mut().take(root_end) {
                    if key_matches(line) {
                        *line = new_line;
                        return Ok(rejoin(lines, had_trailing_nl));
                    }
                }
                let insert_at = trim_trailing_blanks(&lines[..root_end]);
                lines.insert(insert_at, new_line);
            }
            ConfigAction::Append => {
                let new_line = format!("{key}{sep}{val_str}");
                let insert_at = trim_trailing_blanks(&lines[..root_end]);
                lines.insert(insert_at, new_line);
            }
        }
    }

    Ok(rejoin(lines, had_trailing_nl || !src.is_empty()))
}

fn find_first_section(lines: &[String]) -> Option<usize> {
    lines.iter().position(|l| {
        let t = l.trim();
        t.starts_with('[') && t.ends_with(']')
    })
}

fn find_section_range(
    lines: &[String],
    target: Option<&str>,
) -> (Option<(usize, usize)>, Option<usize>) {
    match target {
        None => (None, find_first_section(lines)),
        Some(sec) => {
            let header = format!("[{sec}]");
            let start = lines
                .iter()
                .position(|l| l.trim().eq_ignore_ascii_case(&header));
            if let Some(s) = start {
                let end = lines
                    .iter()
                    .enumerate()
                    .skip(s + 1)
                    .find(|(_, l)| {
                        let t = l.trim();
                        t.starts_with('[') && t.ends_with(']')
                    })
                    .map(|(i, _)| i)
                    .unwrap_or(lines.len());
                (Some((s, end)), None)
            } else {
                (None, None)
            }
        }
    }
}

fn trim_trailing_blanks(lines: &[String]) -> usize {
    let mut n = lines.len();
    while n > 0 && lines[n - 1].trim().is_empty() {
        n -= 1;
    }
    n
}

fn rejoin(lines: Vec<String>, trailing_nl: bool) -> String {
    let mut out = lines.join("\n");
    if trailing_nl && !out.is_empty() {
        out.push('\n');
    }
    out
}

fn format_section_value(raw: &str, style: SectionStyle) -> String {
    match style {
        SectionStyle::Toml => {
            let trimmed = raw.trim();
            if trimmed.starts_with('[')
                || trimmed.starts_with('{')
                || trimmed.starts_with('"')
                || trimmed.parse::<i64>().is_ok()
                || trimmed.parse::<f64>().is_ok()
                || matches!(trimmed, "true" | "false")
            {
                trimmed.to_string()
            } else {
                serde_json::to_string(raw).unwrap_or_else(|_| format!("\"{raw}\""))
            }
        }
        SectionStyle::Ini => raw.trim().to_string(),
    }
}

fn patch_kv(base: &str, ops: &[ConfigPatchOp]) -> Result<String> {
    let had_trailing_nl = base.ends_with('\n');
    let mut lines: Vec<String> = base.lines().map(str::to_string).collect();

    for op in ops {
        let key = op.key.trim();
        if key.is_empty() {
            bail!("config key cannot be empty");
        }
        let matches_key = |line: &str| -> Option<(String, Option<String>)> {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
                return None;
            }
            let (lhs, rhs) = t.split_once('=')?;
            if lhs.trim().eq_ignore_ascii_case(key) {
                let sep = if rhs.starts_with(' ') { " = " } else { "=" };
                Some((sep.to_string(), Some(rhs.trim().to_string())))
            } else {
                None
            }
        };

        let existing_idx = lines.iter().position(|l| matches_key(l).is_some());
        match op.action {
            ConfigAction::Delete => {
                if let Some(idx) = existing_idx {
                    lines.remove(idx);
                }
            }
            ConfigAction::Set | ConfigAction::Append => {
                let raw_val = op
                    .value
                    .as_deref()
                    .context("key requires a value for set/append")?
                    .trim();
                if let Some(idx) = existing_idx {
                    let sep = matches_key(&lines[idx])
                        .map(|(s, _)| s)
                        .unwrap_or_else(|| " = ".to_string());
                    if op.action == ConfigAction::Set {
                        lines[idx] = format!("{key}{sep}{raw_val}");
                    } else {
                        lines.insert(idx + 1, format!("{key}{sep}{raw_val}"));
                    }
                } else {
                    let sep = if lines.iter().any(|l| l.contains(" = ")) {
                        " = "
                    } else {
                        "="
                    };
                    let insert_at = trim_trailing_blanks(&lines);
                    lines.insert(insert_at, format!("{key}{sep}{raw_val}"));
                }
            }
        }
    }

    Ok(rejoin(lines, had_trailing_nl || !base.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_file(name: &str, content: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("vexo-cfgpatch-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        fs::write(&p, content).unwrap();
        p
    }

    #[test]
    fn toml_set_preserves_comments_and_validates() {
        let p = tmp_file(
            "app.toml",
            "# prod config\n[server]\nport = 8080\nhost = \"127.0.0.1\"\n",
        );
        let plan = plan_config_patch(
            p.to_str().unwrap(),
            None,
            &[ConfigPatchOp {
                section: Some("server".to_string()),
                key: "port".to_string(),
                value: Some("9440".to_string()),
                action: ConfigAction::Set,
            }],
        )
        .unwrap();
        assert!(plan.updated.contains("# prod config"));
        assert!(plan.updated.contains("port = 9440"));
        assert!(plan.updated.contains("host = \"127.0.0.1\""));
        assert!(!plan.updated.contains("8080"));
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn json_patch_sets_nested_keys_and_deletes() {
        let p = tmp_file("conf.json", "{\"a\": {\"b\": 1, \"old\": true}}\n");
        let plan = plan_config_patch(
            p.to_str().unwrap(),
            None,
            &[
                ConfigPatchOp {
                    section: Some("a".to_string()),
                    key: "b".to_string(),
                    value: Some("42".to_string()),
                    action: ConfigAction::Set,
                },
                ConfigPatchOp {
                    section: Some("a".to_string()),
                    key: "old".to_string(),
                    value: None,
                    action: ConfigAction::Delete,
                },
            ],
        )
        .unwrap();
        let v: Value = serde_json::from_str(&plan.updated).unwrap();
        assert_eq!(v["a"]["b"], 42);
        assert!(v["a"].get("old").is_none());
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn systemd_unit_set_append_delete() {
        let p = tmp_file(
            "worker.service",
            "[Unit]\nDescription=Worker\n\n[Service]\nExecStart=/bin/true\n",
        );
        let plan = plan_config_patch(
            p.to_str().unwrap(),
            None,
            &[
                ConfigPatchOp {
                    section: Some("Service".to_string()),
                    key: "ProtectSystem".to_string(),
                    value: Some("strict".to_string()),
                    action: ConfigAction::Set,
                },
                ConfigPatchOp {
                    section: Some("Service".to_string()),
                    key: "SystemCallFilter".to_string(),
                    value: Some("@system-service".to_string()),
                    action: ConfigAction::Append,
                },
            ],
        )
        .unwrap();
        assert!(plan.updated.contains("ProtectSystem=strict"));
        assert!(plan.updated.contains("SystemCallFilter=@system-service"));
    }

    #[test]
    fn toml_root_key_set_without_section() {
        let p = tmp_file("root.toml", "version = 1\n# keep\nmode = \"dev\"\n");
        let plan = plan_config_patch(
            p.to_str().unwrap(),
            None,
            &[ConfigPatchOp {
                section: None,
                key: "mode".to_string(),
                value: Some("prod".to_string()),
                action: ConfigAction::Set,
            }],
        )
        .unwrap();
        assert!(plan.updated.contains("# keep"));
        assert!(plan.updated.contains("mode = \"prod\""));
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn sysctl_and_env_patch() {
        let p = tmp_file(
            "99-hardening.conf",
            "# baseline\nkernel.kptr_restrict = 0\nkernel.dmesg_restrict = 0\n",
        );
        let plan = plan_config_patch(
            p.to_str().unwrap(),
            None,
            &[ConfigPatchOp {
                section: None,
                key: "kernel.kptr_restrict".to_string(),
                value: Some("1".to_string()),
                action: ConfigAction::Set,
            }],
        )
        .unwrap();
        assert!(plan.updated.contains("# baseline"));
        assert!(plan.updated.contains("kernel.kptr_restrict = 1"));
        assert!(plan.updated.contains("kernel.dmesg_restrict = 0"));
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn rejects_forbidden_system_paths() {
        assert!(
            plan_config_patch(
                "/etc/shadow",
                None,
                &[ConfigPatchOp {
                    section: None,
                    key: "root".to_string(),
                    value: Some("x".to_string()),
                    action: ConfigAction::Set,
                }]
            )
            .is_err()
        );
    }
}
