//! What a published update consists of, and why it is trusted.
//!
//! The server only stores this. It is signed when a release is published, and nothing in it is
//! read before the signature was verified with the key below.
use chrono::{DateTime, Utc};
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};

pub const METADATA_URL: &str = "https://thoptera.coim.uk/updates/latest.json";
/// The files are always fetched from here: metadata cannot send the app to another place.
pub const DOWNLOADS_URL: &str = "https://thoptera.coim.uk/downloads";
/// Its secret half is in the owner's vault and in the environment `updates` of the repository.
pub const PUBLIC_KEY: &str = include_str!("public.key");
pub const CHANNEL: &str = "preview";
pub const MAX_METADATA_BYTES: usize = 256 * 1024;
pub const MAX_ARTIFACT_BYTES: u64 = 1 << 30;
const SCHEMA: u32 = 1;

/// The text and its signature travel together, so a cache cannot pair an old one with a new one.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    manifest: String,
    signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub channel: String,
    pub version: Version,
    pub issued: DateTime<Utc>,
    pub expires: DateTime<Utc>,
    pub notes: String,
    pub artifacts: Vec<Artifact>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub platform: String,
    pub arch: String,
    pub kind: Kind,
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// The forms in which Thoptera is distributed. Each is updated in its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Dmg,
    Installer,
    Zip,
    TarGz,
    Deb,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Refused {
    #[error("The update information is damaged: {0}")]
    Malformed(String),
    #[error("The update information is not signed by the publisher of Thoptera")]
    Signature,
    #[error("The update information expired on {0}. Try again later")]
    Expired(String),
    #[error("The update information is older than what was seen before")]
    Replayed,
    #[error("The update information is for the channel \"{0}\"")]
    Channel(String),
}

impl Manifest {
    /// Verifies the signature first and reads the content only then.
    pub fn verified(
        answer: &[u8],
        key: &str,
        now: DateTime<Utc>,
        last_issued: Option<DateTime<Utc>>,
    ) -> Result<Self, Refused> {
        let malformed = |error: &dyn std::fmt::Display| Refused::Malformed(error.to_string());
        if answer.len() > MAX_METADATA_BYTES {
            return Err(Refused::Malformed("it is too large".into()));
        }
        let envelope: Envelope = serde_json::from_slice(answer).map_err(|e| malformed(&e))?;
        let key = PublicKey::decode(key).map_err(|_| Refused::Signature)?;
        let signature = Signature::decode(&envelope.signature).map_err(|_| Refused::Signature)?;
        key.verify(envelope.manifest.as_bytes(), &signature, false).map_err(|_| Refused::Signature)?;

        let manifest: Self = serde_json::from_str(&envelope.manifest).map_err(|e| malformed(&e))?;
        if manifest.schema != SCHEMA {
            return Err(Refused::Malformed(format!("its form {} is not known to this version", manifest.schema)));
        }
        if manifest.channel != CHANNEL {
            return Err(Refused::Channel(manifest.channel));
        }
        if manifest.expires <= now {
            return Err(Refused::Expired(manifest.expires.format("%Y-%m-%d").to_string()));
        }
        if last_issued.is_some_and(|last| manifest.issued < last) {
            return Err(Refused::Replayed);
        }
        for (ix, artifact) in manifest.artifacts.iter().enumerate() {
            artifact.check().map_err(Refused::Malformed)?;
            if manifest.artifacts[..ix].iter().any(|other| other.target() == artifact.target()) {
                return Err(Refused::Malformed(format!("{} is listed twice", artifact.name)));
            }
        }
        Ok(manifest)
    }

    /// Only a higher version is an update. A lower one is never installed.
    pub fn is_newer_than(&self, current: &Version) -> bool {
        self.version > *current
    }

    pub fn artifact(&self, platform: &str, arch: &str, kind: Kind) -> Option<&Artifact> {
        self.artifacts.iter().find(|a| a.target() == (platform, arch, kind))
    }

    pub fn url(&self, artifact: &Artifact) -> String {
        format!("{DOWNLOADS_URL}/v{}/{}", self.version, artifact.name)
    }
}

impl Artifact {
    fn target(&self) -> (&str, &str, Kind) {
        (&self.platform, &self.arch, self.kind)
    }

    fn check(&self) -> Result<(), String> {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
        if !self.name.starts_with("thoptera") || !self.name.chars().all(plain) || self.name.contains("..") {
            return Err(format!("the file name {:?}", self.name));
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(format!("the checksum of {}", self.name));
        }
        if self.size == 0 || self.size > MAX_ARTIFACT_BYTES {
            return Err(format!("the size of {}", self.name));
        }
        Ok(())
    }
}
