//! Saved connections and their secrets.
//!
//! The secrets are encrypted in the profile. Opening them can need the user: for the master
//! password, or once for the keychain that earlier versions kept the key in. Connections are
//! therefore listed without secrets. [`completed`] adds them when a connection is really used.

use std::sync::Arc;

use dbx_core::connection::AppState;
use dbx_core::models::connection::{ConnectionConfig, TransportLayerConfig};
use dbx_core::persistence::secret_access::{
    ENCRYPTED_DATA_KEY_MISSING, MASTER_PASSWORD_REQUIRED, MASTER_PASSWORD_WRONG, SECRET_ACCESS_DECLINED,
};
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
        MASTER_PASSWORD_WRONG => "That is not the master password.",
        "KEYRING_ACCESS_FAILED" => {
            "macOS did not hand out the key that an earlier version of Thoptera kept in the keychain. Nothing was \
             changed. Try again and allow it. This is needed once."
        }
        "KEY_PROVIDER_UNAVAILABLE" => {
            "The key that an earlier version of Thoptera kept in the credential store of this computer was not found. \
             The saved data was not changed."
        }
        ENCRYPTED_DATA_KEY_MISSING | "KEY_FILE_UNAVAILABLE" => {
            "The key of the saved passwords is missing from the profile folder. The saved data was not changed. \
             Restore the file .dbx/secret.key from a backup, or delete the saved passwords in Preferences and enter \
             them again."
        }
        "SECRET_KEY_MISMATCH" | "SECRET_KEY_INVALID" | "SECRET_RECORD_UNREADABLE" => {
            "The key in the profile folder does not open the saved passwords. The saved data was not changed."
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

/// Forgets the key and every saved secret in memory. Passwords that were never saved stay for the
/// session, because nothing could bring them back.
pub async fn lock_saved_secrets(state: &AppState) -> Result<(), String> {
    state.storage.lock_secret_store();
    let mut listed = state.storage.load_connections_without_secrets().await?;
    {
        let live = state.configs.read().await;
        for (config, sealed) in &mut listed {
            if !*sealed && let Some(live) = live.get(&config.id) {
                *config = live.clone();
            }
        }
    }
    state.replace_configs_sealed(listed.into_iter().map(|(c, sealed)| (c.canonicalized(), sealed)).collect()).await;
    Ok(())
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
    stored.connection_string =
        stored.connection_string.as_deref().map(|url| without_secret_params(&without_url_password(url)));
    stored.url_params = stored.url_params.as_deref().map(without_secret_params);
    stored.agent_java_options.retain(|option| !names_a_secret(option));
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

pub fn without_url_password(url: &str) -> String {
    if let Some((user, rest)) = url.strip_prefix(ORACLE_THIN).and_then(|account| account.split_once('/'))
        && let Some((_, server)) = rest.split_once('@')
        && !user.contains('@')
    {
        return format!("{ORACLE_THIN}{user}@{server}");
    }
    match user_info(url) {
        Some((scheme, info, rest)) => format!("{scheme}{}{rest}", info.split(':').next().unwrap_or_default()),
        None => url.to_string(),
    }
}

/// `jdbc:oracle:thin:user/password@server`
const ORACLE_THIN: &str = "jdbc:oracle:thin:";

/// Puts `password` in place of the one in `url`. An empty one removes it.
pub fn with_url_password(url: &str, password: &str) -> String {
    let bare = without_url_password(url);
    match user_info(&bare) {
        Some((scheme, user, rest)) if !password.is_empty() => {
            format!("{scheme}{user}:{}{rest}", url_encoded(password))
        }
        _ => bare,
    }
}

/// Whether the name in `name=value` says that the value is a secret.
fn names_a_secret(parameter: &str) -> bool {
    const ENDINGS: [&str; 12] = [
        "password",
        "passwd",
        "pwd",
        "passphrase",
        "secret",
        "token",
        "credential",
        "credentials",
        "privatekey",
        "apikey",
        "accesskey",
        "secretkey",
    ];
    let Some((name, value)) = parameter.split_once('=') else { return false };
    let name: String = name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    !value.is_empty() && ENDINGS.iter().any(|ending| name.ends_with(ending))
}

/// The parts of `scheme://host?a=b&c=d`, `a=b&c=d` or `a=b;c={d;e}`, each with the character in
/// front of it. A value in braces may contain anything.
fn parameters(text: &str) -> Vec<(Option<char>, &str)> {
    let (mut parts, mut start, mut lead, mut in_braces) = (Vec::new(), 0, None, false);
    let mut chars = text.char_indices().peekable();
    let mut previous = None;
    while let Some((at, c)) = chars.next() {
        match c {
            '{' if previous == Some('=') => in_braces = true,
            // `}}` stands for a brace inside the value.
            '}' if in_braces && chars.next_if(|(_, next)| *next == '}').is_none() => in_braces = false,
            '?' | '&' | ';' if !in_braces => {
                parts.push((lead, &text[start..at]));
                (lead, start) = (Some(c), at + 1);
            }
            _ => {}
        }
        previous = Some(c);
    }
    parts.push((lead, &text[start..]));
    parts
}

pub fn has_secret_params(text: &str) -> bool {
    parameters(text).iter().any(|(_, part)| names_a_secret(part))
}

pub fn without_secret_params(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut taken_over = None;
    for (lead, part) in parameters(text) {
        if names_a_secret(part) {
            // What follows moves up to the start of the parameters.
            if lead.is_none() || lead == Some('?') {
                taken_over.get_or_insert(lead);
            }
            continue;
        }
        out.extend(taken_over.take().unwrap_or(lead));
        out.push_str(part);
    }
    out
}

pub fn url_encoded(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte);
    text.bytes().map(|b| if plain(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::default_connection_config;
    use dbx_core::models::connection::DatabaseType;
    use dbx_core::persistence::secret_access::SecretAccessRequest;
    use dbx_core::persistence::secret_codec::SecretKeyPolicy;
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
        assert_eq!(with_url_password("mongodb://u:old@h/db", "new"), "mongodb://u:new@h/db");
        assert_eq!(with_url_password("redis://:old@h", "new"), "redis://:new@h");
        assert_eq!(with_url_password("mongodb://u:old@h/db", ""), "mongodb://u@h/db");
        assert_eq!(without_url_password("jdbc:oracle:thin:u/p@//h:1/s"), "jdbc:oracle:thin:u@//h:1/s");
        assert_eq!(without_url_password("jdbc:oracle:thin:@//h:1/s"), "jdbc:oracle:thin:@//h:1/s");
    }

    #[test]
    fn secrets_among_the_parameters_are_taken_out() {
        for (full, bare) in [
            ("jdbc:postgresql://h/db?user=u&password=p&ssl=true", "jdbc:postgresql://h/db?user=u&ssl=true"),
            ("mysql://h/db?password=p&ssl=true", "mysql://h/db?ssl=true"),
            ("password=p&a=b&sslPassword=q", "a=b"),
            ("jdbc:sqlserver://h;user=u;password={a;b}}c;d};encrypt=true", "jdbc:sqlserver://h;user=u;encrypt=true"),
            ("access_token=x", ""),
            ("sslkey=/a/key.pem&tokenizer=1", "sslkey=/a/key.pem&tokenizer=1"),
        ] {
            assert_eq!(without_secret_params(full), bare);
            assert_eq!(has_secret_params(full), full != bare);
        }
    }

    #[test]
    fn nothing_secret_is_stored_when_saving_passwords_is_off() {
        let mut config = default_connection_config(DatabaseType::Redis, "Example");
        config.password = "SECRET".into();
        config.redis_sentinel_password = "SECRET".into();
        config.connection_string = Some("redis://u:SECRET@h".into());
        config.connection_secrets.insert("token".into(), "SECRET".into());
        config.url_params = Some("password=SECRET&db=1".into());
        config.agent_java_options = vec!["-Djavax.net.ssl.keyStorePassword=SECRET".into()];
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

    async fn open_profile(dir: &std::path::Path) -> Arc<AppState> {
        let storage = Storage::open_unmigrated(&dir.join("dbx.db")).await.expect("storage");
        let storage = storage.with_secret_key_policy(SecretKeyPolicy::ProfileStore);
        Arc::new(AppState::new_with_plugin_dir(storage, dir.join("plugins")))
    }

    /// The default: no question anywhere, and what is shown is what was saved.
    #[tokio::test]
    async fn a_password_is_saved_replaced_and_removed_without_a_question() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut config = default_connection_config(DatabaseType::MongoDb, "Example");
        config.username = "u".into();
        config.password = "p@ss w\u{f6}rd".into();
        config.connection_string = Some(with_url_password("mongodb://u:x@h/db", &config.password));
        let first = open_profile(dir.path()).await;
        save_connection(first.clone(), config.clone()).await.expect("save");
        assert!(!first.storage.uses_master_password());

        let reopen = async || {
            let state = open_profile(dir.path()).await;
            let (tx, questions) = tokio::sync::mpsc::channel::<SecretAccessRequest>(1);
            state.storage.install_secret_access_gateway(tx);
            let listed = load_connections(state.clone()).await.expect("list").remove(0);
            (state, listed, questions)
        };
        let (state, listed, mut questions) = reopen().await;
        let mut shown = completed(&state, listed).await.expect("open");
        assert_eq!((&shown.password, &shown.connection_string), (&config.password, &config.connection_string));

        shown.password = "second".into();
        shown.connection_string = shown.connection_string.map(|url| with_url_password(&url, "second"));
        save_connection(state, shown).await.expect("replace");
        let (state, listed, _) = reopen().await;
        let mut shown = completed(&state, listed).await.expect("open");
        assert_eq!(shown.password, "second");
        assert_eq!(shown.connection_string.as_deref(), Some("mongodb://u:second@h/db"));

        // Removed, although "Save password" stays on.
        shown.password.clear();
        shown.connection_string = shown.connection_string.map(|url| with_url_password(&url, ""));
        save_connection(state, shown).await.expect("remove");
        let (state, listed, _) = reopen().await;
        let shown = completed(&state, listed).await.expect("open");
        assert_eq!((shown.password.as_str(), shown.connection_string.as_deref()), ("", Some("mongodb://u@h/db")));
        assert!(questions.try_recv().is_err(), "nothing may ask");
    }

    #[tokio::test]
    async fn locking_forgets_saved_passwords_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let state = open_profile(dir.path()).await;
        let mut saved = default_connection_config(DatabaseType::Postgres, "Saved");
        saved.password = "saved".into();
        let mut typed = default_connection_config(DatabaseType::Postgres, "Typed");
        (typed.password, typed.save_password) = ("typed".into(), false);
        for config in [&saved, &typed] {
            save_connection(state.clone(), config.clone()).await.expect("save");
        }
        state.storage.set_master_password("correct horse").await.expect("master password");
        lock_saved_secrets(&state).await.expect("lock");
        assert!(state.storage.is_secret_store_locked());
        let configs = state.configs.read().await;
        assert_eq!((configs[&saved.id].password.as_str(), configs[&typed.id].password.as_str()), ("", "typed"));
        drop(configs);
        // Nobody answers here, so access is refused until the password is given.
        let listed = list_connections(&state).await.expect("list");
        let sealed = listed.into_iter().find(|c| c.id == saved.id).expect("listed");
        completed(&state, sealed.clone()).await.expect_err("locked");
        state.storage.unlock_with_master_password("wrong horse").await.expect_err("wrong password");
        completed(&state, sealed.clone()).await.expect_err("still locked");
        state.storage.unlock_with_master_password("correct horse").await.expect("unlock");
        assert_eq!(completed(&state, sealed).await.expect("open").password, "saved");
    }

    /// Restart, list, connect, edit, duplicate: the saved password must survive all of it, and
    /// only using it may ask.
    #[tokio::test]
    async fn saved_passwords_are_read_when_they_are_used_and_never_lost() {
        let dir = tempfile::tempdir().expect("temp dir");
        let open = async || open_profile(dir.path()).await;
        let mut config = default_connection_config(DatabaseType::Postgres, "Example");
        config.username = "u".into();
        config.password = "saved".into();
        let first = open().await;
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
        let state = open_profile(dir.path()).await;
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
