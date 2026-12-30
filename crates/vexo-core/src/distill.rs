use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use vexo_protocol::{TraceRecord, TraceStep};

#[derive(Debug, Clone)]
pub struct DistillResult {
    pub skill_dir: PathBuf,
    pub skill_name: String,
    pub steps_kept: usize,
    pub steps_dropped: usize,
}

pub fn sanitize_slug(raw: &str) -> Result<String> {
    let cleaned: String = raw
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() || trimmed.contains("..") {
        bail!("invalid skill slug '{raw}'");
    }
    Ok(trimmed)
}

pub fn distill_trace_to_skill(
    trace: &TraceRecord,
    name: &str,
    dest_root: &Path,
) -> Result<DistillResult> {
    let slug = sanitize_slug(name)?;
    let (kept, dropped): (Vec<&TraceStep>, Vec<&TraceStep>) = trace
        .steps
        .iter()
        .partition(|s| s.ok && !matches!(s.tool.as_str(), "todo" | "ctx" | "finish"));

    if kept.is_empty() {
        bail!(
            "trace #{} contains no verified successful steps to distill",
            trace.id
        );
    }

    let skill_dir = dest_root.join(&slug);
    fs::create_dir_all(&skill_dir)?;

    let triggers = extract_triggers(&trace.prompt);
    let title = format!("Distilled: {}", clip(&trace.prompt, 60));
    let description = format!(
        "Compiled from verified trace #{} ({} kept steps, {} dropped).",
        trace.id,
        kept.len(),
        dropped.len()
    );

    let triggers_toml = triggers
        .iter()
        .map(|t| format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join(", ");

    let skill_toml = format!(
        "name = \"{slug}\"\n\
         title = \"{}\"\n\
         description = \"{}\"\n\
         triggers = [{triggers_toml}]\n\n\
         [capabilities]\n\
         net = false\n\
         fs_scope = \"workspace\"\n\
         requires_bins = []\n\
         py_packages = []\n",
        escape_toml(&title),
        escape_toml(&description),
    );
    fs::write(skill_dir.join("skill.toml"), skill_toml)?;

    let mut md = String::new();
    md.push_str(&format!("# @{slug} - {title}\n\n"));
    md.push_str(&format!(
        "Distilled from verified trace #{} on {}.\n\n## Verified Steps\n",
        trace.id, trace.created_at
    ));
    for (idx, st) in kept.iter().enumerate() {
        md.push_str(&format!(
            "{}. [{}] {}\n",
            idx + 1,
            st.tool,
            st.intent.trim()
        ));
        if let Some(ref cmd) = st.command {
            md.push_str(&format!("   `{}`\n", clip(cmd, 120)));
        }
    }
    if let Some(ref nxt) = trace.summary.next_step {
        md.push_str(&format!("\n## Follow-up\n{nxt}\n"));
    }
    fs::write(skill_dir.join("SKILL.md"), md)?;

    let helper_py = render_helper_py(&slug, &kept);
    fs::write(skill_dir.join("helper.py"), helper_py)?;

    let verify_py = render_verify_py(&slug, &kept);
    fs::write(skill_dir.join("verify.py"), verify_py)?;

    Ok(DistillResult {
        skill_dir,
        skill_name: slug,
        steps_kept: kept.len(),
        steps_dropped: dropped.len(),
    })
}

fn extract_triggers(prompt: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw_tok in prompt.split_whitespace() {
        let clean: String = raw_tok
            .trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.')
            .to_ascii_lowercase();
        if clean.len() >= 3 && !is_stopword(&clean) && seen.insert(clean.clone()) {
            out.push(clean);
            if out.len() >= 8 {
                break;
            }
        }
    }
    if out.is_empty() {
        out.push("distilled-task".to_string());
    }
    out
}

fn is_stopword(word: &str) -> bool {
    matches!(
        word,
        "the"
            | "and"
            | "for"
            | "with"
            | "from"
            | "that"
            | "this"
            | "into"
            | "make"
            | "check"
            | "please"
            | "сделай"
            | "нужно"
            | "чтобы"
            | "этот"
            | "этом"
            | "как"
            | "для"
    )
}

fn render_helper_py(slug: &str, steps: &[&TraceStep]) -> String {
    let mut out = String::new();
    out.push_str("\"\"\"Auto-distilled helper generated from a verified vexo trace.\"\"\"\n\n");
    out.push_str("import vexo\n\n\n");
    out.push_str("def run(dry_run: bool = False) -> list:\n");
    out.push_str(&format!(
        "    \"\"\"Replay verified steps for skill @{slug}.\"\"\"\n"
    ));
    out.push_str("    results = []\n");
    for (idx, st) in steps.iter().enumerate() {
        let cmd = st.command.as_deref().unwrap_or("");
        let cmd_var = format!("_cmd_{idx}");
        let intent = st.intent.replace('\n', " ");
        if st.tool == "bash" || st.tool == "code" {
            out.push_str(&format!("    # step {}: {}\n", idx + 1, intent));
            out.push_str(&format!("    {cmd_var} = {cmd:?}\n"));
            out.push_str("    if not dry_run:\n");
            out.push_str(&format!(
                "        results.append(vexo.run_shell({cmd_var}, timeout_secs=60))\n"
            ));
            out.push_str("    else:\n");
            out.push_str(&format!(
                "        results.append({{\"dry_run\": True, \"step\": {}, \"command\": {cmd_var}}})\n",
                idx + 1
            ));
        } else if st.tool == "file" || st.tool == "find" || st.tool == "web" || st.tool == "logs" {
            out.push_str(&format!("    # step {}: {}\n", idx + 1, intent));
            let note = format!(
                "manual/file step {}: {}",
                idx + 1,
                escape_py_comment(&intent)
            );
            out.push_str(&format!(
                "    results.append({{\"note\": {note:?}, \"command\": {cmd:?}}})\n"
            ));
        }
    }
    out.push_str("    return results\n");
    out
}

fn render_verify_py(slug: &str, steps: &[&TraceStep]) -> String {
    let check_step = steps
        .iter()
        .rev()
        .find(|s| (s.tool == "bash" || s.tool == "code") && s.command.is_some());
    let mut out = String::new();
    out.push_str("\"\"\"Verification gate generated from a verified vexo trace.\"\"\"\n\n");
    out.push_str("import vexo\n\n\n");
    out.push_str("def verify() -> bool:\n");
    out.push_str(&format!(
        "    \"\"\"Run the final verified check for skill @{slug}.\"\"\"\n"
    ));
    if let Some(st) = check_step {
        let cmd = st.command.as_deref().unwrap_or("");
        out.push_str(&format!("    cmd = {cmd:?}\n"));
        out.push_str("    res = vexo.run_shell(cmd, timeout_secs=60)\n");
        out.push_str("    return bool(res.get(\"ok\"))\n");
    } else {
        out.push_str("    return True\n");
    }
    out
}

fn escape_py_comment(s: &str) -> String {
    s.replace('\n', " ")
}

fn escape_toml(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::SkillRegistry;
    use std::process::Command;
    use vexo_protocol::SummaryCard;

    #[test]
    fn distills_trace_and_loads_back_into_skill_registry() {
        let dir = std::env::temp_dir().join(format!("vexo-distill-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let trace = TraceRecord {
            id: 42,
            created_at: "2026-12-29T12:00:00Z".to_string(),
            model: "test".to_string(),
            prompt: "Rotate nginx logs and verify disk free".to_string(),
            thinking: String::new(),
            steps: vec![
                TraceStep {
                    tool: "bash".to_string(),
                    intent: "Check nginx logs directory".to_string(),
                    command: Some("ls -la /var/log/nginx".to_string()),
                    exit_code: Some(0),
                    output: "access.log".to_string(),
                    ok: true,
                },
                TraceStep {
                    tool: "bash".to_string(),
                    intent: "Broken probe".to_string(),
                    command: Some("false".to_string()),
                    exit_code: Some(1),
                    output: "failed".to_string(),
                    ok: false,
                },
                TraceStep {
                    tool: "bash".to_string(),
                    intent: "Verify disk free".to_string(),
                    command: Some("df -h /".to_string()),
                    exit_code: Some(0),
                    output: "/dev/sda1 10G 4G 6G 40% /".to_string(),
                    ok: true,
                },
            ],
            summary: SummaryCard {
                summary: "Checked logs.".to_string(),
                details: vec![],
                next_step: Some("Monitor weekly.".to_string()),
                steps_count: 3,
                tool_counts: vec![("bash".to_string(), 3)],
                elapsed_ms: 100,
                trace_id: 42,
                ctx_saved_bytes: 0,
                file_changes: Vec::new(),
                undo_session_id: None,
            },
            prompt_tokens: Some(200),
            completion_tokens: Some(40),
        };

        let res = distill_trace_to_skill(&trace, "Nginx Logs Check", &dir).unwrap();
        assert_eq!(res.skill_name, "nginx-logs-check");
        assert_eq!(res.steps_kept, 2);
        assert_eq!(res.steps_dropped, 1);
        assert!(res.skill_dir.join("skill.toml").exists());
        assert!(res.skill_dir.join("SKILL.md").exists());
        assert!(res.skill_dir.join("helper.py").exists());
        assert!(res.skill_dir.join("verify.py").exists());

        let reg = SkillRegistry::from_dir(&dir);
        let loaded = reg.get("nginx-logs-check").expect("distilled skill loaded");
        assert!(loaded.helper_py.as_deref().unwrap().contains("df -h /"));
        assert!(loaded.verify_py.as_deref().unwrap().contains("df -h /"));

        for py in [
            res.skill_dir.join("helper.py"),
            res.skill_dir.join("verify.py"),
        ] {
            let status = Command::new("python3")
                .args(["-m", "py_compile"])
                .arg(&py)
                .status()
                .unwrap();
            assert!(status.success(), "py_compile failed for {}", py.display());
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
