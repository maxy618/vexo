pub mod builtins;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SkillCapabilities {
    #[serde(default)]
    pub net: bool,
    #[serde(default)]
    pub fs_scope: String,
    #[serde(default)]
    pub requires_bins: Vec<String>,
    #[serde(default)]
    pub py_packages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillSource {
    BuiltIn,
    UserDir(PathBuf),
    WorkspaceDir(PathBuf),
}

#[derive(Debug, Clone)]
pub struct SkillPack {
    pub name: String,
    pub title: String,
    pub description: String,
    pub triggers: Vec<String>,
    pub capabilities: SkillCapabilities,
    pub instructions: String,
    pub helper_py: Option<String>,
    pub verify_py: Option<String>,
    pub source: SkillSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillMatch {
    pub name: String,
    pub title: String,
    pub explicit: bool,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
struct SkillToml {
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    triggers: Vec<String>,
    #[serde(default)]
    capabilities: SkillCapabilities,
}

pub struct SkillRegistry {
    skills: Vec<SkillPack>,
    fts: Mutex<Connection>,
}

impl SkillRegistry {
    pub fn load_default() -> Self {
        let mut by_name: BTreeMap<String, SkillPack> = BTreeMap::new();
        for pack in builtins::builtin_skills() {
            by_name.insert(pack.name.clone(), pack);
        }
        if let Some(cfg_dir) =
            dirs::home_dir().map(|h| h.join(".config").join("vexo").join("skills"))
        {
            load_skills_from_dir(&cfg_dir, |slug, pack| {
                by_name.insert(slug, pack);
            });
        }
        if let Ok(cwd) = std::env::current_dir() {
            let ws_dir = cwd.join(".vexo").join("skills");
            load_skills_from_dir(&ws_dir, |slug, pack| {
                by_name.insert(slug, pack);
            });
        }
        let skills: Vec<SkillPack> = by_name.into_values().collect();
        Self::from_packs(skills).unwrap_or_else(|_| Self::empty())
    }

    pub fn from_dir(dir: &Path) -> Self {
        let mut by_name: BTreeMap<String, SkillPack> = BTreeMap::new();
        load_skills_from_dir(dir, |slug, pack| {
            by_name.insert(slug, pack);
        });
        Self::from_packs(by_name.into_values().collect()).unwrap_or_else(|_| Self::empty())
    }

    pub fn from_packs(skills: Vec<SkillPack>) -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "CREATE TABLE skills (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                title TEXT NOT NULL,
                description TEXT NOT NULL,
                triggers TEXT NOT NULL,
                instructions TEXT NOT NULL
            );
            CREATE VIRTUAL TABLE skills_fts USING fts5(
                name,
                title,
                description,
                triggers,
                instructions,
                content='skills',
                content_rowid='id',
                tokenize='porter unicode61'
            );",
        )?;
        {
            let tx = conn.unchecked_transaction()?;
            for sk in &skills {
                let triggers_joined = sk.triggers.join(" ");
                tx.execute(
                    "INSERT INTO skills (name, title, description, triggers, instructions)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        sk.name,
                        sk.title,
                        sk.description,
                        triggers_joined,
                        sk.instructions
                    ],
                )?;
                let id = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO skills_fts(rowid, name, title, description, triggers, instructions)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        id,
                        sk.name,
                        sk.title,
                        sk.description,
                        triggers_joined,
                        sk.instructions
                    ],
                )?;
            }
            tx.commit()?;
        }
        Ok(Self {
            skills,
            fts: Mutex::new(conn),
        })
    }

    fn empty() -> Self {
        Self {
            skills: Vec::new(),
            fts: Mutex::new(Connection::open_in_memory().expect("in-memory sqlite")),
        }
    }

    pub fn list(&self) -> &[SkillPack] {
        &self.skills
    }

    pub fn get(&self, name_or_at: &str) -> Option<&SkillPack> {
        let clean = name_or_at
            .trim()
            .trim_start_matches('@')
            .to_ascii_lowercase();
        self.skills.iter().find(|s| s.name == clean)
    }

    pub fn extract_explicit_mentions<'a>(&'a self, prompt: &str) -> Vec<&'a SkillPack> {
        let mut seen = Vec::new();
        for slug in parse_at_mentions(prompt) {
            if let Some(pack) = self.get(&slug)
                && !seen
                    .iter()
                    .any(|(n, _): &(String, &SkillPack)| *n == pack.name)
            {
                seen.push((pack.name.clone(), pack));
            }
        }
        seen.into_iter().map(|(_, p)| p).collect()
    }

    pub fn detect_relevant_skills(&self, prompt: &str) -> Vec<SkillMatch> {
        let mut matches: Vec<SkillMatch> = Vec::new();
        let explicit = self.extract_explicit_mentions(prompt);
        for pack in &explicit {
            matches.push(SkillMatch {
                name: pack.name.clone(),
                title: pack.title.clone(),
                explicit: true,
                reason: format!("explicit @{}", pack.name),
            });
        }
        if matches.len() >= 2 {
            return matches;
        }

        let lower = prompt.to_lowercase();
        let mut scored: Vec<(usize, &SkillPack, Vec<String>)> = Vec::new();
        for pack in &self.skills {
            if matches.iter().any(|m| m.name == pack.name) {
                continue;
            }
            let mut hits = Vec::new();
            for trig in &pack.triggers {
                let t = trig.to_ascii_lowercase();
                if t.is_empty() {
                    continue;
                }
                if lower.contains(&t) {
                    hits.push(trig.clone());
                }
            }
            if !hits.is_empty() {
                // Weight extension/technical triggers higher than generic words.
                let score: usize = hits
                    .iter()
                    .map(|h| {
                        if h.starts_with('.') {
                            5
                        } else {
                            h.chars().count().min(12)
                        }
                    })
                    .sum();
                scored.push((score, pack, hits));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        for (_, pack, hits) in scored.into_iter().take(2 - matches.len()) {
            matches.push(SkillMatch {
                name: pack.name.clone(),
                title: pack.title.clone(),
                explicit: false,
                reason: format!("matched: {}", hits.join(", ")),
            });
        }
        matches
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<String> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(self.format_catalog());
        }
        let fts_q = build_fts_query(q);
        let lim = limit.clamp(1, 10);
        let conn = self
            .fts
            .lock()
            .map_err(|_| anyhow::anyhow!("skill index lock poisoned"))?;
        let mut stmt = conn.prepare(
            "SELECT s.name, s.title, s.description
             FROM skills_fts
             JOIN skills s ON s.id = skills_fts.rowid
             WHERE skills_fts MATCH ?1
             ORDER BY bm25(skills_fts)
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![fts_q, lim as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (name, title, desc) = r?;
            out.push(format!("@{} - {title}: {}", name, clip(&desc, 140)));
        }
        if out.is_empty() {
            // Fallback substring match so partial words and Russian stems hit cleanly.
            let ql = q.to_lowercase();
            for sk in &self.skills {
                if sk.name.contains(&ql)
                    || sk.title.to_lowercase().contains(&ql)
                    || sk.description.to_lowercase().contains(&ql)
                    || sk.triggers.iter().any(|t| t.to_lowercase().contains(&ql))
                {
                    out.push(format!(
                        "@{} - {}: {}",
                        sk.name,
                        sk.title,
                        clip(&sk.description, 140)
                    ));
                    if out.len() >= lim {
                        break;
                    }
                }
            }
        }
        if out.is_empty() {
            Ok(format!(
                "No skills matched '{q}'. Use action='list' to view installed skills."
            ))
        } else {
            Ok(out.join("\n"))
        }
    }

    pub fn format_catalog(&self) -> String {
        self.skills
            .iter()
            .map(|s| format!("@{} - {}: {}", s.name, s.title, clip(&s.description, 110)))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn format_loaded_skill(&self, skill: &SkillPack, vision_supported: bool) -> String {
        let mut out = format!(
            "[Loaded skill @{}: {}]\n{}\n",
            skill.name, skill.title, skill.instructions
        );
        if let Some(ref helper) = skill.helper_py {
            let funcs = extract_python_public_defs(helper);
            if !funcs.is_empty() {
                out.push_str(&format!(
                    "\nMounted in execute as `import vexo_skill`: {}\n",
                    funcs.join(", ")
                ));
            }
        }
        if skill.name == "pptx" || skill.name == "docx" || skill.name == "pdf" {
            if vision_supported {
                out.push_str("Vision is enabled: pass contact_sheet path to `vexo.inspect_image(path)` for optional visual review.\n");
            } else {
                out.push_str("Text-only model: rely on deterministic `verify_*` JSON errors/warnings/metrics without requiring Vision.\n");
            }
        }
        out
    }

    pub fn skill_venv_site_packages(skill_name: &str) -> Option<PathBuf> {
        let base = dirs::cache_dir()?
            .join("vexo")
            .join("skill-envs")
            .join(skill_name);
        let lib = base.join("lib");
        let rd = fs::read_dir(lib).ok()?;
        for entry in rd.flatten() {
            let sp = entry.path().join("site-packages");
            if sp.is_dir() {
                return Some(sp);
            }
        }
        None
    }
}

fn load_skills_from_dir(dir: &Path, mut insert: impl FnMut(String, SkillPack)) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if !path.is_dir() {
            continue;
        }
        if let Ok(pack) = load_skill_dir(&path) {
            insert(pack.name.clone(), pack);
        }
    }
}

