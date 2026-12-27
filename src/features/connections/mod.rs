mod proxy;
mod secret_field;
mod tls;
mod type_chooser;

pub use self::proxy::{ProxyForm, proxy_summary, render_proxy_section};
use self::secret_field::secret_field;
pub use self::tls::{CertificateCheck, with_certificate_files};
use self::tls::{certificate_files, certificate_files_in, other_params};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use dbx_types::database_manifest;
use dbx_types::models::connection::{
    ConnectionConfig, DatabaseType, SshTunnelConfig, TiberoConnectionSettings, TransportLayerConfig,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::select::{SearchableVec, SelectItem, SelectState};
use gpui_kit::{
    AnyElement, ClickEvent, Context, Entity, InteractiveElement as _, ParentElement as _, PathPromptOptions,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _,
    px,
};
use prism_ui::prelude::*;
use uuid::Uuid;

use crate::app::{default_connection_config, has_secret_params, url_encoded, with_url_password, without_url_password};
use crate::components::{ProviderIcon, env_badge};
use crate::persistence::ConnectionGroupEntry;
use crate::theme::{ConnectionEnv, NavicatPalette};

#[derive(Clone, Debug)]
pub struct ConnectionTestOutcome {
    pub ok: bool,
    pub latency_ms: u64,
    pub summary: SharedString,
}

#[derive(Clone, Debug)]
pub struct ProviderOption {
    pub db_type: DatabaseType,
    pub label: SharedString,
}

impl SelectItem for ProviderOption {
    type Value = DatabaseType;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.db_type
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        self.label.to_ascii_lowercase().contains(&q) || self.db_type.as_str().to_ascii_lowercase().contains(&q)
    }
}

