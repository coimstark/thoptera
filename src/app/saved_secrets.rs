//! Saved connections and their secrets.
//!
//! The secrets are encrypted in the profile, and their key is in the credential store of the
//! system, which may ask the user before it hands the key out. Connections are therefore listed
//! without secrets. [`completed`] adds them when a connection is really used.

use std::sync::Arc;

use dbx_core::connection::AppState;
use dbx_core::models::connection::{ConnectionConfig, TransportLayerConfig};
use dbx_core::persistence::secret_access::{MASTER_PASSWORD_REQUIRED, SECRET_ACCESS_DECLINED};
use dbx_types::database_manifest;

/// Marks a listed connection that has saved secrets. The value is the id they are saved under,
/// which a duplicated connection keeps. It exists in memory only.
const SEALED: &str = "\0thoptera-sealed";

/// Loads the saved connections into the engine and returns them for display.
pub async fn load_connections(state: Arc<AppState>) -> Result<Vec<ConnectionConfig>, String> {
    let listed = state.storage.load_connections_without_secrets().await?;
    state.replace_configs_sealed(listed.iter().map(|(c, sealed)| (c.clone().canonicalized(), *sealed)).collect()).await;
    Ok(listed.into_iter().map(marked).collect())
}

pub(super) async fn list_connections(state: &AppState) -> Result<Vec<ConnectionConfig>, String> {
    Ok(state.storage.load_connections_without_secrets().await?.into_iter().map(marked).collect())
}

fn marked((config, sealed): (ConnectionConfig, bool)) -> ConnectionConfig {
    let mut config = config.canonicalized();
    if sealed {
        config.connection_secrets.insert(SEALED.into(), config.id.clone());
    }
    config
}

/// The engine reports trouble with the key as a code. This is what the user reads instead.
pub fn secret_error(error: String) -> String {
    let code = error.split(':').next().unwrap_or_default();
    match code {
        SECRET_ACCESS_DECLINED => "Access to the saved password was not allowed. Try again to be asked again.",
        MASTER_PASSWORD_REQUIRED => "This profile is protected by a master password, which must be entered first.",
        "KEYRING_ACCESS_FAILED" => {
            "The system did not hand out the key of the saved passwords. Try again and allow it, or set a master \
             password in Preferences."
        }
        "KEY_PROVIDER_UNAVAILABLE" | "KEY_FILE_UNAVAILABLE" => {
            "The key of the saved passwords was not found on this computer. The saved data was not changed."
        }
        "SECRET_KEY_MISMATCH" | "SECRET_KEY_INVALID" | "SECRET_RECORD_UNREADABLE" => {
            "The key found on this computer does not open the saved passwords. The saved data was not changed."
        }
        _ => return error,
    }
    .into()
}

/// Whether [`completed`] would add anything to `config`.
pub fn is_sealed(config: &ConnectionConfig) -> bool {
    config.connection_secrets.contains_key(SEALED)
}

/// `config` with its secrets: the saved ones, and those the user typed earlier in this session.
/// This may ask the user for access, and fails if it is refused.
pub async fn completed(state: &AppState, mut config: ConnectionConfig) -> Result<ConnectionConfig, String> {
    let typed = std::mem::take(&mut config.password);
    if let Some(saved_id) = config.connection_secrets.remove(SEALED) {
        let saved = state
            .storage
            .load_connection(&saved_id)
            .await
            .map_err(secret_error)?
            .ok_or("The saved connection no longer exists.")?;
        config = ConnectionConfig { id: config.id, name: config.name, ..saved };
    }
    if !config.save_password
        && let Some(live) = state.configs.read().await.get(&config.id)
        && storable_connection(live) == storable_connection(&config)
    {
        config = live.clone();
    }
    if !typed.is_empty() {
        config.connection_string = config.connection_string.map(|url| with_url_password(&url, &typed));
        config.password = typed;
    }
    Ok(config)
}

pub async fn save_connection(state: Arc<AppState>, config: ConnectionConfig) -> Result<Vec<ConnectionConfig>, String> {
    if let Some(saved_id) = config.connection_secrets.get(SEALED) {
        // `completed` takes everything but the id and the name from the saved connection.
        let listed = list_connections(&state).await?.into_iter().find(|listed| &listed.id == saved_id);
        let copy = listed.map(|l| ConnectionConfig { id: config.id.clone(), name: config.name.clone(), ..l });
        if copy.as_ref() != Some(&config) {
            return Err("The changes were not saved, because the connection has a saved password that was not read. \
                        Open its properties again and repeat them."
                .into());
        }
    }
    let config = completed(&state, config).await?;
    state.storage.save_connections(&[storable_connection(&config)]).await.map_err(secret_error)?;
    let id = config.id.clone();
    let replaced = state.configs.read().await.contains_key(&id);
    state.insert_open_config(config).await;
    if replaced {
        // Open pools still point at the previous host, database and credentials.
        // The next operation must reconnect with the settings that were just saved.
        state.remove_connection_pools_checked(&id).await?;
    }
    list_connections(&state).await
}

