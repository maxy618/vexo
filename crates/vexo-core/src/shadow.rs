use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

const MAX_SHADOW_FILE_BYTES: u64 = 32 * 1024 * 1024;
const FICLONE: libc::c_ulong = 0x4004_9409;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    "build",
];

static SHADOW_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowStrategy {
    Reflink,
    OverlayFuse,
    CopyFallback,
}

impl ShadowStrategy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Reflink => "reflink-cow",
            Self::OverlayFuse => "fuse-overlayfs",
            Self::CopyFallback => "workspace-copy",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ShadowDelta {
    pub added: Vec<PathBuf>,
    pub modified: Vec<PathBuf>,
    pub deleted: Vec<PathBuf>,
    pub chmodded: Vec<(PathBuf, u32, u32)>,
}

impl ShadowDelta {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.modified.is_empty()
            && self.deleted.is_empty()
            && self.chmodded.is_empty()
    }

    pub fn format_summary(&self, strategy: ShadowStrategy) -> String {
        if self.is_empty() {
            return format!("Shadow [{}]: no file changes", strategy.label());
        }
        let mut parts = Vec::new();
        if !self.added.is_empty() {
            parts.push(format!("+{} added", self.added.len()));
        }
        if !self.modified.is_empty() {
            parts.push(format!("~{} modified", self.modified.len()));
        }
        if !self.deleted.is_empty() {
            parts.push(format!("-{} deleted", self.deleted.len()));
        }
        if !self.chmodded.is_empty() {
            parts.push(format!("m{} chmod", self.chmodded.len()));
        }
        let mut out = format!("Shadow [{}]: {}", strategy.label(), parts.join(", "));
        for p in self
            .added
            .iter()
            .chain(&self.modified)
            .chain(&self.deleted)
            .take(12)
        {
            out.push_str(&format!("\n  {}", p.display()));
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct ShadowCommitReport {
    pub added: usize,
    pub modified: usize,
    pub deleted: usize,
    pub chmodded: usize,
}

pub struct ShadowSession {
    origin: PathBuf,
    shadow_root: PathBuf,
    work_dir: PathBuf,
    upper_dir: Option<PathBuf>,
    strategy: ShadowStrategy,
    cleaned: bool,
}

impl ShadowSession {
    pub fn create(origin: &Path) -> Result<Self> {
        Self::create_with_strategy(origin, None)
    }

    pub fn create_with_strategy(origin: &Path, preferred: Option<ShadowStrategy>) -> Result<Self> {
        let origin_abs = fs::canonicalize(origin)
            .with_context(|| format!("cannot access workspace {}", origin.display()))?;
        if !origin_abs.is_dir() {
            bail!("workspace {} is not a directory", origin_abs.display());
        }

        if let Some(strat) = preferred {
            return match strat {
                ShadowStrategy::Reflink => {
                    if let Some(session) = try_create_reflink(&origin_abs) {
                        return Ok(session);
                    }
                    bail!("reflink CoW is unavailable on this filesystem");
                }
                ShadowStrategy::OverlayFuse => {
                    if let Some(session) = try_create_overlay_fuse(&origin_abs) {
                        return Ok(session);
                    }
                    bail!("fuse-overlayfs is unavailable on this host");
                }
                ShadowStrategy::CopyFallback => create_copy_fallback(&origin_abs),
            };
        }

        // Tier 1: Btrfs / XFS FICLONE reflink on same filesystem.
        if let Some(session) = try_create_reflink(&origin_abs) {
            return Ok(session);
        }
        // Tier 2: Rootless fuse-overlayfs on live workspace.
        if let Some(session) = try_create_overlay_fuse(&origin_abs) {
            return Ok(session);
        }
        // Tier 3: Universal fast workspace copy (ext4, tmpfs, containers).
        create_copy_fallback(&origin_abs)
    }

    pub fn strategy(&self) -> ShadowStrategy {
        self.strategy
    }

    pub fn origin(&self) -> &Path {
        &self.origin
    }

    pub fn work_dir(&self) -> &Path {
        &self.work_dir
    }

    pub fn compute_delta(&self) -> Result<ShadowDelta> {
        let orig = scan_files(&self.origin)?;
        let work = scan_files(&self.work_dir)?;
        let mut delta = ShadowDelta::default();

        for (rel, w_info) in &work {
            match orig.get(rel) {
                None => delta.added.push(rel.clone()),
                Some(o_info) => {
                    if o_info.sha256 != w_info.sha256 {
                        delta.modified.push(rel.clone());
                    } else if o_info.mode != w_info.mode {
                        delta.chmodded.push((rel.clone(), o_info.mode, w_info.mode));
                    }
                }
            }
        }
        for rel in orig.keys() {
            if !work.contains_key(rel) {
                delta.deleted.push(rel.clone());
            }
        }
        Ok(delta)
    }

    pub fn commit(&self) -> Result<ShadowCommitReport> {
        let delta = self.compute_delta()?;
        let report = ShadowCommitReport {
            added: delta.added.len(),
            modified: delta.modified.len(),
            deleted: delta.deleted.len(),
            chmodded: delta.chmodded.len(),
        };

        for rel in delta.added.iter().chain(&delta.modified) {
            let src = self.work_dir.join(rel);
            let dst = self.origin.join(rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            let bytes = fs::read(&src)?;
            let mode = fs::metadata(&src)?.permissions().mode() & 0o777;
            atomic_write(&dst, &bytes, mode)?;
        }

        for (rel, _old_mode, new_mode) in &delta.chmodded {
            let dst = self.origin.join(rel);
            if dst.exists() {
                fs::set_permissions(&dst, fs::Permissions::from_mode(*new_mode))?;
            }
        }

        for rel in &delta.deleted {
            let dst = self.origin.join(rel);
            if dst.exists() {
                fs::remove_file(&dst)?;
            }
        }

        Ok(report)
    }

    pub fn discard(mut self) -> Result<()> {
        self.cleanup_inner();
        Ok(())
    }

    fn cleanup_inner(&mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;
        if self.strategy == ShadowStrategy::OverlayFuse && self.upper_dir.is_some() {
            let _ = Command::new("fusermount3")
                .args(["-u", &self.work_dir.display().to_string()])
                .output();
            let _ = Command::new("fusermount")
                .args(["-u", &self.work_dir.display().to_string()])
                .output();
            let _ = Command::new("umount")
                .arg("-l")
                .arg(&self.work_dir)
                .output();
        }
        let _ = fs::remove_dir_all(&self.shadow_root);
    }
}

impl Drop for ShadowSession {
    fn drop(&mut self) {
        self.cleanup_inner();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    sha256: [u8; 32],
    mode: u32,
}

fn scan_files(root: &Path) -> Result<BTreeMap<PathBuf, FileFingerprint>> {
    let mut out = BTreeMap::new();
    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !should_skip_dir(e))
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.len() > MAX_SHADOW_FILE_BYTES {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        let Ok(bytes) = fs::read(entry.path()) else {
            continue;
        };
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let digest: [u8; 32] = hasher.finalize().into();
        out.insert(
            rel.to_path_buf(),
            FileFingerprint {
                sha256: digest,
                mode: meta.permissions().mode() & 0o777,
            },
        );
    }
    Ok(out)
}

fn should_skip_dir(entry: &walkdir::DirEntry) -> bool {
    if entry.depth() == 0 {
        return false;
    }
    if !entry.file_type().is_dir() {
        return false;
    }
    let name = entry.file_name().to_string_lossy();
    SKIP_DIRS.iter().any(|s| name == *s) || name.starts_with(".vexo-shadow-")
}

fn unique_seq() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    SHADOW_SEQ.fetch_add(1, Ordering::Relaxed) ^ nanos
}

fn try_create_reflink(origin: &Path) -> Option<ShadowSession> {
    let parent = origin.parent()?;
    let shadow_root = parent.join(format!(
        ".vexo-shadow-{}-{}",
        std::process::id(),
        unique_seq()
    ));
    if fs::create_dir(&shadow_root).is_err() {
        return None;
    }

    // Probe FICLONE on a tiny file inside sibling shadow_root (same FS as origin).
    let probe_src = origin.join(".vexo-shadow-probe");
    let probe_dst = shadow_root.join(".vexo-shadow-probe");
    let probe_ok = probe_clone_support(&probe_src, &probe_dst);
    let _ = fs::remove_file(&probe_dst);
    if !probe_ok {
        let _ = fs::remove_dir_all(&shadow_root);
        return None;
    }

    let cloned = clone_dir_reflink(origin, &shadow_root);
    if let Err(_e) = cloned {
        let _ = fs::remove_dir_all(&shadow_root);
        return None;
    }

    Some(ShadowSession {
        origin: origin.to_path_buf(),
        shadow_root: shadow_root.clone(),
        work_dir: shadow_root,
        upper_dir: None,
        strategy: ShadowStrategy::Reflink,
        cleaned: false,
    })
}

fn probe_clone_support(probe_src: &Path, probe_dst: &Path) -> bool {
    // Try cloning an existing file in origin, or create+clone a temp pair in parent.
    let (src_path, dst_path, created_src) = if probe_src.is_file() {
        (probe_src.to_path_buf(), probe_dst.to_path_buf(), false)
    } else {
        let tmp_src = probe_dst.with_extension("src");
        if fs::write(&tmp_src, b"x").is_err() {
            return false;
        }
        (tmp_src, probe_dst.to_path_buf(), true)
    };
    let ok = ficlone_file(&src_path, &dst_path).is_ok();
    if created_src {
        let _ = fs::remove_file(&src_path);
    }
    let _ = fs::remove_file(&dst_path);
    ok
}

fn ficlone_file(src: &Path, dst: &Path) -> Result<()> {
    let src_file = File::open(src)?;
    let dst_file = File::create(dst)?;
    // SAFETY: ioctl FICLONE takes two valid open file descriptors whose lifetimes span the call.
    let rc = unsafe { libc::ioctl(dst_file.as_raw_fd(), FICLONE as _, src_file.as_raw_fd()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error()).context("FICLONE failed")
    }
}

fn clone_dir_reflink(origin: &Path, dest_root: &Path) -> Result<()> {
    for entry in WalkDir::new(origin)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !should_skip_dir(e))
        .flatten()
    {
        let rel = entry.path().strip_prefix(origin)?;
        let target = dest_root.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let meta = entry.metadata()?;
        if meta.len() > MAX_SHADOW_FILE_BYTES {
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if ficlone_file(entry.path(), &target).is_err() {
            if meta.len() > 0 {
                fs::copy(entry.path(), &target)?;
            } else {
                File::create(&target)?;
            }
        }
        let _ = fs::set_permissions(
            &target,
            fs::Permissions::from_mode(meta.permissions().mode() & 0o777),
        );
    }
    Ok(())
}

fn try_create_overlay_fuse(origin: &Path) -> Option<ShadowSession> {
    let fuse = which_bin("fuse-overlayfs")?;
    let shadow_root = std::env::temp_dir().join(format!(
        "vexo-shadow-fuse-{}-{}",
        std::process::id(),
        unique_seq()
    ));
    let upper = shadow_root.join("upper");
    let work = shadow_root.join("work");
    let merged = shadow_root.join("merged");
    fs::create_dir_all(&upper).ok()?;
    fs::create_dir_all(&work).ok()?;
    fs::create_dir_all(&merged).ok()?;

    let opts = format!(
        "lowerdir={},upperdir={},workdir={}",
        origin.display(),
        upper.display(),
        work.display()
    );
    let status = Command::new(&fuse)
        .arg("-o")
        .arg(&opts)
        .arg(&merged)
        .status()
        .ok()?;
    if !status.success() {
        let _ = fs::remove_dir_all(&shadow_root);
        return None;
    }

    // Verify mount is readable before trusting it.
    if fs::read_dir(&merged).is_err() {
        let _ = Command::new("fusermount3")
            .args(["-u", &merged.display().to_string()])
            .output();
        let _ = Command::new("fusermount")
            .args(["-u", &merged.display().to_string()])
            .output();
        let _ = fs::remove_dir_all(&shadow_root);
        return None;
    }

    Some(ShadowSession {
        origin: origin.to_path_buf(),
        shadow_root,
        work_dir: merged,
        upper_dir: Some(upper),
        strategy: ShadowStrategy::OverlayFuse,
        cleaned: false,
    })
}

fn create_copy_fallback(origin: &Path) -> Result<ShadowSession> {
    let shadow_root = std::env::temp_dir().join(format!(
        "vexo-shadow-copy-{}-{}",
        std::process::id(),
        unique_seq()
    ));
    fs::create_dir_all(&shadow_root)?;

    let copy_res = (|| -> Result<()> {
        for entry in WalkDir::new(origin)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| !should_skip_dir(e))
            .flatten()
        {
            let rel = entry.path().strip_prefix(origin)?;
            let dst = shadow_root.join(rel);
            if entry.file_type().is_dir() {
                fs::create_dir_all(&dst)?;
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let meta = entry.metadata()?;
            if meta.len() > MAX_SHADOW_FILE_BYTES {
                continue;
            }
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &dst)?;
            let _ = fs::set_permissions(
                &dst,
                fs::Permissions::from_mode(meta.permissions().mode() & 0o777),
            );
        }
        Ok(())
    })();

    if let Err(err) = copy_res {
        let _ = fs::remove_dir_all(&shadow_root);
        return Err(err);
    }

    Ok(ShadowSession {
        origin: origin.to_path_buf(),
        shadow_root: shadow_root.clone(),
        work_dir: shadow_root,
        upper_dir: None,
        strategy: ShadowStrategy::CopyFallback,
        cleaned: false,
    })
}

fn which_bin(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".vexo-commit-{}-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("f"),
        unique_seq()
    ));
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_workspace(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vexo-shadow-test-{tag}-{}-{}",
            std::process::id(),
            unique_seq()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn shadow_isolates_edits_computes_exact_delta_and_commits() {
        let ws = tmp_workspace("commit");
        fs::write(ws.join("keep.txt"), "stay\n").unwrap();
        fs::write(ws.join("edit.txt"), "old\n").unwrap();
        fs::write(ws.join("drop.txt"), "gone\n").unwrap();
        fs::write(ws.join("mode.sh"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(ws.join("mode.sh"), fs::Permissions::from_mode(0o644)).unwrap();

        let session = ShadowSession::create(&ws).unwrap();
        let work = session.work_dir().to_path_buf();

        // Mutate only inside shadow work_dir.
        fs::write(work.join("edit.txt"), "new\n").unwrap();
        fs::write(work.join("added.txt"), "fresh\n").unwrap();
        fs::remove_file(work.join("drop.txt")).unwrap();
        fs::set_permissions(work.join("mode.sh"), fs::Permissions::from_mode(0o755)).unwrap();

        // Origin must remain untouched.
        assert_eq!(fs::read_to_string(ws.join("edit.txt")).unwrap(), "old\n");
        assert!(ws.join("drop.txt").exists());
        assert!(!ws.join("added.txt").exists());

        let delta = session.compute_delta().unwrap();
        assert_eq!(delta.added, vec![PathBuf::from("added.txt")]);
        assert_eq!(delta.modified, vec![PathBuf::from("edit.txt")]);
        assert_eq!(delta.deleted, vec![PathBuf::from("drop.txt")]);
        assert_eq!(
            delta.chmodded,
            vec![(PathBuf::from("mode.sh"), 0o644, 0o755)]
        );

        let report = session.commit().unwrap();
        assert_eq!(report.added, 1);
        assert_eq!(report.modified, 1);
        assert_eq!(report.deleted, 1);
        assert_eq!(report.chmodded, 1);

        // Origin now matches shadow state.
        assert_eq!(fs::read_to_string(ws.join("edit.txt")).unwrap(), "new\n");
        assert_eq!(fs::read_to_string(ws.join("added.txt")).unwrap(), "fresh\n");
        assert!(!ws.join("drop.txt").exists());
        assert_eq!(
            fs::metadata(ws.join("mode.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert_eq!(fs::read_to_string(ws.join("keep.txt")).unwrap(), "stay\n");

        session.discard().unwrap();
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn shadow_discard_leaves_origin_untouched() {
        let ws = tmp_workspace("discard");
        fs::write(ws.join("a.txt"), "original\n").unwrap();

        let session =
            ShadowSession::create_with_strategy(&ws, Some(ShadowStrategy::CopyFallback)).unwrap();
        assert_eq!(session.strategy(), ShadowStrategy::CopyFallback);
        let work = session.work_dir().to_path_buf();
        let shadow_root = work.clone();
        fs::write(work.join("a.txt"), "changed\n").unwrap();

        session.discard().unwrap();
        assert!(!shadow_root.exists());
        assert_eq!(fs::read_to_string(ws.join("a.txt")).unwrap(), "original\n");
        let _ = fs::remove_dir_all(&ws);
    }
}