pub struct ConnectionEditorState {
    pub is_new: bool,
    pub original_id: String,
    /// The connection this form was opened with, secrets included. The list of connections has
    /// none, so what is saved must be built from this.
    base: Option<ConnectionConfig>,
    pub db_type: DatabaseType,
    pub provider_select: Entity<SelectState<SearchableVec<ProviderOption>>>,
    pub tab: usize,
    /// A new connection starts with the list of types.
    pub choosing_type: bool,
    pub chosen_type: Option<(&'static str, DatabaseType)>,
    pub type_search_input: Entity<InputState>,
    pub uri_input: Entity<InputState>,
    pub uri_error: Option<SharedString>,
    pub name_input: Entity<InputState>,
    pub host_input: Entity<InputState>,
    pub port_input: Entity<InputState>,
    pub database_input: Entity<InputState>,
    pub username_input: Entity<InputState>,
    pub password_input: Entity<InputState>,
    pub ca_cert_input: Entity<InputState>,
    pub client_cert_input: Entity<InputState>,
    pub client_key_input: Entity<InputState>,
    pub ssh_enabled: bool,
    pub ssh_host_input: Entity<InputState>,
    pub ssh_port_input: Entity<InputState>,
    pub ssh_user_input: Entity<InputState>,
    pub ssh_key_input: Entity<InputState>,
    pub ssh_password_input: Entity<InputState>,
    pub ssh_passphrase_input: Entity<InputState>,
    pub proxy: ProxyForm,
    pub note_input: Entity<InputState>,
    /// URL parameters, except the ones that the SSL tab shows.
    pub params_input: Entity<InputState>,
    pub tibero_dsn_alias_input: Entity<InputState>,
    pub tibero_dsn_file_input: Entity<InputState>,
    pub tibero_lib_dir_input: Entity<InputState>,
    pub tibero_driver_host_input: Entity<InputState>,
    pub save_password: bool,
    pub ssl: bool,
    pub certificate_check: CertificateCheck,
    /// The name taken from a pasted URI. The next URI may replace it, a name the user typed it may not.
    uri_name: Option<String>,
    pub read_only: bool,
    pub is_production: bool,
    pub testing: bool,
    pub test_started: Option<Instant>,
    pub test_result: Option<(bool, SharedString)>,
    _subs: [Subscription; 2],
}

impl ConnectionEditorState {
    pub fn from_config(saved: &ConnectionConfig, is_new: bool, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let config = &with_fields_of_url(saved);
        let mut options: Vec<ProviderOption> = database_manifest::entries()
            .iter()
            .map(|e| ProviderOption { db_type: e.db_type, label: SharedString::from(type_label(e.db_type)) })
            .collect();
        options.sort_by(|a, b| a.label.cmp(&b.label));

        let initial_ix = options.iter().position(|o| o.db_type == config.db_type).map(prism_ui::kit::IndexPath::new);
        let provider_select =
            cx.new(|cx| SelectState::new(SearchableVec::new(options), initial_ix, window, cx).searchable(true));

        let uri_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste URI (postgres://user:pass@host:5432/db, redis://, sqlite:///path.db)")
                // The password is in the masked field.
                .default_value(config.connection_string.as_deref().map(without_url_password).unwrap_or_default())
        });
        let name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("e.g. Orders Primary").default_value(config.name.clone())
        });
        let host_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("127.0.0.1 or /path/to/db.sqlite")
                .default_value(config.host.clone())
        });
        let port_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("5432").default_value(if config.port == 0 {
                String::new()
            } else {
                config.port.to_string()
            })
        });
        let database_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Database or schema")
                .default_value(config.database.clone().unwrap_or_default())
        });
        let username_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Username").default_value(config.username.clone()));
        let password_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Password").masked(true).default_value(config.password.clone())
        });
        // DBX or a URI may have named the files in the parameters only.
        let [ca_file, cert_file, key_file] = {
            let named = certificate_files_in(config.db_type, config.url_params.as_deref());
            let own = [&config.ca_cert_path, &config.client_cert_path, &config.client_key_path];
            std::array::from_fn(|i| if own[i].trim().is_empty() { named[i].clone() } else { own[i].clone() })
        };
        let ca_cert_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("/path/to/ca.pem (optional)").default_value(ca_file));
        let client_cert_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("/path/to/client-cert.pem (optional)").default_value(cert_file)
        });
        let client_key_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("/path/to/client-key.pem (optional)").default_value(key_file)
        });
        let existing_ssh = config.transport_layers.iter().find_map(|l| match l {
            TransportLayerConfig::Ssh(s) => Some(s),
            _ => None,
        });
        let ssh_enabled = existing_ssh.is_some_and(|s| s.enabled);
        let ssh_host_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("bastion.internal")
                .default_value(existing_ssh.map(|s| s.host.clone()).unwrap_or_default())
        });
        let ssh_port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("22")
                .default_value(existing_ssh.map(|s| s.port.to_string()).unwrap_or_else(|| "22".into()))
        });
        let ssh_user_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("ubuntu")
                .default_value(existing_ssh.map(|s| s.user.clone()).unwrap_or_default())
        });
        let ssh_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("~/.ssh/id_ed25519")
                .default_value(existing_ssh.map(|s| s.key_path.clone()).unwrap_or_default())
        });
        let ssh_password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Leave empty to use the key or SSH agent")
                .masked(true)
                .default_value(existing_ssh.map(|s| s.password.clone()).unwrap_or_default())
        });
        let ssh_passphrase_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Only for encrypted private keys")
                .masked(true)
                .default_value(existing_ssh.map(|s| s.key_passphrase.clone()).unwrap_or_default())
        });
        let proxy = ProxyForm::new(config, window, cx);
        let note_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Environment notes or owner").default_value(config.note.clone())
        });
        let params_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("name=value&name=value (optional)")
                .default_value(other_params(config.db_type, config.url_params.as_deref()))
        });
        let tibero_cfg = config.tibero_settings();
        let tibero_dsn_alias_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("tbdsn.tbr alias (defaults to Database / SID)")
                .default_value(tibero_cfg.dsn_alias.unwrap_or_default())
        });
        let tibero_dsn_file_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("/path/to/tbdsn.tbr (optional)")
                .default_value(tibero_cfg.dsn_file.unwrap_or_default())
        });
        let tibero_lib_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Folder with the vendor's client library (optional)")
                .default_value(tibero_cfg.native_lib_dir.unwrap_or_default())
        });
        let tibero_driver_host_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("user@host (optional)")
                .default_value(tibero_cfg.driver_host.unwrap_or_default())
        });

        cx.new(|cx| {
            let type_search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
            if is_new {
                type_search_input.update(cx, |input, cx| input.focus(window, cx));
            }
            let type_sub = cx.subscribe(&type_search_input, |_, _, _: &InputEvent, cx| cx.notify());
            let sub = cx.subscribe_in(&provider_select, window, |this: &mut Self, sel, event, window, cx| {
                if let gpui_kit::component::select::SelectEvent::Confirm(Some(db_type)) = event {
                    if this.db_type != *db_type {
                        this.params_input.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    this.db_type = *db_type;
                    this.certificate_check = CertificateCheck::from_params(*db_type, None);
                    if this.name_input.read(cx).value().starts_with("New ") {
                        let label = type_label(*db_type);
                        this.name_input.update(cx, |input, cx| input.set_value(format!("New {label}"), window, cx));
                    }
                    if let Some(port) = database_manifest::default_port(db_type) {
                        let text = if port == 0 { String::new() } else { port.to_string() };
                        this.port_input.update(cx, |input, cx| input.set_value(text, window, cx));
                    }
                    if database_manifest::entry(db_type).is_some_and(|e| e.local_file) {
                        // A database file has neither, and the form no longer shows them.
                        for input in [&this.database_input, &this.username_input] {
                            input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                    }
                    let _ = sel;
                    cx.notify();
                }
            });

            Self {
                is_new,
                original_id: config.id.clone(),
                base: (!is_new).then(|| saved.clone()),
                db_type: config.db_type,
                provider_select,
                tab: 0,
                choosing_type: is_new,
                chosen_type: None,
                type_search_input,
                uri_input,
                uri_error: None,
                name_input,
                host_input,
                port_input,
                database_input,
                username_input,
                password_input,
                ca_cert_input,
                client_cert_input,
                client_key_input,
                ssh_enabled,
                ssh_host_input,
                ssh_port_input,
                ssh_user_input,
                ssh_key_input,
                ssh_password_input,
                ssh_passphrase_input,
                proxy,
                note_input,
                params_input,
                tibero_dsn_alias_input,
                tibero_dsn_file_input,
                tibero_lib_dir_input,
                tibero_driver_host_input,
                save_password: config.save_password,
                ssl: config.ssl,
                certificate_check: CertificateCheck::from_params(config.db_type, config.url_params.as_deref()),
                uri_name: None,
                read_only: config.read_only,
                is_production: config.is_production,
                testing: false,
                test_started: None,
                test_result: None,
                _subs: [sub, type_sub],
            }
        })
    }

    /// Fills the form with the defaults of `db_type` and shows it.
    pub fn open_form(&mut self, db_type: DatabaseType, window: &mut Window, cx: &mut Context<Self>) {
        let label = type_label(db_type);
        let defaults = crate::app::default_connection_config(db_type, format!("New {label}"));
        self.db_type = db_type;
        self.certificate_check = CertificateCheck::from_params(db_type, None);
        self.choosing_type = false;
        self.provider_select.update(cx, |select, cx| select.set_selected_value(&db_type, window, cx));
        let port = if defaults.port == 0 { String::new() } else { defaults.port.to_string() };
        for (input, text) in [
            (&self.name_input, defaults.name),
            (&self.host_input, defaults.host),
            (&self.port_input, port),
            (&self.username_input, defaults.username),
            (&self.database_input, defaults.database.unwrap_or_default()),
            (&self.params_input, defaults.url_params.unwrap_or_default()),
        ] {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        self.name_input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// A CA file has no purpose unless certificates are checked against it.
    fn effective_check(&self, cx: &App) -> CertificateCheck {
        let has_ca = !self.ca_cert_input.read(cx).value().trim().is_empty();
        match self.certificate_check {
            CertificateCheck::None if has_ca => {
                CertificateCheck::choices(self.db_type).get(1).copied().unwrap_or(CertificateCheck::None)
            }
            check => check,
        }
    }

    pub fn apply_uri(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.uri_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            self.uri_error = Some("Enter a connection URI or local file path first.".into());
            cx.notify();
            return;
        }
        match parse_connection_uri(&raw) {
            Ok(parsed) => {
                self.uri_error = None;
                // The URI may contain a password; it now lives in the masked field only.
                self.uri_input.update(cx, |input, cx| input.set_value("", window, cx));
                self.db_type = parsed.db_type;
                self.provider_select.update(cx, |select, cx| select.set_selected_value(&parsed.db_type, window, cx));
                self.ssl = parsed.ssl;
                self.certificate_check = parsed.certificate_check;
                let params = Some(parsed.params.as_str());
                let [ca, cert, key] = certificate_files_in(parsed.db_type, params);
                for (input, text) in [
                    (&self.params_input, other_params(parsed.db_type, params)),
                    (&self.ca_cert_input, ca),
                    (&self.client_cert_input, cert),
                    (&self.client_key_input, key),
                ] {
                    input.update(cx, |input, cx| input.set_value(text, window, cx));
                }
                let username = parsed.username.unwrap_or_default();
                let same_account = self.host_input.read(cx).value().trim() == parsed.host
                    && *self.username_input.read(cx).value() == *username;
                self.host_input.update(cx, |input, cx| input.set_value(parsed.host.clone(), window, cx));
                let port_text = parsed.port.filter(|&p| p > 0).map(|p| p.to_string()).unwrap_or_default();
                self.port_input.update(cx, |input, cx| input.set_value(port_text, window, cx));
                let database = parsed.database.unwrap_or_default();
                self.database_input.update(cx, |input, cx| input.set_value(database, window, cx));
                self.username_input.update(cx, |input, cx| input.set_value(username, window, cx));
                // A password entered for one server must not be sent to another.
                if parsed.password.is_some() || !same_account {
                    let password = parsed.password.unwrap_or_default();
                    self.password_input.update(cx, |input, cx| input.set_value(password, window, cx));
                }
                let current_name = self.name_input.read(cx).value().trim().to_string();
                if current_name.is_empty()
                    || current_name.starts_with("New ")
                    || self.uri_name.as_ref() == Some(&current_name)
                {
                    let fallback = parsed.suggested_name;
                    self.uri_name = Some(fallback.clone());
                    self.name_input.update(cx, |input, cx| input.set_value(fallback, window, cx));
                }
                cx.notify();
            }
            Err(err) => {
                self.uri_error = Some(err.into());
                cx.notify();
            }
        }
    }

    /// The fields that hold a password or token.
    fn secret_inputs(&self) -> [&Entity<InputState>; 4] {
        [&self.password_input, &self.ssh_password_input, &self.ssh_passphrase_input, &self.proxy.secret_input]
    }

    pub fn mask_secrets(&self, window: &mut Window, cx: &mut App) {
        for input in self.secret_inputs() {
            input.update(cx, |input, cx| input.set_masked(true, window, cx));
        }
    }

    /// What will happen to the password when the form is saved.
    fn save_password_note(&self, cx: &App) -> &'static str {
        let has_saved =
            self.base.as_ref().is_some_and(|c| c.save_password && !with_fields_of_url(c).password.is_empty());
        match (self.save_password, has_saved) {
            (true, true) if self.password_input.read(cx).value().is_empty() => {
                "The saved password is deleted when you save the connection"
            }
            (true, _) => "Saved encrypted on this computer",
            (false, true) => "The saved password is deleted when you save the connection. You are then asked for it.",
            (false, false) => "You will be asked when connecting. Kept in memory until you quit.",
        }
    }

    /// Shows the validation message in the form. Returns `true` when it was rejected.
    fn reject_invalid_input(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(error) = self.validation_error(cx) else { return false };
        self.test_result = Some((false, error.into()));
        cx.notify();
        true
    }

    /// Explains the first input that cannot be used, before anything is saved or dialled.
    pub fn validation_error(&self, cx: &App) -> Option<String> {
        let local_file = database_manifest::entry(&self.db_type).is_some_and(|e| e.local_file);
        let port_error = |label: &str, input: &Entity<InputState>| {
            let text = input.read(cx).value().trim().to_string();
            (!text.is_empty() && !text.parse::<u16>().is_ok_and(|port| port > 0))
                .then(|| format!("{label} must be a number from 1 to 65535, not \"{text}\"."))
        };
        if local_file && self.host_input.read(cx).value().trim().is_empty() {
            return Some("Choose a database file first.".into());
        }
        if !local_file && let Some(error) = port_error("Port", &self.port_input) {
            return Some(error);
        }
        if self.ssh_enabled {
            if self.ssh_host_input.read(cx).value().trim().is_empty() {
                return Some("Enter the SSH host, or turn the SSH tunnel off.".into());
            }
            if let Some(error) = port_error("SSH port", &self.ssh_port_input) {
                return Some(error);
            }
        }
        self.proxy.validation_error(self.db_type, cx)
    }

    /// Applies the form to the first SSH hop and leaves every setting the form does
    /// not show, and any further transport layer, as it was saved.
    fn apply_ssh_settings(&self, layers: &mut Vec<TransportLayerConfig>, cx: &App) {
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let host = read(&self.ssh_host_input).trim().to_string();
        let position = layers.iter().position(|layer| matches!(layer, TransportLayerConfig::Ssh(_)));
        let position = match position {
            Some(position) => position,
            None if self.ssh_enabled && !host.is_empty() => {
                layers.insert(
                    0,
                    TransportLayerConfig::Ssh(SshTunnelConfig {
                        id: Uuid::new_v4().to_string(),
                        name: format!("SSH {host}"),
                        enabled: true,
                        host: host.clone(),
                        port: 22,
                        user: String::new(),
                        password: String::new(),
                        key_path: String::new(),
                        key_passphrase: String::new(),
                        connect_timeout_secs: 15,
                        expose_lan: false,
                        local_port: None,
                        use_ssh_agent: true,
                        ssh_agent_sock_path: String::new(),
                        ssh_agent_key_fingerprint: String::new(),
                        auth_method: String::new(),
                        allow_exec_channel_proxy: false,
                        proxy_command: String::new(),
                        profile_id: String::new(),
                    }),
                );
                0
            }
            None => return,
        };
        let Some(TransportLayerConfig::Ssh(ssh)) = layers.get_mut(position) else { return };
        ssh.enabled = self.ssh_enabled;
        if !self.ssh_enabled {
            return;
        }
        let password = read(&self.ssh_password_input);
        let key_path = read(&self.ssh_key_input).trim().to_string();
        if ssh.password != password || ssh.key_path != key_path {
            // A fixed method would ignore the credential that was just entered.
            ssh.auth_method.clear();
        }
        ssh.host = host;
        ssh.port = read(&self.ssh_port_input).trim().parse().unwrap_or(22);
        ssh.user = read(&self.ssh_user_input).trim().to_string();
        ssh.password = password;
        ssh.key_path = key_path;
        ssh.key_passphrase = read(&self.ssh_passphrase_input);
    }

    pub fn build_config(&self, cx: &App) -> ConnectionConfig {
        let mut cfg = self.base.clone().unwrap_or_else(|| default_connection_config(self.db_type, ""));
        if cfg.db_type != self.db_type {
            // Driver variants belong to the previous engine.
            cfg.driver_profile = None;
            cfg.driver_label = None;
        }
        cfg.id = if self.original_id.is_empty() { Uuid::new_v4().to_string() } else { self.original_id.clone() };
        cfg.db_type = self.db_type;
        let name = self.name_input.read(cx).value().trim().to_string();
        cfg.name = if name.is_empty() { type_label(self.db_type).to_string() } else { name };
        cfg.host = self.host_input.read(cx).value().trim().to_string();
        cfg.port = self
            .port_input
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .unwrap_or_else(|_| database_manifest::default_port(&self.db_type).unwrap_or(0));
        let db = self.database_input.read(cx).value().trim().to_string();
        cfg.database = (!db.is_empty()).then_some(db);
        cfg.username = self.username_input.read(cx).value().to_string();
        cfg.password = self.password_input.read(cx).value().to_string();
        cfg.ca_cert_path = self.ca_cert_input.read(cx).value().trim().to_string();
        cfg.client_cert_path = self.client_cert_input.read(cx).value().trim().to_string();
        cfg.client_key_path = self.client_key_input.read(cx).value().trim().to_string();
        self.apply_ssh_settings(&mut cfg.transport_layers, cx);
        self.proxy.apply(&mut cfg.transport_layers, cx);
        cfg.note = self.note_input.read(cx).value().trim().to_string();
        if self.db_type == DatabaseType::Tibero {
            let alias = self.tibero_dsn_alias_input.read(cx).value().trim().to_string();
            let dsn_file = self.tibero_dsn_file_input.read(cx).value().trim().to_string();
            let native_lib_dir = self.tibero_lib_dir_input.read(cx).value().trim().to_string();
            let driver_host = self.tibero_driver_host_input.read(cx).value().trim().to_string();
            cfg.set_tibero_settings(&TiberoConnectionSettings {
                dsn_alias: (!alias.is_empty()).then_some(alias),
                dsn_file: (!dsn_file.is_empty()).then_some(dsn_file),
                native_lib_dir: (!native_lib_dir.is_empty()).then_some(native_lib_dir),
                driver_host: (!driver_host.is_empty()).then_some(driver_host),
            });
        }
        cfg.save_password = self.save_password;
        cfg.ssl = self.ssl;
        let params = self.params_input.read(cx).value().trim().trim_start_matches('?').to_string();
        cfg.url_params = (!params.is_empty()).then_some(params);
        if !CertificateCheck::choices(self.db_type).is_empty() {
            let params = cfg.url_params.as_deref();
            let (params, files) = if self.ssl {
                let files = [cfg.ca_cert_path.as_str(), &cfg.client_cert_path, &cfg.client_key_path];
                (self.effective_check(cx).apply(self.db_type, params), files)
            } else {
                (CertificateCheck::remove(self.db_type, params), [""; 3])
            };
            cfg.url_params = with_certificate_files(self.db_type, params.as_deref(), files);
        }
        cfg.read_only = self.read_only;
        cfg.is_production = self.is_production;
        self.apply_to_url(&mut cfg);
        cfg
    }

    /// Keeps the URL that some connections are saved with in step with the form. The engine
    /// connects to what the URL says, so an old one would undo the changes.
    fn apply_to_url(&self, cfg: &mut ConnectionConfig) {
        let Some(url) = cfg.connection_string.take().filter(|url| !url.trim().is_empty()) else { return };
        let Some(base) = self.base.as_ref().filter(|base| base.db_type == cfg.db_type) else { return };
        let shown = with_fields_of_url(base);
        let params = |c: &ConnectionConfig| c.url_params.clone().unwrap_or_default();
        let address = |c: &ConnectionConfig| (c.host.clone(), c.port, c.database.clone(), c.username.clone(), c.ssl);
        let same_params = other_params(cfg.db_type, cfg.url_params.as_deref())
            == other_params(cfg.db_type, shown.url_params.as_deref())
            && CertificateCheck::from_params(cfg.db_type, cfg.url_params.as_deref())
                == CertificateCheck::from_params(cfg.db_type, shown.url_params.as_deref());
        if !is_url_only(base) || (address(cfg) == address(&shown) && same_params) {
            // The password is the only thing that both hold.
            cfg.connection_string = Some(with_url_password(&url, &cfg.password));
            if is_url_only(base) {
                (cfg.host, cfg.port) = (base.host.clone(), base.port);
                (cfg.database, cfg.username) = (base.database.clone(), base.username.clone());
                cfg.url_params = base.url_params.clone();
            }
        } else if url.trim().to_ascii_lowercase().starts_with(SRV_SCHEME) && !cfg.host.contains(':') {
            // The fields cannot say that the servers are looked up by name.
            let user = if cfg.username.is_empty() { String::new() } else { format!("{}@", url_encoded(&cfg.username)) };
            let database = cfg.database.as_deref().map(url_encoded).unwrap_or_default();
            let params = Some(params(cfg)).filter(|p| !p.is_empty()).map(|p| format!("?{p}")).unwrap_or_default();
            let url = format!("{SRV_SCHEME}{user}{}/{database}{params}", cfg.host);
            cfg.connection_string = Some(with_url_password(&url, &cfg.password));
        }
    }
}

