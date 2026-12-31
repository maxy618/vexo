//! Deterministic, pure-Rust command and code guard.
//!
//! No models, no network, no shell execution and no training are involved.
//! The guard parses shell syntax, statically folds common obfuscations, walks
//! command semantics with path/context awareness, and returns Allow, Confirm
//! or Block.

pub mod analyze;
pub mod code;
pub mod parser;
pub mod policy;

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Verdict {
    #[default]
    Allow,
    Confirm,
    Block,
}

#[derive(Debug, Clone)]
pub struct GuardReason {
    pub code: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct Decision {
    pub verdict: Verdict,
    pub reasons: Vec<GuardReason>,
}

impl Decision {
    pub fn allow() -> Self {
        Self {
            verdict: Verdict::Allow,
            reasons: Vec::new(),
        }
    }

    pub fn new(verdict: Verdict, code: &'static str, detail: impl Into<String>) -> Self {
        let mut d = Self {
            verdict: Verdict::Allow,
            reasons: Vec::new(),
        };
        d.bump(verdict, code, detail);
        d
    }

    pub fn bump(&mut self, verdict: Verdict, code: &'static str, detail: impl Into<String>) {
        if verdict > self.verdict {
            self.verdict = verdict;
        }
        if self.reasons.len() < 16 {
            self.reasons.push(GuardReason {
                code,
                detail: detail.into(),
            });
        }
    }

    pub fn merge(&mut self, other: &Decision) {
        if other.verdict > self.verdict {
            self.verdict = other.verdict;
        }
        for r in &other.reasons {
            if self.reasons.len() >= 16 {
                break;
            }
            self.reasons.push(r.clone());
        }
    }

    pub fn score(&self) -> u8 {
        match self.verdict {
            Verdict::Allow => 0,
            Verdict::Confirm => 50,
            Verdict::Block => 100,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GuardContext {
    pub cwd: PathBuf,
    pub home: PathBuf,
}

impl GuardContext {
    pub fn new(cwd: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            home: home.into(),
        }
    }

    pub fn from_env() -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/home/user"));
        Self { cwd, home }
    }

    pub fn with_cwd(&self, cwd: Option<&Path>) -> Self {
        Self {
            cwd: cwd
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.cwd.clone()),
            home: self.home.clone(),
        }
    }
}

pub fn classify_command(command: &str, ctx: &GuardContext) -> Decision {
    analyze::classify_command(command, ctx)
}

pub fn classify_code(language: &str, code: &str, ctx: &GuardContext) -> Decision {
    let lang = language.trim().to_ascii_lowercase();
    match lang.as_str() {
        "bash" | "sh" | "shell" => analyze::classify_command(code, ctx),
        _ => code::classify_source(&lang, code, ctx),
    }
}
