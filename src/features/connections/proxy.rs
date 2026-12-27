//! The proxy or HTTP tunnel in front of a connection.

use dbx_core::models::connection::{
    ConnectionConfig, DatabaseType, HttpTunnelConfig, HttpTunnelProtocol, ProxyTunnelConfig, ProxyType,
    TransportLayerConfig,
};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{AnyElement, App, Entity, Window, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;
use uuid::Uuid;

use super::{ConnectionEditorState, editor_row, secret_field};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyKind {
    Proxy(ProxyType),
    Tunnel(HttpTunnelProtocol),
}

impl ProxyKind {
    /// The tunnel scripts of Navicat and SQLyog speak to MySQL only.
    fn choices(db_type: DatabaseType) -> &'static [Self] {
        const ALL: [ProxyKind; 5] = [
            ProxyKind::Proxy(ProxyType::Socks5),
            ProxyKind::Proxy(ProxyType::Http),
            ProxyKind::Tunnel(HttpTunnelProtocol::DbxTcp),
            ProxyKind::Tunnel(HttpTunnelProtocol::NavicatMysql),
            ProxyKind::Tunnel(HttpTunnelProtocol::SqlyogMysql),
        ];
        if db_type == DatabaseType::Mysql { &ALL } else { &ALL[..3] }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Proxy(ProxyType::Socks5) => "SOCKS5",
            Self::Proxy(ProxyType::Http) => "HTTP Proxy",
            Self::Tunnel(HttpTunnelProtocol::DbxTcp) => "HTTP Tunnel",
            Self::Tunnel(HttpTunnelProtocol::NavicatMysql) => "Navicat Script",
            Self::Tunnel(HttpTunnelProtocol::SqlyogMysql) => "SQLyog Script",
        }
    }
}

pub struct ProxyForm {
    pub enabled: bool,
    pub kind: ProxyKind,
    pub host_input: Entity<InputState>,
    pub port_input: Entity<InputState>,
    pub username_input: Entity<InputState>,
    pub url_input: Entity<InputState>,
    /// The password of a proxy or the token of a tunnel.
    pub secret_input: Entity<InputState>,
}

fn is_proxy(layer: &TransportLayerConfig) -> bool {
    matches!(layer, TransportLayerConfig::Proxy(_) | TransportLayerConfig::HttpTunnel(_))
}

impl ProxyForm {
    pub fn new(config: &ConnectionConfig, window: &mut Window, cx: &mut App) -> Self {
        let mut form = (false, ProxyKind::Proxy(ProxyType::Socks5), [const { String::new() }; 5]);
        match config.transport_layers.iter().find(|layer| is_proxy(layer)) {
            Some(TransportLayerConfig::Proxy(p)) => {
                let text = [p.host.clone(), p.port.to_string(), p.username.clone(), String::new(), p.password.clone()];
                form = (p.enabled, ProxyKind::Proxy(p.proxy_type), text);
            }
            Some(TransportLayerConfig::HttpTunnel(t)) => {
                let text = [String::new(), String::new(), String::new(), t.url.clone(), t.token.clone()];
                form = (t.enabled, ProxyKind::Tunnel(t.protocol), text);
            }
            _ => {}
        }
        let (enabled, kind, [host, port, username, url, secret]) = form;
        let mut input = |placeholder: &'static str, value: String, masked: bool| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(masked).default_value(value))
        };
        Self {
            enabled,
            kind,
            host_input: input("proxy.internal", host, false),
            port_input: input("1080", port, false),
            username_input: input("(optional)", username, false),
            url_input: input("https://example.com/tunnel.php", url, false),
            secret_input: input("(optional)", secret, true),
        }
    }

    pub fn validation_error(&self, db_type: DatabaseType, cx: &App) -> Option<String> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        if !self.enabled {
            return None;
        }
        if !ProxyKind::choices(db_type).contains(&self.kind) {
            return Some(format!("{} works with MySQL only. Choose another type of proxy.", self.kind.label()));
        }
        match self.kind {
            ProxyKind::Proxy(_) if text(&self.host_input).is_empty() => {
                Some("Enter the proxy host, or turn the proxy off.".into())
            }
            ProxyKind::Proxy(_) => {
                let port = text(&self.port_input);
                (!port.parse::<u16>().is_ok_and(|port| port > 0))
                    .then(|| format!("Proxy port must be a number from 1 to 65535, not \"{port}\"."))
            }
            ProxyKind::Tunnel(_) => {
                let url = text(&self.url_input);
                (!url.starts_with("http://") && !url.starts_with("https://"))
                    .then(|| "Enter the tunnel address, starting with http:// or https://.".into())
            }
        }
    }

    /// Applies the form to the first proxy layer. Settings the form does not show and all
    /// other layers stay as they were saved.
    pub fn apply(&self, layers: &mut Vec<TransportLayerConfig>, cx: &App) {
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let position = layers.iter().position(is_proxy);
        if !self.enabled {
            match position.and_then(|ix| layers.get_mut(ix)) {
                Some(TransportLayerConfig::Proxy(proxy)) => proxy.enabled = false,
                Some(TransportLayerConfig::HttpTunnel(tunnel)) => tunnel.enabled = false,
                _ => {}
            }
            return;
        }
        let saved = position.and_then(|ix| layers.get(ix)).cloned();
        let id = saved.as_ref().map(|layer| layer.id().to_string()).filter(|id| !id.is_empty());
        let id = id.unwrap_or_else(|| Uuid::new_v4().to_string());
        // Every field of both types has a default.
        fn blank<T: serde::de::DeserializeOwned>() -> T {
            serde_json::from_value(serde_json::json!({})).expect("every field has a default")
        }
        let mut layer = match self.kind {
            ProxyKind::Proxy(proxy_type) => {
                let mut proxy = match &saved {
                    Some(TransportLayerConfig::Proxy(proxy)) => proxy.clone(),
                    _ => blank::<ProxyTunnelConfig>(),
                };
                proxy.id = id;
                proxy.enabled = true;
                proxy.proxy_type = proxy_type;
                proxy.host = read(&self.host_input).trim().to_string();
                proxy.port = read(&self.port_input).trim().parse().unwrap_or(proxy.port);
                proxy.username = read(&self.username_input).trim().to_string();
                proxy.password = read(&self.secret_input);
                TransportLayerConfig::Proxy(proxy)
            }
            ProxyKind::Tunnel(protocol) => {
                let mut tunnel = match &saved {
                    Some(TransportLayerConfig::HttpTunnel(tunnel)) => tunnel.clone(),
                    _ => blank::<HttpTunnelConfig>(),
                };
                tunnel.id = id;
                tunnel.enabled = true;
                tunnel.protocol = protocol;
                tunnel.url = read(&self.url_input).trim().to_string();
                tunnel.token = read(&self.secret_input);
                TransportLayerConfig::HttpTunnel(tunnel)
            }
        };
        if saved.as_ref().is_some_and(|saved| *saved != layer) {
            // A shared tunnel profile would replace what was just entered.
            match &mut layer {
                TransportLayerConfig::Proxy(proxy) => proxy.profile_id.clear(),
                TransportLayerConfig::HttpTunnel(tunnel) => tunnel.profile_id.clear(),
                TransportLayerConfig::Ssh(_) => {}
            }
        }
        match position {
            Some(ix) => layers[ix] = layer,
            // The proxy is the first hop, also on the way to an SSH server.
            None => layers.insert(0, layer),
        }
    }
}

