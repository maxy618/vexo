use std::fs;
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vexo_protocol::UpdateInfo;

use crate::terminal_ctx::cache_dir;

pub const GITHUB_REPO: &str = "maxy618/vexo";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CACHE_TTL_SECS: u64 = 4 * 60 * 60;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateState {
    pub last_checked_unix: u64,
    pub latest_version: Option<String>,
    pub release_url: Option<String>,
    pub asset_url: Option<String>,
    pub checksums_url: Option<String>,
}

pub fn target_triple() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64-unknown-linux-gnu"
    } else {
        "x86_64-unknown-linux-gnu"
    }
}

pub fn state_path() -> PathBuf {
    cache_dir().join("update.json")
}

pub fn load_state() -> UpdateState {
    fs::read_to_string(state_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_state(state: &UpdateState) -> Result<()> {
    let path = state_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(state)?;
    fs::write(&path, json).context("failed to write update state")?;
    Ok(())
}

pub fn session_skip_path() -> PathBuf {
    let ppid = unsafe { libc::getppid() };
    cache_dir().join(format!("skip_session_{ppid}"))
}

pub fn skip_this_session() -> Result<()> {
    let path = session_skip_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, b"1")?;
    Ok(())
}

pub fn is_skipped_this_session() -> bool {
    session_skip_path().exists()
}

pub fn is_newer(current: &str, latest: &str) -> bool {
    let clean_latest = latest.trim_start_matches('v');
    let Ok(cur) = semver::Version::parse(current.trim_start_matches('v')) else {
        return false;
    };
    let Ok(lat) = semver::Version::parse(clean_latest) else {
        return false;
    };
    lat > cur
}

pub fn should_prompt() -> bool {
    !is_skipped_this_session()
}

pub fn build_update_info_from_state(state: &UpdateState) -> Option<UpdateInfo> {
    let latest = state.latest_version.as_deref()?;
    if !is_newer(CURRENT_VERSION, latest) {
        return None;
    }
    Some(UpdateInfo {
        current: CURRENT_VERSION.to_string(),
        latest: latest.trim_start_matches('v').to_string(),
        release_url: state.release_url.clone().unwrap_or_default(),
        asset_url: state.asset_url.clone(),
        checksums_url: state.checksums_url.clone(),
    })
}

pub async fn check_for_update(force: bool) -> Result<Option<UpdateInfo>> {
    let mut state = load_state();
    let now = unix_now();

    if !force
        && state.last_checked_unix > 0
        && now.saturating_sub(state.last_checked_unix) < CACHE_TTL_SECS
    {
        return Ok(build_update_info_from_state(&state));
    }

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(4))
        .user_agent(format!("vexo/{CURRENT_VERSION}"))
        .build()?;

    let endpoint = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let resp = client
        .get(&endpoint)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("failed to contact GitHub releases API")?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(anyhow!(
            "GitHub releases API returned {}",
            resp.status().as_u16()
        ));
    }

    let payload: serde_json::Value = resp.json().await?;
    let tag = payload
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim_start_matches('v')
        .to_string();
    let release_url = payload
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();

    let asset_name = format!("vexo-v{tag}-{}.tar.gz", target_triple());
    let mut asset_url = None;
    let mut checksums_url = None;
    if let Some(assets) = payload.get("assets").and_then(serde_json::Value::as_array) {
        for asset in assets {
            let name = asset
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let url = asset
                .get("browser_download_url")
                .and_then(serde_json::Value::as_str)
                .map(ToString::to_string);
            if name == asset_name {
                asset_url = url;
            } else if name == "SHA256SUMS.txt" {
                checksums_url = url;
            }
        }
    }

    state.last_checked_unix = now;
    state.latest_version = Some(tag);
    state.release_url = Some(release_url);
    state.asset_url = asset_url;
    state.checksums_url = checksums_url;
    let _ = save_state(&state);

    Ok(build_update_info_from_state(&state))
}

pub fn parse_checksums(text: &str, file_name: &str) -> Option<String> {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?;
        if name.trim_start_matches('*') == file_name {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<()> {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual.eq_ignore_ascii_case(expected_hex.trim()) {
        Ok(())
    } else {
        Err(anyhow!(
            "checksum mismatch: expected {expected_hex}, got {actual}"
        ))
    }
}

pub fn extract_vexo_binary(tarball: &[u8]) -> Result<Vec<u8>> {
    let decoder = flate2::read::GzDecoder::new(Cursor::new(tarball));
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.to_path_buf();
        if path.file_name().and_then(|n| n.to_str()) == Some("vexo") {
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut buf)?;
            return Ok(buf);
        }
    }
    Err(anyhow!("vexo binary not found in release archive"))
}