const SRV_SCHEME: &str = "mongodb+srv://";

/// Whether the engine connects to the URL of this connection and ignores the fields.
fn is_url_only(config: &ConnectionConfig) -> bool {
    config.db_type == DatabaseType::MongoDb
        && config.connection_string.as_deref().is_some_and(|url| parse_connection_uri(url).is_ok())
}

/// `config` as the form shows it: with the values of its URL, where those are what counts.
fn with_fields_of_url(config: &ConnectionConfig) -> ConnectionConfig {
    let mut shown = config.clone();
    if is_url_only(config)
        && let Some(Ok(parsed)) = config.connection_string.as_deref().map(parse_connection_uri)
    {
        shown.host = parsed.host;
        shown.port = parsed.port.unwrap_or(config.port);
        shown.database = parsed.database;
        shown.username = parsed.username.unwrap_or_default();
        shown.password = parsed.password.unwrap_or_default();
        shown.url_params = Some(parsed.params).filter(|params| !params.is_empty());
        shown.ssl = parsed.ssl;
    }
    shown
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUri {
    pub db_type: DatabaseType,
    pub host: String,
    pub port: Option<u16>,
    pub database: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub ssl: bool,
    pub certificate_check: CertificateCheck,
    /// Everything after the `?`, as written.
    pub params: String,
    pub suggested_name: String,
}

/// Parses standard database URIs (`postgres://`, `mysql://`, `redis://`, `mongodb://`,
/// `sqlite://`, etc.) or direct local `.db`/`.sqlite`/`.duckdb` paths into fields.
pub fn parse_connection_uri(raw: &str) -> Result<ParsedUri, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URI cannot be empty.");
    }
    if !trimmed.contains("://")
        && (trimmed.starts_with('/')
            || trimmed.ends_with(".db")
            || trimmed.ends_with(".sqlite")
            || trimmed.ends_with(".duckdb"))
    {
        let is_duck = trimmed.ends_with(".duckdb");
        return Ok(ParsedUri {
            db_type: if is_duck { DatabaseType::DuckDb } else { DatabaseType::Sqlite },
            host: trimmed.to_string(),
            port: None,
            database: None,
            username: None,
            password: None,
            ssl: false,
            certificate_check: CertificateCheck::None,
            params: String::new(),
            suggested_name: std::path::Path::new(trimmed)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Local Database")
                .to_string(),
        });
    }

    let Some((scheme_raw, rest)) = trimmed.split_once("://") else {
        return Err("Expected scheme://host or local .sqlite/.duckdb path.");
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    let (db_type, default_ssl) = match scheme.as_str() {
        "postgres" | "postgresql" => (DatabaseType::Postgres, false),
        "mysql" | "mariadb" => (DatabaseType::Mysql, false),
        "redis" => (DatabaseType::Redis, false),
        "rediss" => (DatabaseType::Redis, true),
        "mongodb" | "mongodb+srv" => (DatabaseType::MongoDb, scheme == "mongodb+srv"),
        "sqlite" => (DatabaseType::Sqlite, false),
        "duckdb" => (DatabaseType::DuckDb, false),
        "clickhouse" => (DatabaseType::ClickHouse, false),
        "tibero" => (DatabaseType::Tibero, false),
        _ => return Err("Unsupported URI scheme. Try postgres://, mysql://, redis://, mongodb://, or sqlite://."),
    };

    if matches!(db_type, DatabaseType::Sqlite | DatabaseType::DuckDb) {
        let path = file_uri_path(rest.split('?').next().unwrap_or(rest));
        return Ok(ParsedUri {
            db_type,
            host: path.clone(),
            port: None,
            database: None,
            username: None,
            password: None,
            ssl: false,
            certificate_check: CertificateCheck::None,
            params: String::new(),
            suggested_name: std::path::Path::new(&path)
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Local Database")
                .to_string(),
        });
    }

    let (before_query, query) = rest.split_once('?').unwrap_or((rest, ""));
    let query = query.split('#').next().unwrap_or_default();
    let certificate_check = CertificateCheck::from_params(db_type, Some(query));
    // For the other engines a check says nothing about whether TLS is used.
    let asks_for_check = CertificateCheck::choices(db_type).len() == 3 && certificate_check != CertificateCheck::None;
    let ssl_param = asks_for_check
        || query
            .split('&')
            .any(|kv| matches!(kv.to_ascii_lowercase().as_str(), "ssl=true" | "tls=true" | "sslmode=require"));

    let (authority, path) = before_query.split_once('/').unwrap_or((before_query, ""));
    let (creds, host_port) = authority.rsplit_once('@').map(|(c, h)| (Some(c), h)).unwrap_or((None, authority));
    let (username, password) = match creds {
        Some(c) => match c.split_once(':') {
            Some((u, p)) => (Some(percent_decoded(u)), Some(percent_decoded(p))),
            None => (Some(percent_decoded(c)), None),
        },
        None => (None, None),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if !h.contains(']') || host_port.ends_with(']') => {
            (h.trim_matches(|c| c == '[' || c == ']').to_string(), p.parse::<u16>().ok())
        }
        _ => (host_port.trim_matches(|c| c == '[' || c == ']').to_string(), database_manifest::default_port(&db_type)),
    };
    if host.is_empty() {
        return Err("URI host is missing.");
    }
    let database = (!path.is_empty()).then(|| percent_decoded(path));
    let suggested_name = database.clone().unwrap_or_else(|| host.clone());

    let ssl = default_ssl || ssl_param;
    Ok(ParsedUri {
        db_type,
        host,
        port,
        database,
        username,
        password,
        ssl,
        certificate_check,
        params: query.to_string(),
        suggested_name,
    })
}