pub fn load_skill_dir(dir: &Path) -> Result<SkillPack> {
    let toml_path = dir.join("skill.toml");
    let md_path = dir.join("SKILL.md");
    let raw_toml = fs::read_to_string(&toml_path)
        .with_context(|| format!("failed to read {}", toml_path.display()))?;
    let meta: SkillToml = toml::from_str(&raw_toml)
        .with_context(|| format!("invalid skill.toml at {}", toml_path.display()))?;
    let name = meta
        .name
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase();
    if name.is_empty() {
        bail!("skill.toml has empty name");
    }
    let instructions = fs::read_to_string(&md_path)
        .with_context(|| format!("failed to read {}", md_path.display()))?;
    let helper_path = dir.join("helper.py");
    let verify_path = dir.join("verify.py");
    Ok(SkillPack {
        name,
        title: if meta.title.trim().is_empty() {
            meta.name
        } else {
            meta.title
        },
        description: meta.description,
        triggers: meta.triggers,
        capabilities: meta.capabilities,
        instructions,
        helper_py: fs::read_to_string(helper_path).ok(),
        verify_py: fs::read_to_string(verify_path).ok(),
        source: SkillSource::UserDir(dir.to_path_buf()),
    })
}

fn parse_at_mentions(prompt: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = prompt.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' {
            let prev_ok = i == 0 || !chars[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                let mut j = i + 1;
                while j < chars.len()
                    && (chars[j].is_ascii_alphanumeric() || chars[j] == '-' || chars[j] == '_')
                {
                    j += 1;
                }
                if j > i + 1 {
                    let slug: String = chars[i + 1..j]
                        .iter()
                        .collect::<String>()
                        .to_ascii_lowercase();
                    // Exclude email-like handles (next char is '.' followed by letters) and npm scopes.
                    let trailing_dot_word = j + 1 < chars.len()
                        && chars[j] == '.'
                        && chars[j + 1].is_ascii_alphabetic();
                    if !trailing_dot_word {
                        out.push(slug);
                    }
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

fn build_fts_query(query: &str) -> String {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.')
                .trim_start_matches('@')
                .to_string()
        })
        .filter(|t| !t.is_empty())
        .take(8)
        .collect();
    if tokens.is_empty() {
        query.replace('"', "").to_string()
    } else {
        tokens
            .into_iter()
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" OR ")
    }
}

