use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

const DEFAULT_TTL_SECS: i64 = 24 * 60 * 60;

pub struct HostMemory {
    conn: Connection,
    facts: Vec<(String, String)>,
}

impl HostMemory {
    pub fn open_default() -> Result<Self> {
        let dir = dirs::data_local_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("vexo");
        fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
        let path = dir.join("host_memory.db");
        let conn = Connection::open(&path)
            .with_context(|| format!("failed to open host memory db {}", path.display()))?;
        let hm = Self {
            conn,
            facts: Vec::new(),
        };
        hm.init_schema()?;
        Ok(hm)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let hm = Self {
            conn: Connection::open_in_memory()?,
            facts: Vec::new(),
        };
        hm.init_schema()?;
        Ok(hm)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS host_facts (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                verify_cmd TEXT,
                verified_at INTEGER NOT NULL,
                ttl_secs INTEGER NOT NULL
            );",
        )?;
        Ok(())
    }

    pub fn warm_and_load(&mut self) {
        let now = unix_now();
        let builtin_keys = [
            "distro",
            "pkg_manager",
            "python_version",
            "systemd_version",
            "desktop_session",
            "home_fs",
        ];
        for key in builtin_keys {
            let existing = self.get_fresh(key, now).ok().flatten();
            if existing.is_none()
                && let Some(val) = probe_builtin_fact(key)
            {
                let _ = self.upsert_fact(key, &val, None, DEFAULT_TTL_SECS, now);
            }
        }
        self.facts = self.load_fresh_facts(now).unwrap_or_default();
    }

    pub fn upsert_fact(
        &self,
        key: &str,
        value: &str,
        verify_cmd: Option<&str>,
        ttl_secs: i64,
        now: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO host_facts (key, value, verify_cmd, verified_at, ttl_secs)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                verify_cmd = excluded.verify_cmd,
                verified_at = excluded.verified_at,
                ttl_secs = excluded.ttl_secs",
            params![key, value, verify_cmd, now, ttl_secs.max(60)],
        )?;
        Ok(())
    }

    pub fn set_fact(
        &mut self,
        key: &str,
        value: &str,
        verify_cmd: Option<&str>,
        ttl_secs: i64,
    ) -> Result<()> {
        let now = unix_now();
        self.upsert_fact(key, value, verify_cmd, ttl_secs, now)?;
        self.facts = self.load_fresh_facts(now)?;
        Ok(())
    }

    pub fn validate_stale_facts(&mut self) {
        let now = unix_now();
        let stale = self.load_stale_facts(now).unwrap_or_default();
        for (key, verify_cmd) in stale {
            if let Some(cmd) = verify_cmd
                && !cmd.trim().is_empty()
                && let Ok(out) = Command::new("bash").arg("-lc").arg(&cmd).output()
                && out.status.success()
            {
                let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !val.is_empty() {
                    let _ = self.upsert_fact(&key, &val, Some(&cmd), DEFAULT_TTL_SECS, now);
                }
            }
        }
        self.facts = self.load_fresh_facts(now).unwrap_or_default();
    }

    pub fn format_compact_header(&self) -> String {
        if self.facts.is_empty() {
            return String::new();
        }
        let pairs: Vec<String> = self
            .facts
            .iter()
            .map(|(k, v)| {
                if k == "home_fs" {
                    format!("fs={v}")
                } else {
                    v.clone()
                }
            })
            .collect();
        format!("host: {}", pairs.join(" | "))
    }

    fn get_fresh(&self, key: &str, now: i64) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT value, verified_at, ttl_secs FROM host_facts WHERE key = ?1")?;
        let mut rows = stmt.query(params![key])?;
        if let Some(row) = rows.next()? {
            let val: String = row.get(0)?;
            let verified_at: i64 = row.get(1)?;
            let ttl: i64 = row.get(2)?;
            if now.saturating_sub(verified_at) <= ttl {
                return Ok(Some(val));
            }
        }
        Ok(None)
    }

    fn load_fresh_facts(&self, now: i64) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value, verified_at, ttl_secs FROM host_facts ORDER BY key")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (k, v, verified_at, ttl) = r?;
            if now.saturating_sub(verified_at) <= ttl {
                out.push((k, v));
            }
        }
        Ok(out)
    }

    fn load_stale_facts(&self, now: i64) -> Result<Vec<(String, Option<String>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, verify_cmd, verified_at, ttl_secs FROM host_facts")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (k, vc, verified_at, ttl) = r?;
            if now.saturating_sub(verified_at) > ttl {
                out.push((k, vc));
            }
        }
        Ok(out)
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn probe_builtin_fact(key: &str) -> Option<String> {
    match key {
        "distro" => read_os_pretty_name(),
        "pkg_manager" => {
            for mgr in ["dnf5", "dnf", "pacman", "apt", "zypper", "apk"] {
                if Command::new("sh")
                    .arg("-c")
                    .arg(format!("command -v {mgr} >/dev/null 2>&1"))
                    .status()
                    .ok()
                    .is_some_and(|s| s.success())
                {
                    return Some(mgr.to_string());
                }
            }
            None
        }
        "python_version" => {
            let out = Command::new("python3").arg("--version").output().ok()?;
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            text.lines()
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }
        "systemd_version" => {
            let out = Command::new("systemd").arg("--version").output().ok()?;
            let text = String::from_utf8_lossy(&out.stdout);
            text.lines()
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|l| l.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
        }
        "desktop_session" => {
            let session = std::env::var("XDG_SESSION_TYPE").ok();
            let desk = std::env::var("XDG_CURRENT_DESKTOP").ok();
            match (session.as_deref(), desk.as_deref()) {
                (Some(s), Some(d)) if !s.is_empty() && !d.is_empty() => Some(format!("{s}/{d}")),
                (Some(s), _) if !s.is_empty() => Some(s.to_string()),
                (_, Some(d)) if !d.is_empty() => Some(d.to_string()),
                _ => None,
            }
        }
        "home_fs" => {
            let raw = fs::read_to_string("/proc/mounts").ok()?;
            let home = dirs::home_dir()?;
            let home_s = home.to_string_lossy();
            let mut best: Option<(usize, String)> = None;
            for line in raw.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() < 3 {
                    continue;
                }
                let mp = parts[1];
                let fstype = parts[2];
                let matches =
                    mp == "/" || home_s.as_ref() == mp || home_s.starts_with(&format!("{mp}/"));
                if matches && best.as_ref().is_none_or(|(len, _)| mp.len() > *len) {
                    best = Some((mp.len(), fstype.to_string()));
                }
            }
            best.map(|(_, t)| t)
        }
        _ => None,
    }
}

fn read_os_pretty_name() -> Option<String> {
    let raw = fs::read_to_string("/etc/os-release").ok()?;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
            return Some(rest.trim().trim_matches('"').to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_and_formats_host_profile() {
        let mut hm = HostMemory::open_in_memory().unwrap();
        hm.warm_and_load();
        let header = hm.format_compact_header();
        assert!(header.starts_with("host: "), "header={header}");
        assert!(hm.facts.iter().any(|(k, _)| k == "distro"));
        assert!(hm.facts.iter().any(|(k, _)| k == "home_fs"));
    }

    #[test]
    fn revalidates_stale_facts_via_verify_cmd() {
        let mut hm = HostMemory::open_in_memory().unwrap();
        hm.upsert_fact(
            "custom",
            "old",
            Some("echo fresh-val"),
            60,
            unix_now() - 3600,
        )
        .unwrap();
        hm.validate_stale_facts();
        let fresh = hm.facts.iter().find(|(k, _)| k == "custom").unwrap();
        assert_eq!(fresh.1, "fresh-val");
    }
}