/// `sqlite:///a.db` and `sqlite:////a.db` are both in use for the absolute path `/a.db`. SQLite reads a
/// path with two leading slashes as a host name.
fn file_uri_path(raw: &str) -> String {
    let path = percent_decoded(raw);
    let bare = path.trim_start_matches('/');
    let is_windows_drive = bare.as_bytes().get(1) == Some(&b':');
    if bare.len() == path.len() || is_windows_drive { bare.to_string() } else { format!("/{bare}") }
}

/// The name of a connection type. DBX calls MongoDB legacy because its other releases reach it through a
/// separate agent; here the built-in driver is the only one.
pub fn type_label(db_type: DatabaseType) -> &'static str {
    database_manifest::entry(&db_type)
        .map_or(db_type.as_str(), |entry| entry.label.as_str())
        .trim_end_matches(" (Legacy)")
}

/// URIs escape characters such as `@` in passwords. Text that is not a valid escape stays as it is.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while at < bytes.len() {
        let hex = bytes.get(at + 1..at + 3).and_then(|pair| std::str::from_utf8(pair).ok());
        match hex.filter(|_| bytes[at] == b'%').and_then(|pair| u8::from_str_radix(pair, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

pub struct ConnectionCenterState {
    pub search_input: Entity<InputState>,
    pub search_query: String,
    pub filter_mode: usize,
    pub selected_id: Option<String>,
    pub collapsed_groups: HashSet<String>,
    pub testing_ids: HashSet<String>,
    pub test_outcomes: HashMap<String, ConnectionTestOutcome>,
    pub editor: Option<Entity<ConnectionEditorState>>,
    _sub: Subscription,
}

impl ConnectionCenterState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter connections…"));
        let sub = cx.subscribe(&search_input, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_query = input.read(cx).value().to_string();
                cx.notify();
            }
        });
        Self {
            search_input,
            search_query: String::new(),
            filter_mode: 0,
            selected_id: None,
            collapsed_groups: HashSet::new(),
            testing_ids: HashSet::new(),
            test_outcomes: HashMap::new(),
            editor: None,
            _sub: sub,
        }
    }
}

#[derive(Clone)]
pub struct ConnectionCenterCallbacks {
    pub on_connect: crate::features::UiFn1<ConnectionConfig>,
    pub on_test: crate::features::UiFn1<ConnectionConfig>,
    pub on_save: crate::features::UiFn1<ConnectionConfig>,
    pub on_delete: crate::features::UiFn1<String>,
    pub on_toggle_favorite: crate::features::UiFn1<String>,
    pub on_duplicate: crate::features::UiFn1<ConnectionConfig>,
    pub on_back_to_workspace: crate::features::UiFn,
    pub on_open_plugins: crate::features::UiFn,
    pub on_open_settings: crate::features::UiFn,
    pub on_open_editor: Option<crate::features::UiFn2<ConnectionConfig, bool>>,
    pub has_workspace_tabs: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn render_connection_center(
    state: &Entity<ConnectionCenterState>,
    connections: &[ConnectionConfig],
    groups: &[ConnectionGroupEntry],
    connected_ids: &HashSet<String>,
    favorites: &HashSet<String>,
    recents: &[String],
    callbacks: ConnectionCenterCallbacks,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let dark = cx.prism().is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);
    let view = state.read(cx);

    if let Some(editor_entity) = view.editor.clone() {
        return render_connection_editor(Some(state), &editor_entity, connections, callbacks, window, cx);
    }