pub async fn install_update(info: &UpdateInfo) -> Result<String> {
    let asset_url = info
        .asset_url
        .as_deref()
        .context("no release archive available for this platform")?;
    let checksums_url = info
        .checksums_url
        .as_deref()
        .context("no SHA256SUMS.txt available in release")?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(60))
        .user_agent(format!("vexo/{CURRENT_VERSION}"))
        .build()?;

    let checksums_resp = client.get(checksums_url).send().await?;
    if !checksums_resp.status().is_success() {
        anyhow::bail!("failed to download checksums ({})", checksums_resp.status());
    }
    let checksums_text = checksums_resp.text().await?;
    let file_name = asset_url.rsplit('/').next().unwrap_or("");
    let expected = parse_checksums(&checksums_text, file_name)
        .with_context(|| format!("checksum entry missing for {file_name}"))?;

    let archive_resp = client.get(asset_url).send().await?;
    if !archive_resp.status().is_success() {
        anyhow::bail!(
            "failed to download release archive ({})",
            archive_resp.status()
        );
    }
    let archive_bytes = archive_resp.bytes().await?;
    verify_sha256(&archive_bytes, &expected)?;

    let binary = extract_vexo_binary(&archive_bytes)?;
    replace_current_binary(&binary)?;
    Ok(info.latest.clone())
}

fn replace_current_binary(binary: &[u8]) -> Result<()> {
    let current_exe = std::env::current_exe().context("cannot locate current executable")?;
    let target = fs::canonicalize(&current_exe).unwrap_or(current_exe);
    replace_binary_at(&target, binary)
}

fn replace_binary_at(target: &Path, binary: &[u8]) -> Result<()> {
    let parent = target
        .parent()
        .context("target binary has no parent directory")?;
    let tmp = parent.join(format!(".vexo-update-{}", std::process::id()));
    fs::write(&tmp, binary).with_context(|| format!("failed to write {}", tmp.display()))?;
    let mut perms = fs::metadata(&tmp)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&tmp, perms)?;
    fs::rename(&tmp, target).with_context(|| format!("failed to replace {}", target.display()))?;
    Ok(())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_correctly() {
        assert!(is_newer("0.0.1", "0.0.2"));
        assert!(is_newer("0.0.1", "v0.1.0"));
        assert!(!is_newer("0.0.2", "0.0.2"));
        assert!(!is_newer("0.1.0", "0.0.9"));
    }

    #[test]
    fn parses_sha256_sums_for_target_asset() {
        let text = "\
aaaa1111  vexo-v0.0.2-x86_64-unknown-linux-gnu.tar.gz
bbbb2222  vexo-v0.0.2-aarch64-unknown-linux-gnu.tar.gz
";
        assert_eq!(
            parse_checksums(text, "vexo-v0.0.2-aarch64-unknown-linux-gnu.tar.gz"),
            Some("bbbb2222".to_string())
        );
        assert_eq!(parse_checksums(text, "missing.tar.gz"), None);
    }

    #[test]
    fn verifies_sha256_and_rejects_mismatch() {
        let data = b"hello vexo";
        let mut hasher = Sha256::new();
        hasher.update(data);
        let hex: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert!(verify_sha256(data, &hex).is_ok());
        assert!(verify_sha256(data, "0000").is_err());
    }

    #[test]
    fn session_skip_controls_prompting() {
        let path = session_skip_path();
        let _ = fs::remove_file(&path);
        assert!(should_prompt());
        skip_this_session().unwrap();
        assert!(!should_prompt());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn build_update_info_filters_older_versions() {
        let mut state = UpdateState {
            latest_version: Some(CURRENT_VERSION.to_string()),
            ..Default::default()
        };
        assert!(build_update_info_from_state(&state).is_none());
        state.latest_version = Some("99.0.0".to_string());
        let info = build_update_info_from_state(&state).unwrap();
        assert_eq!(info.latest, "99.0.0");
    }
}