pub async fn delete_connection(state: Arc<AppState>, id: String) -> Result<Vec<ConnectionConfig>, String> {
    let _ = state.remove_connection_pools_checked(&id).await;
    state.storage.delete_connections(std::slice::from_ref(&id)).await?;
    state.configs.write().await.remove(&id);
    list_connections(&state).await
}

/// What may be written to disk. Turning "Save password" off covers every secret of the
/// connection, those of tunnels and proxies too: a stored one would defeat the choice.
pub fn storable_connection(config: &ConnectionConfig) -> ConnectionConfig {
    let mut stored = config.clone();
    if stored.save_password {
        return stored;
    }
    stored.password.clear();
    stored.redis_sentinel_password.clear();
    stored.connection_secrets.clear();
    stored.connection_string = stored.connection_string.as_deref().map(without_url_password);
    for layer in &mut stored.transport_layers {
        match layer {
            TransportLayerConfig::Ssh(ssh) => {
                ssh.password.clear();
                ssh.key_passphrase.clear();
            }
            TransportLayerConfig::Proxy(proxy) => proxy.password.clear(),
            TransportLayerConfig::HttpTunnel(tunnel) => tunnel.token.clear(),
        }
    }
    if let Some(external) = &mut stored.external_config {
        // Where DBX's message queue, Nacos, Cassandra and Salesforce settings hold credentials.
        const PLACES: [&str; 5] = ["auth", "managementAuth", "rnacosConsoleAuth", "tokenSigning", "tls"];
        const SECRETS: [&str; 8] = [
            "password",
            "token",
            "value",
            "clientSecret",
            "refreshToken",
            "key",
            "truststore_password",
            "keystore_password",
        ];
        for place in PLACES {
            for name in SECRETS {
                if let Some(secret) = external.get_mut(place).and_then(|settings| settings.get_mut(name))
                    && secret.is_string()
                {
                    *secret = "".into();
                }
            }
        }
    }
    stored
}

/// Whether the user must type the password before this connection can be opened.
pub fn needs_password(config: &ConnectionConfig) -> bool {
    let local_file = database_manifest::entry(&config.db_type).is_some_and(|e| e.local_file);
    !config.save_password && !local_file && config.password.is_empty() && !config.username.trim().is_empty()
}

/// Splits `scheme://user:password@rest` around the user information.
fn user_info(url: &str) -> Option<(&str, &str, &str)> {
    let start = url.find("://")? + 3;
    let authority = url[start..].find(['/', '?', '#']).map_or(url.len(), |end| start + end);
    // A password may contain an unescaped `@`; the host cannot.
    let end = start + url[start..authority].rfind('@')?;
    Some((&url[..start], &url[start..end], &url[end..]))
}

fn without_url_password(url: &str) -> String {
    match user_info(url) {
        Some((scheme, info, rest)) => format!("{scheme}{}{rest}", info.split(':').next().unwrap_or_default()),
        None => url.to_string(),
    }
}

fn with_url_password(url: &str, password: &str) -> String {
    match user_info(url) {
        Some((scheme, user, rest)) if !user.is_empty() && !user.contains(':') => {
            format!("{scheme}{user}:{}{rest}", percent_encoded(password))
        }
        _ => url.to_string(),
    }
}