    let query = view.search_query.trim().to_ascii_lowercase();
    let filtered: Vec<&ConnectionConfig> = connections
        .iter()
        .filter(|cfg| {
            let matches_mode = match view.filter_mode {
                1 => favorites.contains(&cfg.id),
                2 => recents.contains(&cfg.id),
                _ => true,
            };
            if !matches_mode {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            cfg.name.to_ascii_lowercase().contains(&query)
                || cfg.host.to_ascii_lowercase().contains(&query)
                || cfg.db_type.as_str().to_ascii_lowercase().contains(&query)
                || cfg.database.as_deref().unwrap_or_default().to_ascii_lowercase().contains(&query)
        })
        .collect();

    let selected_cfg = view
        .selected_id
        .as_ref()
        .and_then(|id| filtered.iter().copied().find(|c| &c.id == id))
        .or_else(|| filtered.first().copied());

    let grouped_sections = build_connection_sections(&filtered, groups, query.is_empty() && view.filter_mode == 0);

    let mut list_content =
        div().id("conn-rail-scroll").flex_1().min_h_0().overflow_y_scroll().px(px(6.0)).py(px(6.0)).flex().flex_col();
    if connections.is_empty() {
        list_content = list_content.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p(px(16.0))
                .child(Text::caption("No saved connections").tone(Tone::Secondary)),
        );
    } else if grouped_sections.is_empty() {
        let state_clear = state.clone();
        let (empty_title, empty_msg) = if view.filter_mode == 1 && query.is_empty() {
            ("No favorite connections", "Star a connection to pin it under Favorites.".to_string())
        } else if view.filter_mode == 2 && query.is_empty() {
            ("No recent connections", "Connect to a database to record recent sessions.".to_string())
        } else if !query.is_empty() {
            ("No matching connections", format!("No connections match \"{}\".", view.search_query.trim()))
        } else {
            ("No matching connections", "Adjust your active filter to view connections.".to_string())
        };
        list_content = list_content.child(div().flex_1().flex().items_center().justify_center().p(px(12.0)).child(
            EmptyState::new(IconName::Search, empty_title).message(empty_msg).action(
                Button::new("conn-clear-filter", "Clear Filter").outline().small().on_click(move |_, window, cx| {
                    state_clear.update(cx, |s, cx| {
                        s.filter_mode = 0;
                        s.search_query.clear();
                        s.search_input.update(cx, |inp, cx| inp.set_value("", window, cx));
                        cx.notify();
                    });
                }),
            ),
        ));
    } else {
        for (sec_id, sec_title, items) in grouped_sections {
            let collapsed = view.collapsed_groups.contains(&sec_id) && query.is_empty();
            let count = items.len();
            let mut sec_box = div().flex().flex_col().gap(px(1.0)).mb(px(6.0));
            if let Some(title) = sec_title {
                let state_toggle = state.clone();
                let gid = sec_id.clone();
                sec_box = sec_box.child(
                    div()
                        .id(("conn-grp", hash_str(&sec_id)))
                        .h(px(22.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(6.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(c.hover_layer.hsla()))
                        .on_click(move |_, _, cx| {
                            state_toggle.update(cx, |s, cx| {
                                if !s.collapsed_groups.remove(&gid) {
                                    s.collapsed_groups.insert(gid.clone());
                                }
                                cx.notify();
                            });
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .min_w_0()
                                .child(
                                    Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                                        .size(11.0)
                                        .tone(Tone::Secondary),
                                )
                                .child(Text::caption(title.to_ascii_uppercase()).tone(Tone::Secondary).truncate()),
                        )
                        .child(Text::caption(format!("{count}")).tone(Tone::Secondary)),
                );
            }
            if !collapsed {
                for cfg in items {
                    let is_selected = selected_cfg.is_some_and(|s| s.id == cfg.id);
                    let is_connected = connected_ids.contains(&cfg.id);
                    let state_click = state.clone();
                    let cfg_click = cfg.clone();
                    let on_connect = callbacks.on_connect.clone();

                    sec_box = sec_box.child(
                        div()
                            .id(("conn-item", hash_str(&cfg.id)))
                            .h(px(38.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .when(is_selected, |d| d.bg(c.selected.hsla()))
                            .when(!is_selected, |d| d.hover(move |s| s.bg(c.hover_layer.hsla())))
                            .on_click(move |ev, window, cx| {
                                state_click.update(cx, |s, cx| {
                                    s.selected_id = Some(cfg_click.id.clone());
                                    s.editor = None;
                                    cx.notify();
                                });
                                if ev.click_count() == 2 {
                                    on_connect(cfg_click.clone(), window, cx);
                                }
                            })
                            .child(
                                ProviderIcon::new(cfg.db_type)
                                    .size(20.0)
                                    .connected(is_connected)
                                    .show_status_dot(is_connected),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        Text::new(cfg.name.clone())
                                            .role(TextRole::Subheadline)
                                            .weight(if is_selected {
                                                prism_ui::tokens::Weight::SEMIBOLD
                                            } else {
                                                prism_ui::tokens::Weight::MEDIUM
                                            })
                                            .truncate(),
                                    )
                                    .child(Text::caption(connection_subtitle(cfg)).tone(Tone::Secondary).truncate()),
                            ),
                    );
                }
            }
            list_content = list_content.child(sec_box);
        }
    }

    let on_back_done = callbacks.on_back_to_workspace.clone();

    let header = div()
        .h(px(42.0))
        .px(px(14.0))
        .border_b_1()
        .border_color(pal.separator.hsla())
        .bg(pal.toolbar_bg.hsla())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            SegmentedControl::new("conn-filter-seg")
                .option("All")
                .option("Favorites")
                .option("Recent")
                .selected(view.filter_mode)
                .on_select({
                    let state = state.clone();
                    move |ix, _, cx| {
                        state.update(cx, |s, cx| {
                            s.filter_mode = ix;
                            cx.notify();
                        });
                    }
                }),
        )
        .child(
            div().w(px(220.0)).child(control_sized(
                Input::new(&view.search_input)
                    .prefix(Icon::new(IconName::Search).size(13.0).tone(Tone::Secondary))
                    .cleanable(true),
                ControlSize::Small,
                cx,
            )),
        );

    let left_rail = div()
        .w(px(236.0))
        .h_full()
        .flex_shrink_0()
        .bg(pal.nav_pane_bg.hsla())
        .border_r_1()
        .border_color(pal.separator.hsla())
        .flex()
        .flex_col()
        .child(list_content);

    let selected_owned = selected_cfg.cloned();
    let is_testing_sel = selected_owned.as_ref().is_some_and(|s| view.testing_ids.contains(&s.id));
    let is_connected_sel = selected_owned.as_ref().is_some_and(|s| connected_ids.contains(&s.id));

    let detail_pane = render_connection_detail(
        state,
        connections.is_empty(),
        selected_cfg,
        connected_ids,
        favorites,
        callbacks.clone(),
        cx,
    );

    let open_new_editor = {
        let state = state.clone();
        let on_open_ed = callbacks.on_open_editor.clone();
        move |window: &mut Window, cx: &mut App| {
            let cfg = default_connection_config(DatabaseType::Postgres, "New Connection");
            if let Some(open_ed) = &on_open_ed {
                open_ed(cfg, true, window, cx);
            } else {
                let editor = ConnectionEditorState::from_config(&cfg, true, window, cx);
                state.update(cx, |s, cx| {
                    s.editor = Some(editor);
                    cx.notify();
                });
            }
        }
    };

    let footer = div()
        .h(px(44.0))
        .px(px(14.0))
        .border_t_1()
        .border_color(pal.separator.hsla())
        .bg(pal.toolbar_bg.hsla())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(div().flex().items_center().gap(px(6.0)).when(!connections.is_empty(), |d| {
            let open_new = open_new_editor.clone();
            d.child(
                Button::new("conn-new-btn", "New Connection…")
                    .outline()
                    .small()
                    .icon(IconName::Plus)
                    .on_click(move |_, window, cx| open_new(window, cx)),
            )
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when_some(selected_owned.clone(), |d, cfg| {
                    let on_test = callbacks.on_test.clone();
                    let on_connect = callbacks.on_connect.clone();
                    let on_open_ed = callbacks.on_open_editor.clone();
                    let state_edit = state.clone();
                    let cfg_t = cfg.clone();
                    let cfg_e = cfg.clone();
                    let cfg_c = cfg;
                    d.child(
                        Button::new("conn-test-btn", if is_testing_sel { "Testing…" } else { "Test" })
                            .outline()
                            .small()
                            .disabled(is_testing_sel)
                            .on_click(move |_, window, cx| on_test(cfg_t.clone(), window, cx)),
                    )
                    .child(Button::new("conn-edit-btn", "Edit…").outline().small().on_click(move |_, window, cx| {
                        if let Some(open_ed) = &on_open_ed {
                            open_ed(cfg_e.clone(), false, window, cx);
                        } else {
                            let editor = ConnectionEditorState::from_config(&cfg_e, false, window, cx);
                            state_edit.update(cx, |s, cx| {
                                s.editor = Some(editor);
                                cx.notify();
                            });
                        }
                    }))
                    .child(
                        Button::new("conn-connect-btn", if is_connected_sel { "Open Workspace" } else { "Connect" })
                            .primary()
                            .small()
                            .icon(IconName::Plug)
                            .on_click(move |_, window, cx| on_connect(cfg_c.clone(), window, cx)),
                    )
                })
                .when(selected_owned.is_none(), |d| {
                    d.child(
                        Button::new("conn-done-empty", "Done")
                            .primary()
                            .small()
                            .on_click(move |_, w, cx| on_back_done(w, cx)),
                    )
                }),
        );

    div()
        .id("thoptera-connections-window")
        .size_full()
        .bg(pal.content_bg.hsla())
        .flex()
        .flex_col()
        .child(header)
        .child(div().flex_1().min_h_0().flex().child(left_rail).child(detail_pane))
        .child(footer)
        .into_any_element()
}

fn render_connection_detail(
    state: &Entity<ConnectionCenterState>,
    library_empty: bool,
    selected_cfg: Option<&ConnectionConfig>,
    connected_ids: &HashSet<String>,
    favorites: &HashSet<String>,
    callbacks: ConnectionCenterCallbacks,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let dark = cx.prism().is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);
    let view = state.read(cx);

    let Some(cfg) = selected_cfg else {
        let on_open_ed = callbacks.on_open_editor.clone();
        let (title, msg) = if library_empty {
            ("No connections yet", "Connect to SQLite, PostgreSQL, MySQL, MongoDB, Redis, DuckDB, and 80+ engines.")
        } else {
            ("No connection selected", "Select a saved connection from the list, or create a new one.")
        };
        return div()
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .child(EmptyState::new(IconName::Plug, title).message(msg).action(
                Button::new("empty-create-conn", "New Connection…").primary().small().on_click({
                    let state = state.clone();
                    move |_, window, cx| {
                        let cfg = default_connection_config(DatabaseType::Postgres, "New Connection");
                        if let Some(open_ed) = &on_open_ed {
                            open_ed(cfg, true, window, cx);
                        } else {
                            let editor = ConnectionEditorState::from_config(&cfg, true, window, cx);
                            state.update(cx, |s, cx| {
                                s.editor = Some(editor);
                                cx.notify();
                            });
                        }
                    }
                }),
            ))
            .into_any_element();
    };

    let cfg_clone = cfg.clone();
    let env = ConnectionEnv::infer(cfg.is_production, &cfg.host, &cfg.name);
    let is_connected = connected_ids.contains(&cfg.id);
    let is_fav = favorites.contains(&cfg.id);
    let test_outcome = view.test_outcomes.get(&cfg.id).cloned();
    let entry = database_manifest::entry(&cfg.db_type);
    let driver_label = type_label(cfg.db_type);
    let dialect = entry.and_then(|e| e.dialect.as_deref()).unwrap_or("Native / Protocol");

    let ssh_summary = cfg.transport_layers.iter().find_map(|l| match l {
        TransportLayerConfig::Ssh(s) if s.enabled => Some(format!("{}@{}:{}", s.user, s.host, s.port)),
        _ => None,
    });

    let mut props = PropertyList::new()
        .label_width(116.0)
        .row("Provider", driver_label.to_string())
        .row("Dialect", dialect.to_string())
        .row_with("Environment", env_badge(env))
        .row(if entry.is_some_and(|e| e.local_file) { "File Path" } else { "Endpoint" }, connection_subtitle(cfg));
    if let Some(db) = cfg.database.as_deref().filter(|s| !s.is_empty()) {
        props = props.row("Database", db.to_string());
    }
    if !cfg.username.is_empty() {
        props = props.row("Username", cfg.username.clone());
    }
    props = props
        .row(
            "Security Policy",
            if cfg.read_only && cfg.is_production {
                "Read-only · Production Guard"
            } else if cfg.is_production {
                "Production Guard Enabled"
            } else if cfg.read_only {
                "Read-only Policy"
            } else {
                "Standard Read/Write"
            },
        )
        .row("TLS / SSL", if cfg.ssl { "Required (rustls)" } else { "Disabled" });
    if let Some(ssh) = ssh_summary {
        props = props.row("SSH Bastion", ssh);
    }
    if let Some(proxy) = proxy_summary(cfg) {
        props = props.row("Proxy", proxy);
    }
    if !cfg.note.is_empty() {
        props = props.row("Note", cfg.note.clone());
    }

    let on_delete = callbacks.on_delete.clone();
    let on_fav = callbacks.on_toggle_favorite.clone();
    let on_dup = callbacks.on_duplicate.clone();

    let overflow_menu = MenuButton::new(
        "conn-more-menu",
        IconButton::new("conn-more-btn", IconName::Ellipsis, "More actions").small().variant(ButtonVariant::Outline),
        {
            let cfg_dup = cfg_clone.clone();
            let id_fav = cfg_clone.id.clone();
            let id_del = cfg_clone.id.clone();
            let name_del = cfg_clone.name.clone();
            let on_dup = on_dup.clone();
            let on_fav_m = on_fav.clone();
            let on_delete = on_delete.clone();
            move |menu, _, _| {
                let cfg_dup = cfg_dup.clone();
                let id_fav = id_fav.clone();
                let id_del = id_del.clone();
                let name_del = name_del.clone();
                let on_dup = on_dup.clone();
                let on_fav_m = on_fav_m.clone();
                let on_delete = on_delete.clone();
                menu.item(
                    PopupMenuItem::new(if is_fav { "Remove from Favorites" } else { "Add to Favorites" })
                        .on_click(move |_, window, cx| on_fav_m(id_fav.clone(), window, cx)),
                )
                .item(PopupMenuItem::new("Duplicate Connection").on_click(move |_, window, cx| {
                    on_dup(cfg_dup.clone(), window, cx);
                }))
                .separator()
                .item(PopupMenuItem::new("Delete Connection…").on_click(move |_, window, cx| {
                    let id_del = id_del.clone();
                    let on_delete = on_delete.clone();
                    confirm(
                        window,
                        cx,
                        "Delete Connection",
                        format!("Remove \"{name_del}\" and its stored credentials from Thoptera?"),
                        "Delete",
                        true,
                        move |window, cx| on_delete(id_del.clone(), window, cx),
                    );
                }))
            }
        },
    );

    div()
        .id("connection-detail-scroll")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_y_scroll()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .pb(px(10.0))
                .border_b_1()
                .border_color(pal.separator.hsla())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .min_w_0()
                        .child(
                            ProviderIcon::new(cfg.db_type)
                                .size(30.0)
                                .connected(is_connected)
                                .show_status_dot(is_connected),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .child(Text::new(cfg.name.clone()).role(TextRole::Headline).truncate())
                                        .when(is_connected, |d| {
                                            d.child(Badge::new("Connected").status(Status::Success).plain())
                                        }),
                                )
                                .child(
                                    Text::caption(format!("{driver_label} · {}", connection_subtitle(cfg)))
                                        .tone(Tone::Secondary)
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            IconButton::new(
                                "conn-fav",
                                IconName::Star,
                                if is_fav { "Remove favorite" } else { "Favorite connection" },
                            )
                            .small()
                            .selected(is_fav)
                            .on_click({
                                let id = cfg.id.clone();
                                move |_, window, cx| on_fav(id.clone(), window, cx)
                            }),
                        )
                        .child(overflow_menu),
                ),
        )
        .when_some(test_outcome, |d, outcome| {
            d.child(Banner::new(
                if outcome.ok { Status::Success } else { Status::Danger },
                if outcome.ok {
                    format!("{} ({} ms)", outcome.summary, outcome.latency_ms)
                } else {
                    outcome.summary.to_string()
                },
            ))
        })
        .child(props)
        .into_any_element()
}

fn editor_row(label: &'static str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(180.0))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .when(!label.is_empty(), |d| d.child(Text::caption(format!("{label}:")).tone(Tone::Secondary))),
        )
        .child(div().flex_1().min_w_0().max_w(px(440.0)).child(control))
        .into_any_element()
}

pub fn render_connection_editor(
    center: Option<&Entity<ConnectionCenterState>>,
    editor_entity: &Entity<ConnectionEditorState>,
    existing: &[ConnectionConfig],
    callbacks: ConnectionCenterCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let dark = cx.prism().is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);
    if editor_entity.read(cx).choosing_type {
        let on_cancel = callbacks.on_back_to_workspace.clone();
        let (center, close) = (center.cloned(), on_cancel);
        return type_chooser::render_type_chooser(
            editor_entity,
            existing,
            Rc::new(move |window, cx| match &center {
                Some(center) => center.update(cx, |s, cx| {
                    s.editor = None;
                    cx.notify();
                }),
                None => close(window, cx),
            }),
            cx,
        );
    }
    let ed = editor_entity.read(cx);
    let entry = database_manifest::entry(&ed.db_type);
    let is_file = entry.is_some_and(|e| e.local_file);
    let provider_label = type_label(ed.db_type);