fn extract_python_public_defs(source: &str) -> Vec<String> {
    let mut defs = Vec::new();
    for line in source.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("def ") {
            let name = rest.split('(').next().unwrap_or("").trim();
            if !name.is_empty() && !name.starts_with('_') {
                defs.push(name.to_string());
            }
        }
    }
    defs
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
    use std::process::Command;

    #[test]
    fn extracts_explicit_mentions_and_ignores_emails() {
        let reg = SkillRegistry::load_default();
        let mentions = reg.extract_explicit_mentions(
            "Сделай @pptx для отчета, напиши на user@docx.org и проверь @data",
        );
        let names: Vec<String> = mentions.into_iter().map(|m| m.name.clone()).collect();
        assert_eq!(names, vec!["pptx".to_string(), "data".to_string()]);
    }

    #[test]
    fn auto_detects_russian_and_english_doc_and_ops_triggers() {
        let reg = SkillRegistry::load_default();

        let m1 = reg.detect_relevant_skills("Сделай презентацию про Linux в формате .pptx");
        assert!(!m1.is_empty());
        assert_eq!(m1[0].name, "pptx");
        assert!(!m1[0].explicit);

        let m2 = reg.detect_relevant_skills("Сделай реферат по ГОСТ в docx");
        assert!(!m2.is_empty());
        assert_eq!(m2[0].name, "docx");

        let m3 = reg.detect_relevant_skills("Fix wireguard tunnel and check ports");
        assert!(!m3.is_empty());
        assert_eq!(m3[0].name, "net-debug");
    }

    #[test]
    fn fts5_search_ranks_matching_skills() {
        let reg = SkillRegistry::load_default();
        let res = reg.search("gost docx margins", 3).unwrap();
        assert!(res.contains("@docx"), "got: {res}");
        let res2 = reg.search("presentation slides", 3).unwrap();
        assert!(res2.contains("@pptx"), "got: {res2}");
    }

    #[test]
    fn user_skill_dir_overrides_and_loads_toml_and_helper() {
        let dir = std::env::temp_dir().join(format!("vexo-skill-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sk_dir = dir.join("my-ops");
        fs::create_dir_all(&sk_dir).unwrap();
        fs::write(
            sk_dir.join("skill.toml"),
            "name = \"my-ops\"\ntitle = \"My Ops\"\ndescription = \"Custom ops skill\"\ntriggers = [\"my-ops-trigger\"]\n",
        )
        .unwrap();
        fs::write(sk_dir.join("SKILL.md"), "# Custom\nDo custom steps.\n").unwrap();
        fs::write(sk_dir.join("helper.py"), "def hello():\n    return 42\n").unwrap();

        let reg = SkillRegistry::from_dir(&dir);
        let loaded = reg.get("@my-ops").unwrap();
        assert_eq!(loaded.title, "My Ops");
        assert!(loaded.helper_py.as_deref().unwrap().contains("def hello"));
        assert_eq!(
            reg.detect_relevant_skills("run my-ops-trigger now")[0].name,
            "my-ops"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn document_studio_builds_and_verifies_pptx_docx_pdf() {
        let dir = std::env::temp_dir().join(format!("vexo-docstudio-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let pptx_py = dir.join("pptx_helper.py");
        let docx_py = dir.join("docx_helper.py");
        let pdf_py = dir.join("pdf_helper.py");
        let ops_py = dir.join("ops_helpers.py");
        fs::write(&pptx_py, builtins::PPTX_HELPER_PY).unwrap();
        fs::write(&docx_py, builtins::DOCX_HELPER_PY).unwrap();
        fs::write(&pdf_py, builtins::PDF_HELPER_PY).unwrap();
        fs::write(&ops_py, builtins::OPS_HELPERS_PY).unwrap();

        let out_pptx = dir.join("deck.pptx");
        let out_docx = dir.join("report.docx");
        let out_pdf = dir.join("summary.pdf");
        let render_dir = dir.join("renders");
        let sample_csv = dir.join("sample.csv");
        let sample_db = dir.join("sample.sqlite");
        let unit_out = dir.join("demo.service");
        fs::write(
            &sample_csv,
            "region,amount\neur,120.5\nus,340.0\neur,90.5\nus,200.0\n",
        )
        .unwrap();

        let py_script = format!(
            r#"
import importlib.util, json, sqlite3, sys

def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod

pptx_h = load("pptx_helper", {pptx_py:?})
docx_h = load("docx_helper", {docx_py:?})
pdf_h = load("pdf_helper", {pdf_py:?})
ops_h = load("ops_helpers", {ops_py:?})

deck_spec = {{
    "title": "Linux Agent Systems",
    "theme": "midnight",
    "slides": [
        {{"layout": "title", "title": "Vexo Architecture", "subtitle": "Reliable small-model Linux orchestration", "section_label": "OVERVIEW"}},
        {{"layout": "cards", "title": "Core Guarantees", "cards": [
            {{"title": "Deterministic", "text": "Layout verification without Vision"}},
            {{"title": "Safe Patching", "text": "Format-preserving config_set and syntax gates"}},
            {{"title": "Sandboxed", "text": "Rootless isolated execution across ext4, tmpfs, and Btrfs"}}
        ]}},
        {{"layout": "chart", "title": "Step Efficiency", "chart_type": "bar", "bars": [
            {{"label": "Vexo", "value": 76, "unit": "%"}},
            {{"label": "Heavy Agent", "value": 42, "unit": "%"}},
            {{"label": "Raw Shell", "value": 25, "unit": "%"}}
        ], "insights": ["Lower tokens per task", "Fewer stalled retries"]}},
        {{"layout": "timeline", "title": "Run Lifecycle", "steps": [
            {{"phase": "01", "title": "Plan", "text": "Inspect terminal evidence"}},
            {{"phase": "02", "title": "Execute", "text": "Code Mode chains over socket"}},
            {{"phase": "03", "title": "Verify", "text": "Deterministic checks pass"}}
        ]}},
        {{"layout": "comparison", "title": "Before vs After", "sides": [
            {{"heading": "Before", "bullets": ["Manual debugging loops"]}},
            {{"heading": "After", "bullets": ["Guided reversible fixes"]}}
        ]}},
        {{"layout": "stats", "title": "Key Targets", "metrics": [
            {{"value": "16:9", "label": "Widescreen exact EMU layout"}},
            {{"value": "0", "label": "Overlapping text boxes"}},
            {{"value": "100%", "label": "Deterministic verification"}}
        ], "takeaway": "Every slide checked by geometry and pixel telemetry."}},
        {{"layout": "table", "title": "Pipeline Stages", "headers": ["Stage", "Check"], "rows": [
            ["Build", "OOXML compiler + FreeType width guard"],
            ["Verify", "BBox overlap + margin bounds + LibreOffice render"]
        ]}}
    ]
}}
b_ppt = pptx_h.build_deck(deck_spec, {out_pptx:?})
v_ppt = pptx_h.verify_deck({out_pptx:?}, render_dir={render_dir:?})

doc_spec = {{
    "preset": "gost",
    "title": "Technical Report",
    "subtitle": "Verified GOST layout",
    "blocks": [
        {{"type": "cover", "kicker": "TECHNICAL REPORT", "title": "Vexo Architecture", "subtitle": "Verified GOST layout", "meta": ["Vexo Document Studio"]}},
        {{"type": "heading", "level": 1, "text": "1. Overview"}},
        {{"type": "paragraph", "text": "This report verifies **bold**, *italic*, and `code` inline formatting with exact A4 GOST margins."}},
        {{"type": "kpi_row", "items": [{{"value": "30mm", "label": "Left margin"}}, {{"value": "15mm", "label": "Right margin"}}]}},
        {{"type": "numbered", "items": ["First check", "Second check"]}},
        {{"type": "table", "headers": ["Param", "Value"], "rows": [["Left margin", "30 mm"], ["Right margin", "15 mm"]]}}
    ]
}}
b_doc = docx_h.build_docx(doc_spec, {out_docx:?})
v_doc = docx_h.verify_docx({out_docx:?}, expected_margins_mm={{"left": 30, "right": 15, "top": 20, "bottom": 20}}, render_dir={render_dir:?})

pdf_spec = {{
    "preset": "modern",
    "title": "Vexo Summary",
    "blocks": [
        {{"type": "cover", "kicker": "REPORT", "title": "Vexo Summary", "subtitle": "Deterministic PDF generation"}},
        {{"type": "heading", "level": 1, "text": "Overview"}},
        {{"type": "paragraph", "text": "Deterministic PDF generation with **bold** text."}},
        {{"type": "kpi_row", "items": [{{"value": "100%", "label": "Verified"}}]}},
        {{"type": "chart", "items": [{{"label": "Alpha", "value": 80}}, {{"label": "Beta", "value": 55}}]}}
    ]
}}
b_pdf = pdf_h.build_pdf(pdf_spec, {out_pdf:?})
v_pdf = pdf_h.verify_pdf({out_pdf:?}, required_text=["Vexo Summary"], render_dir={render_dir:?})

con = sqlite3.connect({sample_db:?})
con.execute("CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT)")
con.execute("INSERT INTO items(name) VALUES ('alpha'), ('beta')")
con.commit()
con.close()

csv_prof = ops_h.profile_csv({sample_csv:?})
csv_agg = ops_h.aggregate_csv({sample_csv:?}, "region", "amount")
db_prof = ops_h.profile_sqlite({sample_db:?})
svc = ops_h.generate_hardened_service("demo", "/usr/bin/sleep infinity", out_path={unit_out:?})
sysctl = ops_h.audit_sysctl(["kernel.kptr_restrict"])
sec = ops_h.full_security_report()

print(json.dumps({{
    "pptx_build": b_ppt,
    "pptx_verify": v_ppt,
    "docx_build": b_doc,
    "docx_verify": v_doc,
    "pdf_build": b_pdf,
    "pdf_verify": v_pdf,
    "csv_prof": csv_prof,
    "csv_agg": csv_agg,
    "db_prof": db_prof,
    "svc": svc,
    "sysctl": sysctl,
    "sec_ok": sec.get("ok"),
}}))
"#,
            pptx_py = pptx_py.to_str().unwrap(),
            docx_py = docx_py.to_str().unwrap(),
            pdf_py = pdf_py.to_str().unwrap(),
            ops_py = ops_py.to_str().unwrap(),
            out_pptx = out_pptx.to_str().unwrap(),
            out_docx = out_docx.to_str().unwrap(),
            out_pdf = out_pdf.to_str().unwrap(),
            render_dir = render_dir.to_str().unwrap(),
            sample_csv = sample_csv.to_str().unwrap(),
            sample_db = sample_db.to_str().unwrap(),
            unit_out = unit_out.to_str().unwrap(),
        );

        let script_path = dir.join("run_doc_studio.py");
        fs::write(&script_path, py_script).unwrap();
        let out = Command::new("python3")
            .arg(&script_path)
            .output()
            .expect("failed to run python3 document studio test");
        assert!(
            out.status.success(),
            "python failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let parsed: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("valid json from document studio");
        assert_eq!(parsed["pptx_build"]["ok"], true, "pptx build: {parsed}");
        assert_eq!(parsed["pptx_verify"]["ok"], true, "pptx verify: {parsed}");
        assert_eq!(parsed["docx_build"]["ok"], true, "docx build: {parsed}");
        assert_eq!(parsed["docx_verify"]["ok"], true, "docx verify: {parsed}");
        assert_eq!(parsed["csv_prof"]["ok"], true, "csv_prof: {parsed}");
        assert_eq!(parsed["csv_agg"]["ok"], true, "csv_agg: {parsed}");
        assert_eq!(parsed["db_prof"]["ok"], true, "db_prof: {parsed}");
        assert_eq!(parsed["svc"]["ok"], true, "svc: {parsed}");
        assert_eq!(parsed["sysctl"]["ok"], true, "sysctl: {parsed}");
        assert_eq!(parsed["sec_ok"], true, "sec_ok: {parsed}");
        assert!(out_pptx.exists() && out_docx.exists());
        if parsed["pdf_build"]["ok"] == true {
            assert_eq!(parsed["pdf_verify"]["ok"], true, "pdf verify: {parsed}");
            assert!(out_pdf.exists());
        } else {
            // Only allow skipping PDF build when neither weasyprint nor LibreOffice is installed.
            let has_pdf_engine = ["weasyprint", "soffice", "libreoffice"].iter().any(|bin| {
                Command::new("sh")
                    .args(["-c", &format!("command -v {bin} >/dev/null 2>&1")])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            });
            assert!(
                !has_pdf_engine,
                "PDF engine is installed so pdf_build must succeed: {parsed}"
            );
            let err_msg = parsed["pdf_build"]["error"].as_str().unwrap_or("");
            assert!(
                err_msg.to_ascii_lowercase().contains("soffice"),
                "unexpected pdf_build error on headless runner: {parsed}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
