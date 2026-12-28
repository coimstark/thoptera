use std::sync::Arc;

use dbx_ai_provider::ai::{AiConfig, AiMessage, AiProvider};
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::text::TextView;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, ParentElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;
use tokio::sync::Notify;
use uuid::Uuid;

use crate::app::default_ai_config;
use crate::components::toast;
use crate::components::{ProviderIcon, disabled_dim};
use crate::features::explorer::ExplorerFamily;

pub const ASSISTANT_PROVIDERS: &[(AiProvider, &str)] = &[
    (AiProvider::Openai, "OpenAI"),
    (AiProvider::Claude, "Anthropic Claude"),
    (AiProvider::Gemini, "Google Gemini"),
    (AiProvider::Deepseek, "DeepSeek"),
    (AiProvider::Ollama, "Ollama (Local)"),
    (AiProvider::OpenaiCompatible, "OpenAI-Compatible"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownSegment {
    Prose(String),
    CodeBlock { lang: Option<String>, code: String },
}

/// Splits Markdown into non-overlapping prose and fenced code segments so every
/// SQL/code block renders once in a syntax-highlighted card instead of twice.
pub fn parse_markdown_segments(markdown: &str) -> Vec<MarkdownSegment> {
    let mut segments = Vec::new();
    let mut prose_lines: Vec<&str> = Vec::new();
    let mut in_fence = false;
    let mut fence_lang: Option<String> = None;
    let mut code_lines: Vec<&str> = Vec::new();

    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if let Some(after) = trimmed.strip_prefix("```") {
            if !in_fence {
                let prose = prose_lines.join("\n");
                if !prose.trim().is_empty() {
                    segments.push(MarkdownSegment::Prose(prose.trim().to_string()));
                }
                prose_lines.clear();
                let lang = after.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
                fence_lang = (!lang.is_empty()).then_some(lang);
                in_fence = true;
            } else {
                let code = code_lines.join("\n").trim().to_string();
                if !code.is_empty() {
                    segments.push(MarkdownSegment::CodeBlock { lang: fence_lang.take(), code });
                }
                code_lines.clear();
                fence_lang = None;
                in_fence = false;
            }
        } else if in_fence {
            code_lines.push(line);
        } else {
            prose_lines.push(line);
        }
    }

    if in_fence {
        let code = code_lines.join("\n").trim().to_string();
        if !code.is_empty() {
            segments.push(MarkdownSegment::CodeBlock { lang: fence_lang.take(), code });
        }
    } else {
        let prose = prose_lines.join("\n");
        if !prose.trim().is_empty() {
            segments.push(MarkdownSegment::Prose(prose.trim().to_string()));
        }
    }
    segments
}

#[derive(Clone, Debug)]
pub struct AssistantChatMessage {
    pub role: String,
    pub content: String,
    pub tools_used: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct AssistantConversation {
    pub id: String,
    pub title: String,
    pub messages: Vec<AssistantChatMessage>,
}

#[derive(Clone, Debug)]
pub struct PendingApprovalCard {
    pub approval_id: String,
    pub plugin_name: String,
    pub plugin_tool: String,
    pub connection_name: String,
    pub args_pretty: String,
}

pub struct AssistantState {
    pub session_id: String,
    pub connection_id: String,
    pub connection_label: String,
    pub database: String,
    pub db_type: Option<DatabaseType>,
    pub config: AiConfig,
    pub provider_idx: usize,
    pub config_expanded: bool,
    pub endpoint_input: Entity<InputState>,
    pub model_input: Entity<InputState>,
    pub api_key_input: Entity<InputState>,
    pub prompt_textarea: Entity<TextareaState>,
    pub conversations: Vec<AssistantConversation>,
    pub active_conv_ix: usize,
    pub messages: Vec<AssistantChatMessage>,
    pub streaming_buffer: String,
    pub active_tools: Vec<String>,
    pub cancel_notify: Option<Arc<Notify>>,
    pub pending_approval: Option<PendingApprovalCard>,
    pub streaming: bool,
    pub error: Option<String>,
}

impl AssistantState {
    pub fn new(
        connection_id: String,
        database: String,
        db_type: Option<DatabaseType>,
        config: AiConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let provider_idx = ASSISTANT_PROVIDERS
            .iter()
            .position(|(p, _)| std::mem::discriminant(p) == std::mem::discriminant(&config.provider))
            .unwrap_or(0);
        let endpoint_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Base URL (optional)");
            s.set_value(config.endpoint.clone(), window, cx);
            s
        });
        let model_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Model ID (e.g. gpt-4o-mini)");
            s.set_value(config.model.clone(), window, cx);
            s
        });
        let api_key_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("API Key (stored encrypted in DBX)").masked(true);
            s.set_value(config.api_key.clone(), window, cx);
            s
        });
        let prompt_textarea = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(2, 6).placeholder("Ask about schemas, indexes, or SQL…")
        });

        let init_conv = AssistantConversation {
            id: Uuid::new_v4().to_string(),
            title: "Current Session".to_string(),
            messages: Vec::new(),
        };

        Self {
            session_id: Uuid::new_v4().to_string(),
            connection_id,
            connection_label: String::new(),
            database,
            db_type,
            config,
            provider_idx,
            config_expanded: false,
            endpoint_input,
            model_input,
            api_key_input,
            prompt_textarea,
            conversations: vec![init_conv],
            active_conv_ix: 0,
            messages: Vec::new(),
            streaming_buffer: String::new(),
            active_tools: Vec::new(),
            cancel_notify: None,
            pending_approval: None,
            streaming: false,
            error: None,
        }
    }

    pub fn sync_connection(
        &mut self,
        connection_id: String,
        connection_label: String,
        database: String,
        db_type: DatabaseType,
    ) {
        self.connection_id = connection_id;
        self.connection_label = connection_label;
        self.database = database;
        self.db_type = Some(db_type);
    }

    pub fn clear_connection(&mut self) {
        self.connection_id.clear();
        self.connection_label.clear();
        self.database.clear();
        self.db_type = None;
    }

    pub fn start_new_conversation(&mut self, cx: &mut Context<Self>) {
        if let Some(cur) = self.conversations.get_mut(self.active_conv_ix) {
            cur.messages = self.messages.clone();
            if cur.title == "Current Session"
                && let Some(first_user) = cur.messages.iter().find(|m| m.role == "user")
            {
                let snippet: String = first_user.content.chars().take(34).collect();
                cur.title = if first_user.content.len() > 34 { format!("{snippet}…") } else { snippet };
            }
        }
        let next = AssistantConversation {
            id: Uuid::new_v4().to_string(),
            title: format!("Session {}", self.conversations.len() + 1),
            messages: Vec::new(),
        };
        self.conversations.push(next);
        self.active_conv_ix = self.conversations.len() - 1;
        self.session_id = Uuid::new_v4().to_string();
        self.messages.clear();
        self.streaming_buffer.clear();
        self.active_tools.clear();
        self.error = None;
        cx.notify();
    }

    pub fn switch_conversation(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.conversations.len() || ix == self.active_conv_ix {
            return;
        }
        if let Some(cur) = self.conversations.get_mut(self.active_conv_ix) {
            cur.messages = self.messages.clone();
        }
        self.active_conv_ix = ix;
        self.messages = self.conversations[ix].messages.clone();
        self.session_id = self.conversations[ix].id.clone();
        self.error = None;
        cx.notify();
    }

    pub fn select_provider(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((provider, _)) = ASSISTANT_PROVIDERS.get(idx) {
            self.provider_idx = idx;
            let mut next = default_ai_config(provider.clone());
            next.api_key = self.api_key_input.read(cx).value().to_string();
            let ep = next.endpoint.clone();
            let mdl = next.model.clone();
            self.config = next;
            self.endpoint_input.update(cx, |i, cx| i.set_value(ep, window, cx));
            self.model_input.update(cx, |i, cx| i.set_value(mdl, window, cx));
            cx.notify();
        }
    }

    pub fn snapshot_config(&self, cx: &App) -> AiConfig {
        let mut cfg = self.config.clone();
        cfg.endpoint = self.endpoint_input.read(cx).value().trim().to_string();
        cfg.model = self.model_input.read(cx).value().trim().to_string();
        cfg.api_key = self.api_key_input.read(cx).value().trim().to_string();
        cfg
    }

    pub fn ai_history(&self) -> Vec<AiMessage> {
        self.messages
            .iter()
            .filter_map(|m| {
                serde_json::from_value(serde_json::json!({
                    "role": m.role,
                    "content": m.content,
                }))
                .ok()
            })
            .collect()
    }
}