    let title = if center.is_none() {
        if ed.is_new {
            provider_label.to_string()
        } else {
            let n = ed.name_input.read(cx).value().to_string();
            if n.trim().is_empty() { provider_label.to_string() } else { n }
        }
    } else if ed.is_new {
        format!("New {provider_label} Connection")
    } else {
        format!("Connection Properties — {}", ed.name_input.read(cx).value())
    };

    let section_body: AnyElement = match ed.tab {
        0 => div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(editor_row("Engine", select(&ed.provider_select, ControlSize::Small, cx)))
            .child(editor_row("Connection Name", control_sized(Input::new(&ed.name_input), ControlSize::Small, cx)))
            .child(if is_file {
                file_path_field("ed-browse-db", "Database File", &ed.host_input, "Select database file", cx)
            } else {
                editor_row(
                    "Host",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().flex_1().min_w_0().child(control_sized(
                            Input::new(&ed.host_input),
                            ControlSize::Small,
                            cx,
                        )))
                        .child(Text::caption("Port:").tone(Tone::Secondary))
                        .child(div().w(px(78.0)).child(control_sized(
                            Input::new(&ed.port_input),
                            ControlSize::Small,
                            cx,
                        ))),
                )
            })
            .when(!is_file, |d| {
                d.child(editor_row(
                    if ed.db_type == DatabaseType::Tibero { "Database / SID" } else { "Default Database" },
                    control_sized(Input::new(&ed.database_input), ControlSize::Small, cx),
                ))
            })
            .when(!is_file, |d| {
                d.child(editor_row("User Name", control_sized(Input::new(&ed.username_input), ControlSize::Small, cx)))
            })
            .child(editor_row(
                if is_file { "Passphrase" } else { "Password" },
                secret_field(editor_entity, "ed-password", "password", &ed.password_input, cx),
            ))
            .child(editor_row(
                "Save Password",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Switch::new("ed-save-pw")
                            .accessibility_label("Save Password")
                            .checked(ed.save_password)
                            .on_change({
                                let editor_entity = editor_entity.clone();
                                move |on, _, cx| {
                                    editor_entity.update(cx, |s, cx| {
                                        s.save_password = on;
                                        cx.notify();
                                    });
                                }
                            }),
                    )
                    .child(Text::caption(ed.save_password_note(cx)).tone(Tone::Secondary)),
            ))
            .child(editor_row(
                "Quick URI",
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_1().min_w_0().child(control_sized(
                        Input::new(&ed.uri_input),
                        ControlSize::Small,
                        cx,
                    )))
                    .child(Button::new("ed-parse-uri", "Parse").outline().small().on_click({
                        let editor_entity = editor_entity.clone();
                        move |_, window, cx| editor_entity.update(cx, |s, cx| s.apply_uri(window, cx))
                    })),
            ))
            .when_some(ed.uri_error.clone(), |d, err| d.child(Banner::new(Status::Danger, err)))
            .when(!is_file, |d| {
                d.child(editor_row(
                    "URL Parameters",
                    control_sized(Input::new(&ed.params_input), ControlSize::Small, cx),
                ))
            })
            .when(ed.save_password && has_secret_params(&ed.params_input.read(cx).value()), |d| {
                d.child(Banner::new(
                    Status::Warning,
                    "URL parameters are saved without encryption. Put the password in the password field instead.",
                ))
            })
            .child(editor_row("Comments", control_sized(Input::new(&ed.note_input), ControlSize::Small, cx)))
            .into_any_element(),
        1 => div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(editor_row(
                "Use SSL / TLS",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Switch::new("ed-ssl").accessibility_label("Require TLS").checked(ed.ssl).on_change({
                        let editor_entity = editor_entity.clone();
                        move |on, _, cx| {
                            editor_entity.update(cx, |s, cx| {
                                s.ssl = on;
                                cx.notify();
                            });
                        }
                    }))
                    .child(Text::caption("Encrypt database transport using rustls").tone(Tone::Secondary)),
            ))
            .when(ed.ssl && !CertificateCheck::choices(ed.db_type).is_empty(), |d| {
                let current = ed.effective_check(cx);
                let choices = CertificateCheck::choices(ed.db_type).iter().copied().enumerate().map(|(ix, check)| {
                    let editor_entity = editor_entity.clone();
                    Button::new(("ed-ssl-check", ix), check.label())
                        .small()
                        .when_else(check == current, |b| b.tonal(), |b| b.outline())
                        .on_click(move |_, _, cx| {
                            editor_entity.update(cx, |s, cx| {
                                s.certificate_check = check;
                                cx.notify();
                            });
                        })
                });
                d.child(editor_row("Certificate", div().flex().gap(px(6.0)).children(choices))).when(
                    current == CertificateCheck::None,
                    |d| {
                        let warning = if ed.db_type == DatabaseType::SqlServer {
                            "The server's identity is not proven, and a server without TLS is used unencrypted."
                        } else {
                            "The server's certificate is not checked, so its identity is not proven."
                        };
                        d.child(editor_row("", Text::caption(warning)))
                    },
                )
            })
            .when(ed.ssl, |d| {
                let [authority, certificate, key] = certificate_files(ed.db_type);
                let certificate_label = if key { "Client Cert (mTLS)" } else { "Client Cert + Key" };
                let fields = [
                    (authority, "ed-browse-ca", "CA Certificate", &ed.ca_cert_input, "Select CA certificate"),
                    (
                        certificate,
                        "ed-browse-ccert",
                        certificate_label,
                        &ed.client_cert_input,
                        "Select client certificate",
                    ),
                    (key, "ed-browse-ckey", "Client Key (mTLS)", &ed.client_key_input, "Select client private key"),
                ];
                let shown = fields.into_iter().filter(|field| field.0);
                d.children(shown.map(|(_, id, label, input, prompt)| file_path_field(id, label, input, prompt, cx)))
            })
            .into_any_element(),
        2 => div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(editor_row(
                "Use SSH Tunnel",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Switch::new("ed-ssh-on")
                            .accessibility_label("Enable SSH Tunnel")
                            .checked(ed.ssh_enabled)
                            .on_change({
                                let editor_entity = editor_entity.clone();
                                move |on, _, cx| {
                                    editor_entity.update(cx, |s, cx| {
                                        s.ssh_enabled = on;
                                        cx.notify();
                                    });
                                }
                            }),
                    )
                    .child(Text::caption("Forward traffic through a bastion host").tone(Tone::Secondary)),
            ))
            .when(ed.ssh_enabled, |d| {
                d.child(editor_row(
                    "Host Name",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().flex_1().min_w_0().child(control_sized(
                            Input::new(&ed.ssh_host_input),
                            ControlSize::Small,
                            cx,
                        )))
                        .child(Text::caption("Port:").tone(Tone::Secondary))
                        .child(div().w(px(78.0)).child(control_sized(
                            Input::new(&ed.ssh_port_input),
                            ControlSize::Small,
                            cx,
                        ))),
                ))
                .child(editor_row("User Name", control_sized(Input::new(&ed.ssh_user_input), ControlSize::Small, cx)))
                .child(file_path_field(
                    "ed-browse-sshkey",
                    "Private Key",
                    &ed.ssh_key_input,
                    "Select SSH private key",
                    cx,
                ))
                .child(editor_row(
                    "Key Passphrase",
                    secret_field(editor_entity, "ed-ssh-passphrase", "passphrase", &ed.ssh_passphrase_input, cx),
                ))
                .child(editor_row(
                    "Password",
                    secret_field(editor_entity, "ed-ssh-password", "SSH password", &ed.ssh_password_input, cx),
                ))
            })
            .into_any_element(),
        3 => render_proxy_section(editor_entity, cx),
        _ => div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(editor_row(
                "Production Guard",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Switch::new("ed-prod")
                            .accessibility_label("Production Environment Guard")
                            .checked(ed.is_production)
                            .on_change({
                                let editor_entity = editor_entity.clone();
                                move |on, _, cx| {
                                    editor_entity.update(cx, |s, cx| {
                                        s.is_production = on;
                                        cx.notify();
                                    });
                                }
                            }),
                    )
                    .child(Text::caption("Show PROD badge and confirm writes").tone(Tone::Secondary)),
            ))
            .child(editor_row(
                "Read-Only Mode",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Switch::new("ed-ro").accessibility_label("Read-Only Mode").checked(ed.read_only).on_change(
                        {
                            let editor_entity = editor_entity.clone();
                            move |on, _, cx| {
                                editor_entity.update(cx, |s, cx| {
                                    s.read_only = on;
                                    cx.notify();
                                });
                            }
                        },
                    ))
                    .child(Text::caption("Block writes and DDL at the execution boundary").tone(Tone::Secondary)),
            ))
            .when(ed.db_type == DatabaseType::Tibero, |d| d.child(render_tibero_options(ed, cx)))
            .into_any_element(),
    };

    let editor_test = editor_entity.clone();
    let editor_save = editor_entity.clone();
    let editor_conn = editor_entity.clone();
    let center_cancel = center.cloned();
    let center_save = center.cloned();
    let on_test = callbacks.on_test.clone();
    let on_save = callbacks.on_save.clone();
    let on_connect = callbacks.on_connect.clone();
    let on_close_cancel = callbacks.on_back_to_workspace.clone();
    let on_close_save = callbacks.on_back_to_workspace.clone();

    let tabs_bar = div()
        .h(px(42.0))
        .px(px(14.0))
        .border_b_1()
        .border_color(pal.separator.hsla())
        .bg(pal.toolbar_bg.hsla())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .child(ProviderIcon::new(ed.db_type).size(18.0).connected(true))
                .child(Text::headline(title).truncate()),
        )
        .child(
            SegmentedControl::new("ed-tabs")
                .option("General")
                .option("SSL")
                .option("SSH")
                .option("Proxy")
                .option("Safety")
                .selected(ed.tab)
                .on_select({
                    let editor_entity = editor_entity.clone();
                    move |ix, _, cx| {
                        editor_entity.update(cx, |s, cx| {
                            s.tab = ix;
                            cx.notify();
                        });
                    }
                }),
        );

    let body = div()
        .id("connection-editor-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(18.0))
        .py(px(14.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .when_some(ed.test_result.clone(), |d, (ok, msg)| {
            d.child(Banner::new(if ok { Status::Success } else { Status::Danger }, msg))
        })
        .child(section_body);

    let footer = div()
        .h(px(44.0))
        .px(px(14.0))
        .border_t_1()
        .border_color(pal.separator.hsla())
        .bg(pal.toolbar_bg.hsla())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            Button::new("ed-test-btn", if ed.testing { "Testing…" } else { "Test Connection" })
                .outline()
                .small()
                .disabled(ed.testing)
                .on_click({
                    move |_: &ClickEvent, window, cx| {
                        if editor_test.update(cx, |ed, cx| ed.reject_invalid_input(cx)) {
                            return;
                        }
                        let cfg = editor_test.read(cx).build_config(cx);
                        editor_test.update(cx, |s, cx| {
                            s.testing = true;
                            s.test_started = Some(Instant::now());
                            s.test_result = None;
                            cx.notify();
                        });
                        on_test(cfg, window, cx);
                    }
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(Button::new("ed-cancel-btn", "Cancel").outline().small().on_click(move |_, window, cx| {
                    if let Some(c_ent) = &center_cancel {
                        c_ent.update(cx, |s, cx| {
                            s.editor = None;
                            cx.notify();
                        });
                    } else {
                        on_close_cancel(window, cx);
                    }
                }))
                .child(Button::new("ed-save-btn", "Save").tonal().small().on_click({
                    let on_save = on_save.clone();
                    move |_: &ClickEvent, window, cx| {
                        if editor_save.update(cx, |ed, cx| ed.reject_invalid_input(cx)) {
                            return;
                        }
                        let cfg = editor_save.read(cx).build_config(cx);
                        let id = cfg.id.clone();
                        on_save(cfg, window, cx);
                        if let Some(c_ent) = &center_save {
                            c_ent.update(cx, |s, cx| {
                                s.selected_id = Some(id);
                                s.editor = None;
                                cx.notify();
                            });
                        } else {
                            on_close_save(window, cx);
                        }
                    }
                }))
                .child(Button::new("ed-connect-btn", "Connect").primary().small().icon(IconName::Plug).on_click(
                    move |_: &ClickEvent, window, cx| {
                        if editor_conn.update(cx, |ed, cx| ed.reject_invalid_input(cx)) {
                            return;
                        }
                        let cfg = editor_conn.read(cx).build_config(cx);
                        on_save(cfg.clone(), window, cx);
                        on_connect(cfg, window, cx);
                    },
                )),
        );

    div()
        .id("thoptera-connection-editor-window")
        .size_full()
        .bg(pal.content_bg.hsla())
        .flex()
        .flex_col()
        .child(tabs_bar)
        .child(body)
        .child(footer)
        .into_any_element()
}

fn file_path_field(
    id: &'static str,
    label: &'static str,
    input: &Entity<InputState>,
    prompt_msg: &'static str,
    cx: &App,
) -> AnyElement {
    let target_input = input.clone();
    let row = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(div().flex_1().min_w_0().child(control_sized(Input::new(input), ControlSize::Small, cx)))
        .child(Button::new(id, "Browse…").outline().small().icon(IconName::FolderOpen).on_click(
            move |_, window, cx| {
                let rx = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(prompt_msg.into()),
                });
                let target = target_input.clone();
                window
                    .spawn(cx, async move |cx| {
                        if let Ok(Ok(Some(paths))) = rx.await
                            && let Some(path) = paths.into_iter().next()
                        {
                            let path_str = path.to_string_lossy().to_string();
                            let _ = cx.update(|window, cx| {
                                target.update(cx, |inp, cx| inp.set_value(path_str, window, cx));
                            });
                        }
                    })
                    .detach();
            },
        ));
    editor_row(label, row)
}

fn build_connection_sections<'a>(
    filtered: &[&'a ConnectionConfig],
    groups: &[ConnectionGroupEntry],
    use_groups: bool,
) -> Vec<(String, Option<String>, Vec<&'a ConnectionConfig>)> {
    if filtered.is_empty() {
        return Vec::new();
    }
    if !use_groups || groups.is_empty() {
        return vec![("all".to_string(), None, filtered.to_vec())];
    }

    let by_id: HashMap<&str, &'a ConnectionConfig> = filtered.iter().map(|c| (c.id.as_str(), *c)).collect();
    let mut assigned = HashSet::new();
    let mut sections = Vec::new();

    for grp in groups {
        let mut items = Vec::new();
        for cid in &grp.connection_ids {
            if let Some(cfg) = by_id.get(cid.as_str()) {
                items.push(*cfg);
                assigned.insert(cid.as_str());
            }
        }
        if !items.is_empty() {
            sections.push((grp.id.clone(), Some(grp.name.clone()), items));
        }
    }

    let ungrouped: Vec<&'a ConnectionConfig> =
        filtered.iter().copied().filter(|c| !assigned.contains(c.id.as_str())).collect();
    if !ungrouped.is_empty() {
        let label = if sections.is_empty() { None } else { Some("Other".to_string()) };
        sections.push(("ungrouped".to_string(), label, ungrouped));
    }
    sections
}

fn hash_str(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub fn connection_subtitle(cfg: &ConnectionConfig) -> String {
    if database_manifest::entry(&cfg.db_type).is_some_and(|e| e.local_file) {
        if cfg.host.trim().is_empty() { ":memory:".to_string() } else { cfg.host.clone() }
    } else if let Some(url) = cfg.connection_string.as_deref().filter(|s| !s.trim().is_empty()) {
        without_url_password(url)
    } else if cfg.port == 0 {
        cfg.host.clone()
    } else {
        format!("{}:{}", cfg.host, cfg.port)
    }
}

/// Ways to connect to Tibero that an ordinary connection does not need.
fn render_tibero_options(ed: &ConnectionEditorState, cx: &App) -> impl IntoElement {
    let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
    let status = dbx_core::db::tibero::detect_runtime_status(
        Some(&text(&ed.tibero_lib_dir_input)),
        Some(&text(&ed.tibero_dsn_file_input)),
    );
    // With a driver host, both are paths on that computer and cannot be checked here.
    let notice = if !text(&ed.tibero_driver_host_input).is_empty() {
        Some((
            Status::Info,
            "Runs dbx-tibero-driver on the driver host over SSH, with your SSH keys or agent. The client library \
             folder is a folder on that host."
                .to_string(),
        ))
    } else {
        (!status.is_ready()).then(|| (Status::Warning, format!("{} {}", status.summary, status.guidance)))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(editor_row(
            "Tibero",
            Text::caption("Optional. Host, port and database are enough for a normal connection.")
                .tone(Tone::Secondary),
        ))
        .child(editor_row("DSN Alias", control_sized(Input::new(&ed.tibero_dsn_alias_input), ControlSize::Small, cx)))
        .child(file_path_field(
            "ed-browse-tbdsn",
            "DSN File (tbdsn.tbr)",
            &ed.tibero_dsn_file_input,
            "Select tbdsn.tbr file",
            cx,
        ))
        .child(editor_row(
            "Native Lib Dir",
            control_sized(Input::new(&ed.tibero_lib_dir_input), ControlSize::Small, cx),
        ))
        .child(editor_row(
            "Driver Host (SSH)",
            control_sized(Input::new(&ed.tibero_driver_host_input), ControlSize::Small, cx),
        ))
        .children(notice.map(|(kind, text)| Banner::new(kind, text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_database_uris_and_local_paths() {
        let pg = parse_connection_uri("postgres://ops:secret@pg.internal:5433/billing?sslmode=require").unwrap();
        assert_eq!(pg.db_type, DatabaseType::Postgres);
        assert_eq!(pg.host, "pg.internal");
        assert_eq!(pg.port, Some(5433));
        assert_eq!(pg.database.as_deref(), Some("billing"));
        assert_eq!(pg.username.as_deref(), Some("ops"));
        assert_eq!(pg.password.as_deref(), Some("secret"));
        assert!(pg.ssl);
        assert_eq!(pg.certificate_check, CertificateCheck::None);
        let strict = parse_connection_uri("postgres://o%40x:p%40ss%2F%25@h/d?sslmode=verify-full").unwrap();
        assert_eq!((strict.username.as_deref(), strict.password.as_deref()), (Some("o@x"), Some("p@ss/%")));
        assert!(strict.ssl && strict.certificate_check == CertificateCheck::Identity);
        let mongo = parse_connection_uri("mongodb://a,b:27018/app?replicaSet=rs0&tls=true").unwrap();
        assert_eq!((mongo.params.as_str(), mongo.ssl), ("replicaSet=rs0&tls=true", true));
        assert!(!parse_connection_uri("mongodb://h/app?replicaSet=rs0").unwrap().ssl);
        assert_eq!(parse_connection_uri("mysql://u:100%@h/d").unwrap().password.as_deref(), Some("100%"));

        let rd = parse_connection_uri("rediss://cache.internal:6380/0").unwrap();
        assert_eq!(rd.db_type, DatabaseType::Redis);
        assert!(rd.ssl);

        let sq = parse_connection_uri("sqlite:///tmp/analytics.db").unwrap();
        assert_eq!(sq.db_type, DatabaseType::Sqlite);
        assert_eq!(sq.host, "/tmp/analytics.db");
        for (uri, path) in [
            ("sqlite:////tmp/a%20b.db?mode=ro", "/tmp/a b.db"),
            ("sqlite:///C:/data/a.db", "C:/data/a.db"),
            ("sqlite://a.db", "a.db"),
        ] {
            assert_eq!(parse_connection_uri(uri).unwrap().host, path);
        }

        let tb = parse_connection_uri("tibero://tibero:pw@10.0.0.5:8629/TIBERO7").unwrap();
        assert_eq!(tb.db_type, DatabaseType::Tibero);
        assert_eq!(tb.host, "10.0.0.5");
        assert_eq!(tb.port, Some(8629));
        assert_eq!(tb.database.as_deref(), Some("TIBERO7"));

        assert!(parse_connection_uri("").is_err());
        assert!(parse_connection_uri("ftp://example.com").is_err());
    }

    #[gpui_kit::test]
    fn saving_a_connection_keeps_its_tunnel_credentials(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let saved: SshTunnelConfig = serde_json::from_value(serde_json::json!({
            "id": "hop", "name": "Bastion", "host": "bastion", "port": 2222, "user": "ops", "password": "s3cret",
            "key_path": "/keys/id", "key_passphrase": "phrase", "connect_timeout_secs": 42, "auth_method": "key+password"
        }))
        .expect("ssh config");
        let mut config = default_connection_config(DatabaseType::Postgres, "Orders");
        config.transport_layers = vec![TransportLayerConfig::Ssh(saved)];
        let editor = cx.update(|window, cx| ConnectionEditorState::from_config(&config, false, window, cx));

        let ssh = |config: &ConnectionConfig| match &config.transport_layers[0] {
            TransportLayerConfig::Ssh(ssh) => ssh.clone(),
            other => panic!("unexpected layer {other:?}"),
        };
        cx.update(|window, cx| {
            let kept = ssh(&editor.read(cx).build_config(cx));
            assert_eq!((kept.password.as_str(), kept.key_passphrase.as_str()), ("s3cret", "phrase"));
            assert_eq!((kept.port, kept.connect_timeout_secs, kept.auth_method.as_str()), (2222, 42, "key+password"));

            // A proxy comes in front of the SSH server and leaves it alone.
            editor.update(cx, |ed, cx| {
                ed.proxy.enabled = true;
                assert!(ed.validation_error(cx).is_some_and(|e| e.contains("proxy host")));
                ed.proxy.host_input.update(cx, |input, cx| input.set_value("proxy", window, cx));
                ed.proxy.port_input.update(cx, |input, cx| input.set_value("3128", window, cx));
                ed.proxy.secret_input.update(cx, |input, cx| input.set_value("pr0xy", window, cx));
                assert_eq!(ed.validation_error(cx), None);
            });
            let mut proxied = editor.read(cx).build_config(cx);
            let [TransportLayerConfig::Proxy(proxy), TransportLayerConfig::Ssh(hop)] = &proxied.transport_layers[..]
            else {
                panic!("unexpected layers {:?}", proxied.transport_layers.len());
            };
            assert_eq!((proxy.host.as_str(), proxy.port, proxy.password.as_str()), ("proxy", 3128, "pr0xy"));
            assert_eq!(hop, &kept);
            // Without "Save password" no secret of any layer reaches the disk.
            proxied.save_password = false;
            let stored = serde_json::to_string(&crate::app::storable_connection(&proxied)).expect("json");
            // Quoted, because "phrase" is also part of a field name.
            for secret in ["pr0xy", "s3cret", "phrase"] {
                assert!(!stored.contains(&format!("\"{secret}\"")), "{secret} was stored");
            }
            editor.update(cx, |ed, _| ed.proxy.enabled = false);

            // Turning the tunnel off must not forget how to turn it on again.
            editor.update(cx, |ed, _| ed.ssh_enabled = false);
            let off = ssh(&editor.read(cx).build_config(cx));
            assert!(!off.enabled && off.password == "s3cret");

            editor.update(cx, |ed, cx| {
                ed.port_input.update(cx, |input, cx| input.set_value("70000", window, cx));
            });
            assert!(editor.read(cx).validation_error(cx).is_some_and(|e| e.contains("70000")));
        });
    }

    #[gpui_kit::test]
    fn a_pasted_uri_leaves_nothing_of_the_previous_server(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let config = default_connection_config(DatabaseType::Postgres, "New PostgreSQL");
        let editor = cx.update(|window, cx| ConnectionEditorState::from_config(&config, true, window, cx));
        cx.update(|window, cx| {
            let mut paste = |uri: &str| {
                editor.update(cx, |ed, cx| {
                    ed.uri_input.update(cx, |input, cx| input.set_value(uri.to_string(), window, cx));
                    ed.apply_uri(window, cx);
                });
                let cfg = editor.read(cx).build_config(cx);
                (cfg.host, cfg.username, cfg.password, cfg.database)
            };
            let row = |host: &str, user: &str, password: &str, db: Option<&str>| {
                (host.to_string(), user.to_string(), password.to_string(), db.map(str::to_string))
            };
            assert_eq!(paste("postgres://ops:s3cret@one/billing"), row("one", "ops", "s3cret", Some("billing")));
            // The same account keeps the password that the URI leaves out.
            assert_eq!(paste("postgres://ops@one/audit"), row("one", "ops", "s3cret", Some("audit")));
            assert_eq!(paste("postgres://ops@two/audit"), row("two", "ops", "", Some("audit")));
            assert_eq!(paste("mysql://three"), row("three", "", "", None));
            assert_eq!(paste("sqlite:////tmp/a.db"), row("/tmp/a.db", "", "", None));
        });
    }

    /// The engine connects to the URL of such a connection, so the form must show and change it.
    #[gpui_kit::test]
    fn a_connection_saved_as_a_url_follows_the_form(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let mut config = default_connection_config(DatabaseType::MongoDb, "Cluster");
        config.connection_string = Some("mongodb://app:s%40fe@h1:1,h2:2/shop?replicaSet=rs0".into());
        assert!(!connection_subtitle(&config).contains("s%40fe"));
        cx.update(|window, cx| {
            let open = |config: &ConnectionConfig, window: &mut Window, cx: &mut App| {
                ConnectionEditorState::from_config(config, false, window, cx)
            };
            let editor = open(&config, window, cx);
            {
                let form = editor.read(cx);
                assert!(!form.uri_input.read(cx).value().contains("s%40fe"));
                assert_eq!(form.password_input.read(cx).value().as_ref(), "s@fe");
                assert_eq!(form.username_input.read(cx).value().as_ref(), "app");
            }
            // Nothing was edited: the same address, with the password in its own field too.
            let same = editor.read(cx).build_config(cx);
            assert_eq!(same, ConnectionConfig { password: "s@fe".into(), ..config.clone() });

            let set = |editor: &Entity<ConnectionEditorState>, text: &str, window: &mut Window, cx: &mut App| {
                let input = editor.read(cx).password_input.clone();
                input.update(cx, |input, cx| input.set_value(text.to_string(), window, cx));
                editor.read(cx).build_config(cx)
            };
            let url = |config: ConnectionConfig| config.connection_string.unwrap_or_default();
            assert_eq!(url(set(&editor, "new", window, cx)), "mongodb://app:new@h1:1,h2:2/shop?replicaSet=rs0");
            assert_eq!(url(set(&editor, "", window, cx)), "mongodb://app@h1:1,h2:2/shop?replicaSet=rs0");

            // Another server: the fields count from now on, with the parameters of the URL.
            let host = editor.read(cx).host_input.clone();
            host.update(cx, |input, cx| input.set_value("h3", window, cx));
            let moved = set(&editor, "new", window, cx);
            assert_eq!((moved.connection_string, moved.host.as_str(), moved.password.as_str()), (None, "h3", "new"));
            assert_eq!(moved.url_params.as_deref(), Some("replicaSet=rs0"));

            config.connection_string = Some("mongodb+srv://app:old@cluster.example/shop".into());
            let editor = open(&config, window, cx);
            let user = editor.read(cx).username_input.clone();
            user.update(cx, |input, cx| input.set_value("other", window, cx));
            assert!(url(set(&editor, "new", window, cx)).starts_with("mongodb+srv://other:new@cluster.example/shop"));
        });
    }
}
