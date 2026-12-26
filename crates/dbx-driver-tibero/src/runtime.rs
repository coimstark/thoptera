use serde::{Deserialize, Serialize};
use std::path::Path;

/// What to do where the vendor has no client library for this computer.
pub const EXTERNAL_DRIVER_GUIDANCE: &str = "Install the Tibero client for this computer and set `Native Lib Dir`, \
     or run the external Tibero driver on a Linux x86_64 computer that has the client.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TiberoRuntimeState {
    Ready,
    MissingNativeLibrary,
    InvalidEnvironment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TiberoRuntimeStatus {
    pub state: TiberoRuntimeState,
    pub platform: String,
    pub native_library: Option<String>,
    pub dsn_file: Option<String>,
    pub summary: String,
    pub guidance: String,
}

impl TiberoRuntimeStatus {
    pub fn is_ready(&self) -> bool {
        self.state == TiberoRuntimeState::Ready
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Looks for the vendor client and the DSN file without loading anything.
pub fn detect_runtime_status(
    config_native_lib_dir: Option<&str>,
    config_dsn_file: Option<&str>,
) -> TiberoRuntimeStatus {
    let dsn_file = non_empty(config_dsn_file).map(str::to_string).or_else(crate::dsn::inherited_dsn_file);
    let library =
        match (non_empty(config_native_lib_dir), tibero::client::loaded().and_then(|client| client.directory())) {
            (None, Some(directory)) => tibero::client::locate(Some(directory)),
            (directory, _) => tibero::client::locate(directory.map(Path::new)),
        };
    let missing_dsn = dsn_file.clone().filter(|file| !Path::new(file).is_file());
    let (state, summary, guidance) = match (&library, missing_dsn) {
        (Err(error), _) => {
            (TiberoRuntimeState::MissingNativeLibrary, format!("{error}."), EXTERNAL_DRIVER_GUIDANCE.to_string())
        }
        (Ok(_), Some(file)) => (
            TiberoRuntimeState::InvalidEnvironment,
            format!("The Tibero DSN file does not exist: {file}."),
            "Choose an existing tbdsn.tbr file, or leave the field empty to connect with host, port and database."
                .to_string(),
        ),
        (Ok(library), None) => {
            (TiberoRuntimeState::Ready, format!("Tibero client library: {}.", library.display()), String::new())
        }
    };
    TiberoRuntimeStatus {
        state,
        platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        native_library: library.ok().map(|path| path.display().to_string()),
        dsn_file,
        summary,
        guidance,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_names_what_is_missing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_str();
        let missing = detect_runtime_status(path, None);
        assert_eq!(missing.state, TiberoRuntimeState::MissingNativeLibrary);
        assert!(missing.summary.contains(path.unwrap()), "{}", missing.summary);

        // Only its presence is looked at here; the SDK checks the file when it loads it.
        for name in ["libtbcli.so", "libtbcli.dylib", "libtbcli.dll", "tbcli.dll"] {
            std::fs::write(directory.path().join(name), b"").unwrap();
        }
        assert_eq!(
            detect_runtime_status(path, Some("/no/such/tbdsn.tbr")).state,
            TiberoRuntimeState::InvalidEnvironment
        );
        let dsn = tempfile::NamedTempFile::new().unwrap();
        assert!(detect_runtime_status(path, dsn.path().to_str()).is_ready());
    }
}