fn percent_encoded(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte);
    text.bytes().map(|b| if plain(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::default_connection_config;
    use dbx_core::models::connection::DatabaseType;
    use dbx_core::persistence::secret_access::SecretAccessRequest;
    use dbx_core::persistence::storage::Storage;

    #[test]
    fn a_password_in_a_url_is_taken_out_and_put_back() {
        for (full, bare) in [
            ("mongodb://u:p%40ss@h1:1,h2:2/db?x=1", "mongodb://u@h1:1,h2:2/db?x=1"),
            ("redis://:p%40ss@h", "redis://@h"),
            ("mongodb://h/db?mail=a@b", "mongodb://h/db?mail=a@b"),
        ] {
            assert_eq!(without_url_password(full), bare);
        }
        assert_eq!(without_url_password("mongodb://u:p@ss@h/db"), "mongodb://u@h/db");
        assert_eq!(with_url_password("mongodb://u@h1:1,h2:2/db", "p@ss"), "mongodb://u:p%40ss@h1:1,h2:2/db");
        assert_eq!(with_url_password("mongodb://h/db", "p"), "mongodb://h/db");
    }

    #[test]
    fn nothing_secret_is_stored_when_saving_passwords_is_off() {
        let mut config = default_connection_config(DatabaseType::Redis, "Example");
        config.password = "SECRET".into();
        config.redis_sentinel_password = "SECRET".into();
        config.connection_string = Some("redis://u:SECRET@h".into());
        config.connection_secrets.insert("token".into(), "SECRET".into());
        config.external_config = Some(serde_json::json!({
            "auth": {"kind": "basic", "username": "u", "password": "SECRET"}, "tls": {"keystore_password": "SECRET"}
        }));
        assert_eq!(storable_connection(&config), config);
        config.save_password = false;
        let stored = storable_connection(&config);
        assert!(!format!("{stored:?}").contains("SECRET"));
        assert!(!serde_json::to_string(&stored).expect("json").contains("SECRET"));
        assert_eq!(stored.external_config.expect("settings")["auth"]["username"], "u");
    }

    /// Restart, list, connect, edit, duplicate: the saved password must survive all of it, and
    /// only using it may ask.
    #[tokio::test]
    async fn saved_passwords_are_read_when_they_are_used_and_never_lost() {
        let dir = tempfile::tempdir().expect("temp dir");
        let open = async || {
            let storage = Storage::open_unmigrated(&dir.path().join("dbx.db")).await.expect("storage");
            Arc::new(AppState::new_with_plugin_dir(storage, dir.path().join("plugins")))
        };
        let mut config = default_connection_config(DatabaseType::Postgres, "Example");
        config.username = "u".into();
        config.password = "saved".into();
        let first = open().await;
        // A profile with its own key, so that the test does not touch the system's key store.
        first.storage.set_master_password("correct horse").await.expect("master password");
        save_connection(first, config.clone()).await.expect("save");

        let state = open().await;
        let (tx, mut questions) = tokio::sync::mpsc::channel::<SecretAccessRequest>(1);
        state.storage.install_secret_access_gateway(tx);
        let listed = load_connections(state.clone()).await.expect("list").remove(0);
        assert!(is_sealed(&listed) && listed.password.is_empty());
        assert!(questions.try_recv().is_err(), "listing must not ask");

        let refused = tokio::join!(completed(&state, listed.clone()), async {
            drop(questions.recv().await.expect("a question"));
        });
        assert_eq!(refused.0.expect_err("refused"), secret_error(SECRET_ACCESS_DECLINED.into()));

        let mut copy = ConnectionConfig { id: "copy".into(), name: "Copy".into(), ..listed.clone() };
        let (saved, ()) = tokio::join!(save_connection(state.clone(), copy.clone()), async {
            let request = questions.recv().await.expect("a question");
            let _ = request.responder.send(Some("correct horse".into()));
        });
        assert_eq!(saved.expect("duplicate").len(), 2);
        copy = completed(&state, copy).await.expect("copy");
        assert_eq!((copy.password.as_str(), is_sealed(&copy)), ("saved", false));
        assert_eq!(completed(&state, listed.clone()).await.expect("original").password, "saved");
        assert!(questions.try_recv().is_err(), "one answer is enough for the session");

        // What the form edits is complete. Changes to a listed connection would be lost.
        let sealed = ConnectionConfig { port: 1, ..listed.clone() };
        assert!(save_connection(state.clone(), sealed).await.expect_err("refused").contains("not saved"));
        let mut edited = completed(&state, listed).await.expect("original");
        edited.port = 6543;
        edited.save_password = false;
        let saved = save_connection(state.clone(), edited.clone()).await.expect("edit");
        let saved = saved.into_iter().find(|c| c.id == edited.id).expect("listed");
        assert_eq!((saved.port, saved.save_password, is_sealed(&saved)), (6543, false, false));
        let stored = state.storage.load_connection(&edited.id).await.expect("load").expect("stored");
        assert_eq!(stored.password, "", "the saved password is gone from the profile");
    }

    #[tokio::test]
    async fn an_unsaved_password_is_remembered_for_the_session_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Storage::open_unmigrated(&dir.path().join("dbx.db")).await.expect("storage");
        let state = Arc::new(AppState::new_with_plugin_dir(storage, dir.path().join("plugins")));
        let mut config = default_connection_config(DatabaseType::Postgres, "Example");
        config.username = "u".into();
        config.save_password = false;
        config.password = "typed".into();
        let listed = save_connection(state.clone(), config).await.expect("save").remove(0);
        assert!(needs_password(&listed) && !is_sealed(&listed));
        assert_eq!(completed(&state, listed.clone()).await.expect("config").password, "typed");
        let moved = ConnectionConfig { host: "elsewhere".into(), ..listed };
        assert_eq!(completed(&state, moved).await.expect("config").password, "", "not sent to another host");
    }
}