/// Where the traffic goes first, without any credential.
pub fn proxy_summary(config: &ConnectionConfig) -> Option<String> {
    config.transport_layers.iter().find_map(|layer| match layer {
        TransportLayerConfig::Proxy(p) if p.enabled => {
            Some(format!("{} {}:{}", ProxyKind::Proxy(p.proxy_type).label(), p.host, p.port))
        }
        TransportLayerConfig::HttpTunnel(t) if t.enabled => Some(ProxyKind::Tunnel(t.protocol).label().to_string()),
        _ => None,
    })
}

pub fn render_proxy_section(editor: &Entity<ConnectionEditorState>, cx: &App) -> AnyElement {
    let ed = editor.read(cx);
    let form = &ed.proxy;
    let field = |input: &Entity<InputState>| control_sized(Input::new(input), ControlSize::Small, cx);
    let choices = ProxyKind::choices(ed.db_type);
    let body = div().flex().flex_col().gap(px(8.0)).child(editor_row(
        "Use Proxy",
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(Switch::new("ed-proxy-on").accessibility_label("Use a proxy").checked(form.enabled).on_change({
                let editor = editor.clone();
                move |on, _, cx| {
                    editor.update(cx, |ed, cx| {
                        ed.proxy.enabled = on;
                        cx.notify();
                    });
                }
            }))
            .child(Text::caption("Reach the server through a proxy or an HTTP tunnel").tone(Tone::Secondary)),
    ));
    if !form.enabled {
        return body.into_any_element();
    }
    let body = body.child(editor_row(
        "Type",
        SegmentedControl::new("ed-proxy-kind")
            .size(ControlSize::Small)
            .options(choices.iter().map(|kind| kind.label()))
            .selected(choices.iter().position(|kind| *kind == form.kind).unwrap_or(0))
            .on_select({
                let editor = editor.clone();
                move |ix, window, cx| {
                    editor.update(cx, |ed, cx| {
                        let form = &mut ed.proxy;
                        // The password of a proxy is not the token of another server.
                        if matches!(form.kind, ProxyKind::Proxy(_)) != matches!(choices[ix], ProxyKind::Proxy(_)) {
                            form.secret_input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        form.kind = choices[ix];
                        cx.notify();
                    });
                }
            }),
    ));
    match form.kind {
        ProxyKind::Proxy(_) => body
            .child(editor_row(
                "Host Name",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().child(field(&form.host_input)))
                    .child(Text::caption("Port:").tone(Tone::Secondary))
                    .child(div().w(px(78.0)).child(field(&form.port_input))),
            ))
            .child(editor_row("User Name", field(&form.username_input)))
            .child(editor_row(
                "Password",
                secret_field(editor, "ed-proxy-password", "proxy password", &form.secret_input, cx),
            )),
        ProxyKind::Tunnel(protocol) => body
            .child(editor_row("Tunnel URL", field(&form.url_input)))
            // The scripts of Navicat and SQLyog take the account of the database instead.
            .when(protocol == HttpTunnelProtocol::DbxTcp, |d| {
                let token = secret_field(editor, "ed-tunnel-token", "token", &form.secret_input, cx);
                d.child(editor_row("Token", token))
            }),
    }
    .into_any_element()
}