pub fn extract_sql_blocks(markdown: &str) -> Vec<String> {
    parse_markdown_segments(markdown)
        .into_iter()
        .filter_map(|seg| match seg {
            MarkdownSegment::CodeBlock { lang, code }
                if lang.as_deref().is_none_or(|l| l.eq_ignore_ascii_case("sql")) =>
            {
                Some(code)
            }
            _ => None,
        })
        .collect()
}

pub struct AssistantCallbacks {
    pub docked: bool,
    pub on_save_config: crate::features::UiFn1<AiConfig>,
    pub on_send: crate::features::UiFn1<String>,
    pub on_cancel: crate::features::UiFn,
    pub on_insert_sql: crate::features::UiFn1<String>,
    pub on_run_sql: crate::features::UiFn1<String>,
    pub on_resolve_approval: crate::features::UiFn2<String, bool>,
    pub on_toggle_dock: crate::features::UiFn,
}

#[allow(clippy::too_many_lines)]
pub fn render_assistant_view(
    asst: &Entity<AssistantState>,
    callbacks: AssistantCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let space = tokens.spacing;
    let mono = cx.prism().mono_font();
    let ty_mono = tokens.typography.mono;
    let st = asst.read(cx);
    let docked = callbacks.docked;
    let active_db_type = if st.connection_id.is_empty() { None } else { st.db_type };
    let has_active_conn = active_db_type.is_some();

    let conn_chip_label = if let Some(dt) = active_db_type {
        if !st.connection_label.is_empty() && !st.database.is_empty() {
            format!("{} · {}", st.connection_label, st.database)
        } else if !st.connection_label.is_empty() {
            st.connection_label.clone()
        } else if !st.database.is_empty() {
            format!("{} · {}", dt.as_str(), st.database)
        } else {
            dt.as_str().to_string()
        }
    } else {
        "No active connection".to_string()
    };

    let thread_menu = MenuButton::new(
        "asst-thread-menu",
        IconButton::new("asst-thread-btn", IconName::Clock, "Conversation history")
            .small()
            .variant(ButtonVariant::Ghost),
        {
            let asst_t = asst.clone();
            let convs: Vec<(usize, String, usize)> = st
                .conversations
                .iter()
                .enumerate()
                .map(|(i, conv)| (i, conv.title.clone(), conv.messages.len()))
                .collect();
            move |mut menu, _, _| {
                let asst_new = asst_t.clone();
                menu = menu.item(PopupMenuItem::new("New Conversation").on_click(move |_, _, cx| {
                    asst_new.update(cx, |s, cx| s.start_new_conversation(cx));
                }));
                if !convs.is_empty() {
                    menu = menu.separator();
                    for (ix, title, count) in &convs {
                        let asst_sw = asst_t.clone();
                        let i = *ix;
                        let lbl = if *count > 0 { format!("{title} ({count})") } else { title.clone() };
                        menu = menu.item(PopupMenuItem::new(lbl).on_click(move |_, _, cx| {
                            asst_sw.update(cx, |s, cx| s.switch_conversation(i, cx));
                        }));
                    }
                }
                menu
            }
        },
    );

    let asst_new_top = asst.clone();
    let asst_cfg_toggle = asst.clone();
    let on_toggle_dock = callbacks.on_toggle_dock.clone();

    let header = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(space.xs))
        .h(px(30.0))
        .px(px(space.sm))
        .bg(if docked { c.sidebar } else { c.surface }.hsla())
        .border_b_1()
        .border_color(c.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .min_w_0()
                .child(match active_db_type {
                    Some(dt) => ProviderIcon::new(dt).size(13.0).into_any_element(),
                    None => Icon::new(IconName::Unplug).size(13.0).tone(Tone::Tertiary).into_any_element(),
                })
                .child(Text::caption(conn_chip_label).tone(Tone::Secondary).truncate()),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(2.0))
                .child(
                    IconButton::new("asst-new-thread", IconName::Plus, "New conversation")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, _, cx| asst_new_top.update(cx, |s, cx| s.start_new_conversation(cx))),
                )
                .child(thread_menu)
                .child(
                    IconButton::new(
                        "asst-cfg-btn",
                        IconName::Settings,
                        if st.config_expanded { "Hide model settings" } else { "Model & API Key" },
                    )
                    .small()
                    .variant(ButtonVariant::Ghost)
                    .on_click(move |_, _, cx| {
                        asst_cfg_toggle.update(cx, |s, cx| {
                            s.config_expanded = !s.config_expanded;
                            cx.notify();
                        });
                    }),
                )
                .when(!docked, |d| {
                    d.child(
                        IconButton::new("asst-dock-toggle", IconName::PanelRight, "Dock to Right Sidebar")
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .on_click(move |_, window, cx| on_toggle_dock(window, cx)),
                    )
                }),
        );

    let asst_prov = asst.clone();
    let asst_snap = asst.clone();
    let on_save_cfg = callbacks.on_save_config.clone();
    let config_panel = st.config_expanded.then(|| {
        div()
            .flex_shrink_0()
            .p(px(space.sm))
            .bg(c.surface.hsla())
            .border_b_1()
            .border_color(c.separator.hsla())
            .flex()
            .flex_col()
            .gap(px(space.xs))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space.xs))
                    .child(
                        Picker::new("asst-provider", "Provider")
                            .size(ControlSize::Small)
                            .value_only()
                            .options(ASSISTANT_PROVIDERS.iter().map(|(_, l)| *l))
                            .selected(st.provider_idx)
                            .on_select(move |ix, window, cx| {
                                asst_prov.update(cx, |s, cx| s.select_provider(ix, window, cx));
                            }),
                    )
                    .child(div().flex_1().min_w_0().child(control_sized(
                        Input::new(&st.model_input),
                        ControlSize::Small,
                        cx,
                    ))),
            )
            .child(control_sized(Input::new(&st.endpoint_input), ControlSize::Small, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space.xs))
                    .child(div().flex_1().min_w_0().child(control_sized(
                        Input::new(&st.api_key_input),
                        ControlSize::Small,
                        cx,
                    )))
                    .child(Button::new("asst-save-cfg", "Save").primary().small().icon(IconName::Check).on_click(
                        move |_, window, cx| {
                            let cfg = asst_snap.read(cx).snapshot_config(cx);
                            on_save_cfg(cfg, window, cx);
                        },
                    )),
            )
    });

    let mut feed = div()
        .id("asst-feed-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .p(px(space.sm))
        .bg(if docked { c.sidebar } else { c.background }.hsla())
        .flex()
        .flex_col()
        .gap(px(space.sm));

    if st.messages.is_empty() && st.streaming_buffer.is_empty() {
        if let Some(dt) = active_db_type {
            let [s1, s2, s3]: [(&str, &str); 3] = match ExplorerFamily::for_db_type(dt) {
                ExplorerFamily::Relational => [
                    ("Summarize schema", "Summarize the tables and key relationships in this database."),
                    ("Inspect table relationships", "List foreign keys, primary keys, and key tables in this schema."),
                    ("Index health check", "Suggest missing indexes for foreign keys or slow filters."),
                ],
                ExplorerFamily::Redis => [
                    ("Inspect keyspace memory", "Summarize key prefixes, memory usage, and top key patterns."),
                    ("Check slow commands", "Inspect slowlog and latency spikes on this Redis instance."),
                    ("Analyze key TTL distribution", "Find keys missing TTLs or expiring soon."),
                ],
                ExplorerFamily::Document => [
                    ("Summarize collections", "List collections and summarize their primary document schemas."),
                    ("Sample document fields", "Inspect field types and nested arrays across collections."),
                    ("Index health check", "Suggest compound indexes for common collection filters."),
                ],
                ExplorerFamily::Vector => [
                    ("Summarize vector indexes", "List vector collections, dimensions, and distance metrics."),
                    ("Analyze payload filters", "Suggest payload indexes for hybrid vector searches."),
                    ("Inspect segment stats", "Check vector index status and optimizer health."),
                ],
                ExplorerFamily::KvAdmin => [
                    ("Summarize namespaces", "List key prefixes and active configuration namespaces."),
                    ("Compare cluster keys", "Inspect key revision history and lease utilization."),
                    ("Check health status", "Inspect cluster members and Raft leader status."),
                ],
                ExplorerFamily::Messaging => [
                    ("Summarize topics & queues", "List active topics, partition counts, and consumer groups."),
                    ("Inspect consumer lag", "Identify consumer groups with backlog or stalled offsets."),
                    ("Inspect message schema", "Summarize recent message headers and payload structure."),
                ],
            };
            let on_s1 = callbacks.on_send.clone();
            let on_s2 = callbacks.on_send.clone();
            let on_s3 = callbacks.on_send.clone();
            let (p1, p2, p3) = (s1.1, s2.1, s3.1);
            feed = feed
                .child(EmptyState::new(IconName::Sparkles, "Database Assistant").message(
                    "Ask schema questions, analyze slow queries, or generate SQL anchored to the active connection.",
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(space.xs))
                        .child(
                            Button::new("asst-chip-1", s1.0)
                                .outline()
                                .small()
                                .on_click(move |_, window, cx| on_s1(p1.into(), window, cx)),
                        )
                        .child(
                            Button::new("asst-chip-2", s2.0)
                                .outline()
                                .small()
                                .on_click(move |_, window, cx| on_s2(p2.into(), window, cx)),
                        )
                        .child(
                            Button::new("asst-chip-3", s3.0)
                                .outline()
                                .small()
                                .on_click(move |_, window, cx| on_s3(p3.into(), window, cx)),
                        ),
                );
        } else {
            feed = feed.child(
                EmptyState::new(IconName::Sparkles, "Database Assistant")
                    .message("Connect to a database to ask schema-aware questions, inspect objects, or generate SQL."),
            );
        }
    }

    for (ix, msg) in st.messages.iter().enumerate() {
        let is_user = msg.role == "user";
        if is_user {
            feed = feed.child(
                div()
                    .p(px(space.sm))
                    .rounded(px(tokens.geometry.radius_md))
                    .bg(c.accent_subtle.hsla())
                    .border_1()
                    .border_color(c.accent.with_alpha(0.25).hsla())
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(Text::caption("You").weight(prism_ui::tokens::Weight::SEMIBOLD).tone(Tone::Accent))
                    .child(Text::new(msg.content.clone()).role(TextRole::Subheadline)),
            );
            continue;
        }

        let segments = parse_markdown_segments(&msg.content);
        let mut msg_box = div().flex().flex_col().gap(px(space.xs)).when(!msg.tools_used.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(Icon::new(IconName::Wrench).size(12.0).tone(Tone::Tertiary))
                    .child(Text::caption(format!("Inspected: {}", msg.tools_used.join(", "))).tone(Tone::Tertiary)),
            )
        });

        for (seg_ix, seg) in segments.into_iter().enumerate() {
            match seg {
                MarkdownSegment::Prose(prose) => {
                    msg_box =
                        msg_box.child(TextView::markdown(("asst-prose", ix * 100 + seg_ix), prose).selectable(true));
                }
                MarkdownSegment::CodeBlock { lang, code } => {
                    let lang_label = lang.clone().unwrap_or_else(|| "sql".into());
                    let is_sql = lang_label.eq_ignore_ascii_case("sql");
                    let fenced = format!("```{lang_label}\n{code}\n```");
                    let on_ins = callbacks.on_insert_sql.clone();
                    let on_run = callbacks.on_run_sql.clone();
                    let code_i = code.clone();
                    let code_r = code.clone();
                    let code_c = code.clone();

                    let code_r_inner = (tokens.geometry.radius_md - 1.0).max(0.0);
                    msg_box = msg_box.child(
                        div()
                            .rounded(px(tokens.geometry.radius_md))
                            .bg(c.surface.hsla())
                            .border_1()
                            .border_color(c.border.hsla())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(4.0))
                                    .px(px(6.0))
                                    .py(px(4.0))
                                    .rounded_t(px(code_r_inner))
                                    .bg(c.surface_sunken.hsla())
                                    .border_b_1()
                                    .border_color(c.separator.hsla())
                                    .child(Badge::new(lang_label.to_ascii_uppercase()).status(Status::Info).plain())
                                    .child(
                                        div()
                                            .flex()
                                            .flex_shrink_0()
                                            .items_center()
                                            .gap(px(2.0))
                                            .child(
                                                IconButton::new(
                                                    ("asst-cp", ix * 100 + seg_ix),
                                                    IconName::Copy,
                                                    "Copy SQL",
                                                )
                                                .small()
                                                .variant(ButtonVariant::Ghost)
                                                .on_click(
                                                    move |_, window, cx| {
                                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                                            code_c.clone(),
                                                        ));
                                                        toast(window, cx, Status::Info, "SQL copied", None);
                                                    },
                                                ),
                                            )
                                            .when(is_sql, |d| {
                                                let ins_label = if docked { "Open" } else { "Open in Tab" };
                                                d.child(
                                                    Button::new(("asst-ins", ix * 100 + seg_ix), ins_label)
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::FileCode)
                                                        .on_click(move |_, window, cx| {
                                                            on_ins(code_i.clone(), window, cx);
                                                        }),
                                                )
                                                .child(
                                                    Button::new(("asst-run", ix * 100 + seg_ix), "Run")
                                                        .primary()
                                                        .small()
                                                        .icon(IconName::Play)
                                                        .on_click(move |_, window, cx| {
                                                            on_run(code_r.clone(), window, cx);
                                                        }),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                div().p(px(space.xs)).rounded_b(px(code_r_inner)).bg(c.code_background.hsla()).child(
                                    TextView::markdown(("asst-code", ix * 100 + seg_ix), fenced).selectable(true),
                                ),
                            ),
                    );
                }
            }
        }

        feed = feed.child(
            div()
                .p(px(space.sm))
                .rounded(px(tokens.geometry.radius_md))
                .bg(c.surface.hsla())
                .border_1()
                .border_color(c.border.hsla())
                .child(msg_box),
        );
    }

    if st.streaming {
        let tool_txt = if st.active_tools.is_empty() {
            "Thinking…".to_string()
        } else {
            format!("Running {}…", st.active_tools.join(", "))
        };
        feed = feed.child(
            div()
                .p(px(space.sm))
                .rounded(px(tokens.geometry.radius_md))
                .bg(c.surface.hsla())
                .border_1()
                .border_color(c.accent.hsla())
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(Text::caption(tool_txt).tone(Tone::Accent))
                .when(!st.streaming_buffer.is_empty(), |d| {
                    d.child(TextView::markdown("asst-stream-md", st.streaming_buffer.clone()))
                }),
        );
    }

    if let Some(app) = &st.pending_approval {
        let aid_yes = app.approval_id.clone();
        let aid_no = app.approval_id.clone();
        let on_res_yes = callbacks.on_resolve_approval.clone();
        let on_res_no = callbacks.on_resolve_approval.clone();
        feed = feed.child(
            div()
                .p(px(space.sm))
                .rounded(px(tokens.geometry.radius_md))
                .bg(c.surface.hsla())
                .border_1()
                .border_color(c.warning.base.hsla())
                .flex()
                .flex_col()
                .gap(px(space.xs))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(space.xs))
                        .child(Badge::new("Approval Required").status(Status::Warning))
                        .child(Text::caption(format!(
                            "{} · {} on {}",
                            app.plugin_name, app.plugin_tool, app.connection_name
                        ))),
                )
                .child(
                    div()
                        .font_family(mono)
                        .text_size(px(ty_mono.size))
                        .text_color(c.text_secondary.hsla())
                        .child(app.args_pretty.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(space.xs))
                        .child(
                            Button::new("asst-approve", "Approve Tool")
                                .primary()
                                .small()
                                .on_click(move |_, window, cx| on_res_yes(aid_yes.clone(), true, window, cx)),
                        )
                        .child(
                            Button::new("asst-deny", "Deny")
                                .ghost()
                                .small()
                                .on_click(move |_, window, cx| on_res_no(aid_no.clone(), false, window, cx)),
                        ),
                ),
        );
    }

    if let Some(err) = &st.error {
        feed = feed.child(Banner::new(Status::Danger, err.clone()));
    }

    let p_ta = st.prompt_textarea.clone();
    let on_send = callbacks.on_send.clone();
    let on_cancel = callbacks.on_cancel.clone();
    let composer =
        div().flex_shrink_0().p(px(space.sm)).bg(if docked { c.sidebar } else { c.background }.hsla()).child(
            div()
                .p(px(6.0))
                .rounded(px(tokens.geometry.radius_md))
                .bg(c.surface.hsla())
                .border_1()
                .border_color(c.border.hsla())
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    Textarea::new(&st.prompt_textarea)
                        .h(px(if docked { 56.0 } else { 72.0 }))
                        .readonly(!has_active_conn),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            div().flex().items_center().gap(px(4.0)).min_w_0().child(
                                Text::caption(if !has_active_conn {
                                    "Connect first".to_string()
                                } else if st.config.model.is_empty() {
                                    "Model".to_string()
                                } else {
                                    st.config.model.clone()
                                })
                                .tone(Tone::Tertiary)
                                .truncate(),
                            ),
                        )
                        .when(st.streaming, |d| {
                            d.child(
                                Button::new("asst-stop", "Stop")
                                    .destructive()
                                    .small()
                                    .icon(IconName::Square)
                                    .on_click(move |_, window, cx| on_cancel(window, cx)),
                            )
                        })
                        .when(!st.streaming, |d| {
                            d.child(disabled_dim(
                                !has_active_conn,
                                Button::new("asst-send", "Ask")
                                    .primary()
                                    .small()
                                    .disabled(!has_active_conn)
                                    .icon(IconName::Send)
                                    .on_click(move |_, window, cx| {
                                        if !has_active_conn {
                                            return;
                                        }
                                        let txt = p_ta.read(cx).value().trim().to_string();
                                        if !txt.is_empty() {
                                            p_ta.update(cx, |ta, cx| ta.set_value("", window, cx));
                                            on_send(txt, window, cx);
                                        }
                                    }),
                            ))
                        }),
                ),
        );

    div()
        .id("assistant-shell")
        .size_full()
        .bg(if docked { c.sidebar } else { c.background }.hsla())
        .flex()
        .flex_col()
        .child(header)
        .when_some(config_panel, |d, p| d.child(p))
        .child(feed)
        .child(composer)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fenced_sql_once_without_prose_duplication() {
        let md = "Here is the query against `public.invoices`:\n```sql\nSELECT id, amount_usd FROM public.invoices\nWHERE status <> 'paid'\n  AND issued_at >= NOW() - INTERVAL '30 days';\n```\nOrdered descending by amount.";
        let segments = parse_markdown_segments(md);
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0], MarkdownSegment::Prose("Here is the query against `public.invoices`:".into()));
        match &segments[1] {
            MarkdownSegment::CodeBlock { lang, code } => {
                assert_eq!(lang.as_deref(), Some("sql"));
                assert!(code.contains("INTERVAL '30 days'"));
                assert!(code.contains("status <> 'paid'"));
            }
            other => panic!("expected CodeBlock, got {other:?}"),
        }
        assert_eq!(segments[2], MarkdownSegment::Prose("Ordered descending by amount.".into()));
        let sql_blocks = extract_sql_blocks(md);
        assert_eq!(sql_blocks.len(), 1);
    }

    #[gpui_kit::test]
    fn disconnected_assistant_never_fabricates_postgres_context(cx: &mut gpui_kit::TestAppContext) {
        let win = cx.add_empty_window();
        let st_ent = win.update(|window, cx| {
            prism_ui::init(Default::default(), cx);
            cx.new(|cx| {
                AssistantState::new(
                    String::new(),
                    String::new(),
                    None,
                    default_ai_config(AiProvider::Openai),
                    window,
                    cx,
                )
            })
        });
        cx.read(|cx| {
            let st = st_ent.read(cx);
            assert!(st.connection_id.is_empty());
            assert!(st.connection_label.is_empty());
            assert!(st.database.is_empty());
            assert!(st.db_type.is_none());
        });

        st_ent.update(cx, |st, _| {
            st.sync_connection("pg-1".into(), "Billing".into(), "billing".into(), DatabaseType::Postgres);
            assert_eq!(st.db_type, Some(DatabaseType::Postgres));
            st.clear_connection();
            assert!(st.connection_id.is_empty());
            assert!(st.connection_label.is_empty());
            assert!(st.database.is_empty());
            assert!(st.db_type.is_none());
        });
    }
}
