//! Finds, downloads and installs new versions of Thoptera. The interface is in
//! `workspace/updates.rs`; how a release is announced is in `docs/packaging.md`.
pub mod install;
pub mod manifest;

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use dbx_platform::resumable_download::{ResumableDownloadConfig, ResumableDownloadError, resumable_download_bytes};
use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use install::{Installation, Workplace, check_space, free_space, verify_file};
use manifest::{Artifact, MAX_METADATA_BYTES, METADATA_URL, Manifest, PUBLIC_KEY};

const PATIENCE: Duration = Duration::from_secs(20);
const STALLED: Duration = Duration::from_secs(45);
const PART: u64 = 8 << 20;
const PARTS_AT_ONCE: usize = 3;

pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo checks the version")
}

/// The choices of the user. Part of the profile.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UpdatePreferences {
    pub automatic: bool,
    pub skipped: Option<String>,
}

impl Default for UpdatePreferences {
    fn default() -> Self {
        Self { automatic: true, skipped: None }
    }
}

/// What was seen last, so that older information is recognised.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Seen {
    issued: Option<DateTime<Utc>>,
}

/// Where updates come from. The tests have a server and a key of their own.
#[derive(Clone, Debug)]
pub struct Source {
    pub metadata_url: String,
    pub downloads_url: Option<String>,
    pub key: String,
}

impl Default for Source {
    fn default() -> Self {
        Self { metadata_url: METADATA_URL.into(), downloads_url: None, key: PUBLIC_KEY.into() }
    }
}

/// A newer version. `package` is missing when none was published for this kind of installation,
/// or when this copy cannot replace itself; `why` then says so.
#[derive(Clone, Debug)]
pub struct Offer {
    pub manifest: Manifest,
    pub package: Option<(Installation, Artifact)>,
    pub why: Option<String>,
}

pub fn client() -> Result<reqwest::Client, String> {
    let mut client = reqwest::Client::builder()
        .user_agent(concat!("Thoptera/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(PATIENCE)
        .redirect(reqwest::redirect::Policy::none());
    if let Some(proxy) = dbx_platform::proxy::system_proxy_url() {
        client = client.proxy(reqwest::Proxy::all(proxy).map_err(|e| e.to_string())?);
    }
    client.build().map_err(|e| e.to_string())
}

/// Asks for the newest version. `None`: this is the newest.
pub async fn check(
    client: &reqwest::Client,
    source: &Source,
    work: &Workplace,
    current: &Version,
    installation: Result<Installation, String>,
) -> Result<Option<Offer>, String> {
    let unreachable = |e: reqwest::Error| format!("The update server could not be reached: {}", e.without_url());
    let mut answer = client.get(&source.metadata_url).timeout(PATIENCE).send().await.map_err(unreachable)?;
    if !answer.status().is_success() {
        return Err(format!("The update server answered {}.", answer.status()));
    }
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(unreachable)? {
        body.extend_from_slice(&part);
        if body.len() > MAX_METADATA_BYTES {
            break; // `verified` refuses it.
        }
    }
    let memory = work.dir.join("seen.json");
    let seen: Seen =
        std::fs::read(&memory).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
    let manifest = Manifest::verified(&body, &source.key, Utc::now(), seen.issued).map_err(|e| format!("{e}."))?;
    let text = serde_json::to_vec(&Seen { issued: Some(manifest.issued) }).expect("a date is plain data");
    std::fs::write(&memory, text).map_err(|e| format!("{}: {e}", memory.display()))?;
    if !manifest.is_newer_than(current) {
        return Ok(None);
    }
    let platform = std::env::consts::OS;
    let (package, why) = match installation {
        Err(why) => (None, Some(why)),
        Ok(installation) => match manifest.artifact(platform, std::env::consts::ARCH, installation.kind) {
            Some(artifact) => (Some((installation, artifact.clone())), None),
            None => (None, Some("The package for this computer is not available yet.".to_string())),
        },
    };
    Ok(Some(Offer { manifest, package, why }))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stopped {
    Cancelled,
    Failed(String),
}

/// Fetches and verifies the package. What a stopped download left is used by the next one.
pub async fn download(
    client: &reqwest::Client,
    source: &Source,
    work: &Workplace,
    offer: &Offer,
    cancel: watch::Receiver<bool>,
    mut progress: impl FnMut(u64) + Send,
) -> Result<PathBuf, Stopped> {
    let failed = |e: String| Stopped::Failed(e);
    let (installation, artifact) = offer.package.as_ref().ok_or_else(|| failed("No package is available.".into()))?;
    let folder = work.downloads();
    std::fs::create_dir_all(&folder).map_err(|e| failed(e.to_string()))?;
    let package = folder.join(&artifact.name);
    if verify_file(&package, artifact).is_ok() {
        progress(artifact.size);
        return Ok(package);
    }
    for place in [&*folder, &*installation.root] {
        check_space(free_space(place).map_err(|e| failed(e.to_string()))?, artifact).map_err(failed)?;
    }
    let url = match &source.downloads_url {
        Some(base) => format!("{base}/{}", artifact.name),
        None => offer.manifest.url(artifact),
    };
    let config = ResumableDownloadConfig {
        url: &url,
        label: &artifact.name,
        max_bytes: artifact.size,
        resume_dir: &folder.join("parts"),
        resume_key: &artifact.sha256,
        chunk_size: PART,
        parallelism: PARTS_AT_ONCE,
        stall_timeout: STALLED,
    };
    let bytes =
        resumable_download_bytes(client, config, cancel, |done, _| progress(done)).await.map_err(|e| match e {
            ResumableDownloadError::Canceled => Stopped::Cancelled,
            other => failed(format!("The download stopped: {other}")),
        })?;
    let written = tokio::task::spawn_blocking({
        let (package, artifact) = (package.clone(), artifact.clone());
        move || {
            std::fs::write(&package, bytes).map_err(|e| e.to_string())?;
            verify_file(&package, &artifact).inspect_err(|_| drop(std::fs::remove_file(&package)))
        }
    });
    written.await.map_err(|e| failed(e.to_string()))?.map_err(failed)?;
    Ok(package)
}

/// The workplace of the running program, and what kind of installation it is.
pub fn this_installation() -> Result<(Workplace, Result<Installation, String>), String> {
    let program = std::env::current_exe().and_then(std::fs::canonicalize).map_err(|e| e.to_string())?;
    let caches = match std::env::var_os("THOPTERA_CACHE_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => dirs::cache_dir().ok_or("This account has no folder for caches.")?,
    };
    let work = Workplace::for_installation(Path::new(&caches), &program).map_err(|e| e.to_string())?;
    Ok((work, Installation::detect(&program).map_err(str::to_string)))
}

#[cfg(test)]
mod tests;
