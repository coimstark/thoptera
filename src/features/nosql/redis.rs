use std::collections::{BTreeMap, HashSet};

use dbx_drivers::db::redis_driver::{ListPushSide, RedisDatabaseInfo, RedisKeyInfo, RedisValue, RedisValueData};
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, InteractiveElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;

use crate::app::{DecodedRedisBlob, NewRedisValue, decode_redis_blob, redis_key_name};
use crate::components::{DialogField, NavIcon, NavIconKind, disabled_dim, field_dialog, toast};

#[derive(Clone, Debug)]
pub enum RedisTreeRow {
    Folder { prefix: String, label: String, count: usize },
    Key(RedisKeyInfo, usize), // (key, indent depth)
}

/// Groups Redis keys by delimiter (`:`) into collapsible namespace folders for Tree View.
pub fn build_redis_namespace_tree(
    keys: &[RedisKeyInfo],
    expanded: &HashSet<String>,
    delimiter: char,
) -> Vec<RedisTreeRow> {
    let mut grouped: BTreeMap<String, Vec<RedisKeyInfo>> = BTreeMap::new();
    let mut ungrouped: Vec<RedisKeyInfo> = Vec::new();
    for k in keys {
        if let Some((prefix, _)) = k.key_display.split_once(delimiter) {
            grouped.entry(prefix.to_string()).or_default().push(k.clone());
        } else {
            ungrouped.push(k.clone());
        }
    }
    let mut rows = Vec::new();
    for (prefix, group) in grouped {
        let count = group.len();
        rows.push(RedisTreeRow::Folder { prefix: prefix.clone(), label: format!("{prefix}{delimiter}*"), count });
        if expanded.contains(&prefix) {
            for k in group {
                rows.push(RedisTreeRow::Key(k, 1));
            }
        }
    }
    for k in ungrouped {
        rows.push(RedisTreeRow::Key(k, 0));
    }
    rows
}

pub struct RedisWorkbenchState {
    pub connection_id: String,
    pub read_only: bool,
    pub selected_db: u32,
    pub databases: Vec<RedisDatabaseInfo>,
    pub pattern_input: Entity<InputState>,
    pub pattern: String,
    pub type_filter: usize,
    pub tree_view: bool,
    pub expanded_namespaces: HashSet<String>,
    pub value_format: usize, // 0 = JSON/Auto, 1 = Unicode, 2 = Hex
    pub cursor: u64,
    pub keys: Vec<RedisKeyInfo>,
    pub selected_key: Option<String>,
    pub selected_value: Option<RedisValue>,
    pub value_editor: Entity<EditorState>,
    /// The text of the editor as it was read or saved last.
    saved_text: String,
    pub value_is_json: bool,
    pub binary_preview: Option<(usize, String)>,
    pub ttl_input: Entity<InputState>,
    pub new_key_open: bool,
    pub new_key_type: usize,
    pub new_key_name_input: Entity<InputState>,
    pub new_key_val_input: Entity<InputState>,
    pub hash_field_input: Entity<InputState>,
    pub hash_val_input: Entity<InputState>,
    pub list_val_input: Entity<InputState>,
    pub set_member_input: Entity<InputState>,
    pub zset_score_input: Entity<InputState>,
    pub zset_member_input: Entity<InputState>,
    pub stream_entry_input: Entity<InputState>,
    pub cli_input: Entity<InputState>,
    pub cli_output: Vec<String>,
    pub slowlog: Vec<serde_json::Value>,
    pub active_tab: usize, // 0=Key Browser, 1=CLI Console, 2=Slowlog
    pub loading: bool,
    pub error: Option<String>,
    _subs: Vec<Subscription>,
}

impl RedisWorkbenchState {
    pub fn new(connection_id: String, read_only: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pattern_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Pattern (e.g. session:*)");
            s.set_value("*", window, cx);
            s
        });
        let value_editor = crate::theme::code_editor_no_fold("text", "", window, cx);
        let ttl_input = cx.new(|cx| InputState::new(window, cx).placeholder("TTL sec (-1 persist)"));
        let new_key_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("New key (e.g. session:usr_200)"));
        let new_key_val_input = cx.new(|cx| InputState::new(window, cx).placeholder("Initial value or field=value"));
        let hash_field_input = cx.new(|cx| InputState::new(window, cx).placeholder("Field"));
        let hash_val_input = cx.new(|cx| InputState::new(window, cx).placeholder("Value"));
        let list_val_input = cx.new(|cx| InputState::new(window, cx).placeholder("List item value"));
        let set_member_input = cx.new(|cx| InputState::new(window, cx).placeholder("Set member"));
        let zset_score_input = cx.new(|cx| InputState::new(window, cx).placeholder("Score (e.g. 1.0)"));
        let zset_member_input = cx.new(|cx| InputState::new(window, cx).placeholder("Member"));
        let stream_entry_input = cx.new(|cx| InputState::new(window, cx).placeholder("event=login user=104"));
        let cli_input = cx.new(|cx| InputState::new(window, cx).placeholder("PING | DBSIZE | INFO memory"));

        let s1 = cx.subscribe(&pattern_input, |this, inp, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                this.pattern = inp.read(cx).value().to_string();
                cx.notify();
            }
        });

        Self {
            connection_id,
            read_only,
            selected_db: 0,
            databases: Vec::new(),
            pattern_input,
            pattern: "*".into(),
            type_filter: 0,
            tree_view: false,
            expanded_namespaces: HashSet::new(),
            value_format: 0,
            cursor: 0,
            keys: Vec::new(),
            selected_key: None,
            selected_value: None,
            value_editor,
            saved_text: String::new(),
            value_is_json: false,
            binary_preview: None,
            ttl_input,
            new_key_open: false,
            new_key_type: 0,
            new_key_name_input,
            new_key_val_input,
            hash_field_input,
            hash_val_input,
            list_val_input,
            set_member_input,
            zset_score_input,
            zset_member_input,
            stream_entry_input,
            cli_input,
            cli_output: Vec::new(),
            slowlog: Vec::new(),
            active_tab: 0,
            loading: false,
            error: None,
            _subs: vec![s1],
        }
    }

    /// The key is chosen from here on, though its value is still being read. What the one before
    /// showed is gone, so that nothing can be done to it by mistake.
    pub fn choose_key(&mut self, key: String, cx: &mut Context<Self>) {
        self.selected_key = Some(key);
        self.selected_value = None;
        self.error = None;
        cx.notify();
    }

    /// Whether this is what the user looks at. An answer that comes later is for nobody.
    pub fn shows(&self, db: u32, key: &str) -> bool {
        self.selected_db == db && self.selected_key.as_deref() == Some(key)
    }

    /// Populates typed editors/controls cleanly when a key is loaded or updated in fixtures.
    pub fn set_selected_value(&mut self, val: Option<RedisValue>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_key = val.as_ref().map(|v| v.key_raw.clone());
        self.binary_preview = None;
        self.value_is_json = false;

        if let Some(v) = &val {
            let ttl_str = if v.ttl < 0 { String::new() } else { v.ttl.to_string() };
            self.ttl_input.update(cx, |i, cx| i.set_value(ttl_str, window, cx));

            match &v.data {
                RedisValueData::String { content, .. } => match decode_redis_blob(content) {
                    DecodedRedisBlob::Utf8(text) => {
                        let pretty = pretty_json_if_valid(&text);
                        let is_json = pretty.is_some();
                        let display = pretty.unwrap_or(text);
                        self.value_is_json = is_json;
                        self.value_editor = crate::theme::code_editor_no_fold(
                            if is_json { "json" } else { "text" },
                            display,
                            window,
                            cx,
                        );
                    }
                    DecodedRedisBlob::Binary { bytes_len, hex_preview } => {
                        self.binary_preview = Some((bytes_len, hex_preview));
                        self.value_editor = crate::theme::code_editor_no_fold("text", "", window, cx);
                    }
                },
                RedisValueData::Json { value } => {
                    self.value_is_json = true;
                    let pretty = pretty_json_if_valid(value).unwrap_or_else(|| value.clone());
                    self.value_editor = crate::theme::code_editor_no_fold("json", pretty, window, cx);
                }
                _ => {
                    self.value_editor = crate::theme::code_editor_no_fold("text", "", window, cx);
                }
            }
        } else {
            self.value_editor = crate::theme::code_editor_no_fold("text", "", window, cx);
        }

        self.saved_text = self.value_editor.read(cx).value().to_string();
        self.selected_value = val;
        cx.notify();
    }

    /// `text` arrived at the server, which now holds `value`. The editor and its cursor stay as they are.
    pub fn keep_saved_value(&mut self, value: RedisValue, text: String, cx: &mut Context<Self>) {
        self.selected_value = Some(value);
        self.saved_text = text;
        cx.notify();
    }

    /// Whether the editor holds something that the server does not. The layout of JSON is no change.
    pub fn has_unsaved_value(&self, cx: &App) -> bool {
        let text = self.value_editor.read(cx).value();
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).ok();
        self.selected_value.is_some()
            && text.as_ref() != self.saved_text
            && json(&text).is_none_or(|now| json(&self.saved_text) != Some(now))
    }
}

pub struct RedisWorkbenchCallbacks {
    pub on_select_db: crate::features::UiFn1<u32>,
    pub on_scan: crate::features::UiFn2<u32, String>,
    pub on_select_key: crate::features::UiFn2<u32, String>,
    pub on_save_string: crate::features::UiFn3<u32, String, String>,
    pub on_save_json: crate::features::UiFn3<u32, String, String>,
    pub on_set_ttl: crate::features::UiFn3<u32, String, i64>,
    pub on_create_key: crate::features::UiFn3<u32, String, NewRedisValue>,
    pub on_rename_key: crate::features::UiFn3<u32, String, String>,
    pub on_delete_key: crate::features::UiFn2<u32, String>,
    pub on_hash_set: crate::features::UiFn3<u32, String, (String, String)>,
    pub on_hash_del: crate::features::UiFn3<u32, String, String>,
    pub on_list_push: crate::features::UiFn3<u32, String, (String, ListPushSide)>,
    pub on_list_remove: crate::features::UiFn3<u32, String, i64>,
    pub on_set_add: crate::features::UiFn3<u32, String, String>,
    pub on_set_remove: crate::features::UiFn3<u32, String, String>,
    pub on_zadd: crate::features::UiFn3<u32, String, (f64, String)>,
    pub on_zrem: crate::features::UiFn3<u32, String, String>,
    pub on_stream_add: crate::features::UiFn3<u32, String, Vec<(String, String)>>,
    pub on_exec_cli: crate::features::UiFn2<u32, String>,
    pub on_load_slowlog: crate::features::UiFn,
}

#[allow(clippy::too_many_lines)]
pub fn render_redis_workbench(
    rd: &Entity<RedisWorkbenchState>,
    callbacks: RedisWorkbenchCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = crate::theme::NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let mono = cx.prism().mono_font();
    let ty_mono = tokens.typography.mono;
    let st = rd.read(cx);
    let current_db = st.selected_db;
    let current_pat = st.pattern_input.read(cx).value().to_string();

    let on_scan = callbacks.on_scan.clone();

    let db_choices: Vec<(u32, Option<u64>)> = if st.databases.is_empty() {
        (0..4).map(|d| (d, None)).collect()
    } else {
        st.databases.iter().map(|d| (d.db, d.keys)).collect()
    };

    let db_menu = MenuButton::new(
        "rd-db-menu",
        Button::new("rd-db-btn", format!("db{current_db}")).outline().small().icon(IconName::Database),
        {
            let on_sel_db = callbacks.on_select_db.clone();
            let choices = db_choices.clone();
            move |mut menu, _, _| {
                for &(db_ix, count) in &choices {
                    let label = match count {
                        Some(n) => format!("db{db_ix} ({n} keys)"),
                        None => format!("db{db_ix}"),
                    };
                    let cb = on_sel_db.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| cb(db_ix, window, cx)));
                }
                menu
            }
        },
    );

    let on_load_slow = callbacks.on_load_slowlog.clone();

    let header = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .h(px(32.0))
        .gap(px(space.xs))
        .px(px(10.0))
        .bg(pal.toolbar_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space.xs))
                .child(db_menu)
                .child(
                    Picker::new("rd-type-filter-top", "Type")
                        .size(ControlSize::Small)
                        .value_only()
                        .options(["All Types", "String", "Hash", "List", "Set", "ZSet", "Stream"])
                        .selected(st.type_filter)
                        .on_select({
                            let rd = rd.clone();
                            move |ix, _, cx| {
                                rd.update(cx, |s, cx| {
                                    s.type_filter = ix;
                                    cx.notify();
                                });
                            }
                        }),
                )
                .child(
                    IconButton::new(
                        "rd-view-toggle",
                        if st.tree_view { IconName::List } else { IconName::Folder },
                        if st.tree_view { "Switch to Flat List" } else { "Switch to Namespace Tree" },
                    )
                    .small()
                    .variant(ButtonVariant::Ghost)
                    .selected(st.tree_view)
                    .on_click({
                        let rd = rd.clone();
                        move |_, _, cx| {
                            rd.update(cx, |s, cx| {
                                s.tree_view = !s.tree_view;
                                if s.tree_view && s.expanded_namespaces.is_empty() {
                                    for k in &s.keys {
                                        if let Some((prefix, _)) = k.key_display.split_once(':') {
                                            s.expanded_namespaces.insert(prefix.to_string());
                                        }
                                    }
                                }
                                cx.notify();
                            });
                        }
                    }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .max_w(px(320.0))
                .min_w_0()
                .items_center()
                .gap(px(space.xs))
                .child(
                    div().flex_1().min_w_0().child(control_sized(
                        Input::new(&st.pattern_input)
                            .prefix(Icon::new(IconName::Search).size(12.5).tone(Tone::Secondary))
                            .cleanable(true),
                        ControlSize::Small,
                        cx,
                    )),
                )
                .child(
                    Button::new("rd-scan-btn", "Scan")
                        .primary()
                        .small()
                        .loading(st.loading)
                        .on_click(move |_, window, cx| on_scan(current_db, current_pat.clone(), window, cx)),
                ),
        );

    let body: AnyElement = match st.active_tab {
        0 => render_key_browser(rd, &callbacks, mono, ty_mono.size, cx),
        1 => {
            let cli_inp = st.cli_input.clone();
            let on_exec = callbacks.on_exec_cli.clone();
            let read_only = st.read_only;
            div()
                .flex_1()
                .min_h_0()
                .p(px(space.md))
                .flex()
                .flex_col()
                .gap(px(space.sm))
                .child(
                    div().flex_1().min_h_0().child(
                        TerminalFrame::new("rd-cli-term", format!("RESP Console · db{current_db}"))
                            .running(!st.cli_output.is_empty())
                            .children(if st.cli_output.is_empty() {
                                vec![
                                    Text::new("Run Redis commands such as PING, DBSIZE, SCAN 0, or INFO memory.")
                                        .tone(Tone::Secondary)
                                        .into_any_element(),
                                ]
                            } else {
                                st.cli_output
                                    .iter()
                                    .map(|line| {
                                        div()
                                            .pb(px(2.0))
                                            .child(audited_text(div().text_color(c.text.hsla()), line.clone()))
                                            .into_any_element()
                                    })
                                    .collect()
                            }),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(space.xs))
                        .child(div().flex_1().min_w_0().child(control_sized(
                            Input::new(&st.cli_input),
                            ControlSize::Medium,
                            cx,
                        )))
                        .child(Button::new("rd-cli-run", "Execute").primary().small().disabled(read_only).on_click(
                            move |_, window, cx| {
                                let cmd = cli_inp.read(cx).value().to_string();
                                if read_only && is_redis_write_command(&cmd) {
                                    toast(
                                        window,
                                        cx,
                                        Status::Warning,
                                        "Read-only policy active",
                                        Some("Write commands are blocked on this connection.".into()),
                                    );
                                    return;
                                }
                                on_exec(current_db, cmd, window, cx);
                            },
                        )),
                )
                .into_any_element()
        }
        _ => render_slowlog_tab(&st.slowlog, cx),
    };

    let can_del_key = !st.read_only && st.selected_value.is_some();
    let sel_key_del = st.selected_key.clone();
    let sel_disp_del = st.selected_value.as_ref().map(|v| v.key_display.clone()).unwrap_or_default();
    let rd_add_btn = rd.clone();
    let on_del_bar = callbacks.on_delete_key.clone();
    let on_scan_ref = callbacks.on_scan.clone();
    let on_scan_more = callbacks.on_scan.clone();
    let pat_ref = st.pattern.clone();
    let pat_more = st.pattern.clone();
    let ro = st.read_only;

    let new_key_bar: Option<AnyElement> = if st.new_key_open && !ro {
        let kn = st.new_key_name_input.clone();
        let kv = st.new_key_val_input.clone();
        let on_create = callbacks.on_create_key.clone();
        let rd_close = rd.clone();
        let rd_type = rd.clone();
        let k_type = st.new_key_type;
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(space.xs))
                .px(px(10.0))
                .py(px(6.0))
                .bg(c.surface.hsla())
                .border_b_1()
                .border_color(pal.separator.hsla())
                .child(
                    Picker::new("rd-new-type", "Type")
                        .size(ControlSize::Small)
                        .value_only()
                        .options(["String", "Hash", "List", "Set", "ZSet"])
                        .selected(k_type)
                        .on_select(move |ix, _, cx| {
                            rd_type.update(cx, |s, cx| {
                                s.new_key_type = ix;
                                cx.notify();
                            });
                        }),
                )
                .child(div().w(px(200.0)).child(control_sized(
                    Input::new(&st.new_key_name_input),
                    ControlSize::Small,
                    cx,
                )))
                .child(div().flex_1().min_w_0().child(control_sized(
                    Input::new(&st.new_key_val_input),
                    ControlSize::Small,
                    cx,
                )))
                .child(Button::new("rd-create-key", "Create Key").primary().small().on_click(move |_, window, cx| {
                    let key = kn.read(cx).value().trim().to_string();
                    let val = kv.read(cx).value().to_string();
                    if key.is_empty() {
                        return;
                    }
                    let val = match k_type {
                        1 => {
                            let (f, v) = val.split_once('=').unwrap_or(("field", val.as_str()));
                            NewRedisValue::HashField(f.to_owned(), v.to_owned())
                        }
                        2 => NewRedisValue::ListItem(val),
                        3 => NewRedisValue::SetMember(val),
                        4 => NewRedisValue::ScoredMember(val),
                        _ => NewRedisValue::Text(val),
                    };
                    on_create(current_db, key, val, window, cx);
                    rd_close.update(cx, |s, cx| {
                        s.new_key_open = false;
                        cx.notify();
                    });
                }))
                .child(Button::new("rd-cancel-new-key", "Cancel").ghost().small().on_click({
                    let rd_c = rd.clone();
                    move |_, _, cx| {
                        rd_c.update(cx, |s, cx| {
                            s.new_key_open = false;
                            cx.notify();
                        });
                    }
                }))
                .into_any_element(),
        )
    } else {
        None
    };

    let bottom_bar = div()
        .id("redis-navicat-bottom-bar")
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .h(px(30.0))
        .px(px(10.0))
        .gap(px(8.0))
        .bg(pal.toolbar_bg.hsla())
        .border_t_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(disabled_dim(
                    ro,
                    div()
                        .id("rd-bottom-add")
                        .role(Role::Button)
                        .aria_label("New Key")
                        .test_support()
                        .size(px(22.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!ro, |d| {
                            d.cursor_pointer().hover(move |s| s.bg(pal.hover_bg.hsla())).on_click(
                                move |_, window, cx| {
                                    rd_add_btn.update(cx, |s, cx| {
                                        s.new_key_open = !s.new_key_open;
                                        s.new_key_val_input.update(cx, |value, cx| value.set_value("", window, cx));
                                        s.new_key_name_input.update(cx, |name, cx| {
                                            name.set_value("", window, cx);
                                            name.focus(window, cx);
                                        });
                                        cx.notify();
                                    });
                                },
                            )
                        })
                        .tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(if ro {
                                "New Key (Read-only)"
                            } else {
                                "New Key"
                            })
                            .build(w, cx)
                        })
                        .child(NavIcon::new(NavIconKind::AddRow).size(14.0)),
                ))
                .child(disabled_dim(
                    !can_del_key,
                    div()
                        .id("rd-bottom-del")
                        .size(px(22.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(can_del_key, |d| {
                            d.cursor_pointer().hover(move |s| s.bg(pal.hover_bg.hsla())).on_click(
                                move |_, window, cx| {
                                    if let Some(k_raw) = sel_key_del.clone() {
                                        let disp =
                                            if sel_disp_del.is_empty() { k_raw.clone() } else { sel_disp_del.clone() };
                                        let on_d = on_del_bar.clone();
                                        confirm(
                                            window,
                                            cx,
                                            "Delete Redis Key",
                                            format!("Permanently delete key \"{disp}\" from db{current_db}?"),
                                            "Delete",
                                            true,
                                            move |window, cx| on_d(current_db, k_raw.clone(), window, cx),
                                        );
                                    }
                                },
                            )
                        })
                        .tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(if ro {
                                "Delete Key (Read-only)"
                            } else {
                                "Delete Selected Key"
                            })
                            .build(w, cx)
                        })
                        .child(NavIcon::new(NavIconKind::DeleteRow).size(14.0)),
                ))
                .child(div().w(px(1.0)).h(px(14.0)).bg(pal.separator.hsla()))
                .child(
                    div()
                        .id("rd-bottom-refresh")
                        .cursor_pointer()
                        .size(px(22.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(pal.hover_bg.hsla()))
                        .on_click(move |_, window, cx| on_scan_ref(current_db, pat_ref.clone(), window, cx))
                        .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Refresh Keys").build(w, cx))
                        .child(NavIcon::new(NavIconKind::Refresh).size(14.0)),
                )
                .child(
                    Button::new("rd-bottom-fetch", "Fetch More")
                        .ghost()
                        .small()
                        .disabled(st.loading)
                        .on_click(move |_, window, cx| on_scan_more(current_db, pat_more.clone(), window, cx)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(ro, |d| d.child(Badge::new("Read-only").status(Status::Neutral).plain()))
                .child(
                    SegmentedControl::new("redis-tabs")
                        .option("Keys")
                        .option("CLI")
                        .option("Slowlog")
                        .selected(st.active_tab)
                        .on_select({
                            let rd = rd.clone();
                            let on_slow = on_load_slow;
                            move |ix, window, cx| {
                                rd.update(cx, |s, cx| {
                                    s.active_tab = ix;
                                    cx.notify();
                                });
                                if ix == 2 {
                                    on_slow(window, cx);
                                }
                            }
                        }),
                )
                .child(Text::caption(format!("{} keys · db{current_db}", st.keys.len())).tone(Tone::Secondary)),
        );

    div()
        .id("redis-workbench-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(header)
        .when_some(new_key_bar, |d, bar| d.child(bar))
        .when_some(st.error.clone(), |d, err| d.child(div().p(px(space.xs)).child(Banner::new(Status::Danger, err))))
        .child(body)
        .child(bottom_bar)
        .into_any_element()
}

fn render_key_browser(
    rd: &Entity<RedisWorkbenchState>,
    callbacks: &RedisWorkbenchCallbacks,
    mono: SharedString,
    mono_size: f32,
    cx: &App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let space = tokens.spacing;
    let st = rd.read(cx);
    let current_db = st.selected_db;

    let filter_tag = match st.type_filter {
        1 => Some("string"),
        2 => Some("hash"),
        3 => Some("list"),
        4 => Some("set"),
        5 => Some("zset"),
        6 => Some("stream"),
        _ => None,
    };

    let filtered_keys: Vec<RedisKeyInfo> = st
        .keys
        .iter()
        .filter(|k| match filter_tag {
            Some(tag) => k.key_type.to_ascii_lowercase().contains(tag),
            None => true,
        })
        .cloned()
        .collect();

    let mut key_rows = div()
        .id("redis-keys-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .p(px(space.xs))
        .flex()
        .flex_col()
        .gap(px(2.0));

    let tree_rows: Vec<RedisTreeRow> = if st.tree_view {
        build_redis_namespace_tree(&filtered_keys, &st.expanded_namespaces, ':')
    } else {
        filtered_keys.iter().cloned().map(|k| RedisTreeRow::Key(k, 0)).collect()
    };

    for (ix, row) in tree_rows.into_iter().enumerate() {
        match row {
            RedisTreeRow::Folder { prefix, label, count } => {
                let expanded = st.expanded_namespaces.contains(&prefix);
                let rd_tog = rd.clone();
                key_rows = key_rows.child(
                    div()
                        .id(("rd-folder", ix))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .px(px(space.sm))
                        .py(px(5.0))
                        .rounded(px(tokens.geometry.radius_sm))
                        .hover(move |s| s.bg(c.hover_layer.hsla()))
                        .on_click(move |_, _, cx| {
                            rd_tog.update(cx, |s, cx| {
                                if !s.expanded_namespaces.remove(&prefix) {
                                    s.expanded_namespaces.insert(prefix.clone());
                                }
                                cx.notify();
                            });
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .min_w_0()
                                .child(
                                    Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight })
                                        .size(12.0)
                                        .tone(Tone::Secondary),
                                )
                                .child(Icon::new(IconName::Folder).size(13.0).tone(Tone::Accent))
                                .child(
                                    Text::new(label)
                                        .role(TextRole::Caption)
                                        .weight(prism_ui::tokens::Weight::SEMIBOLD)
                                        .truncate(),
                                ),
                        )
                        .child(Text::caption(format!("{count}")).tone(Tone::Secondary)),
                );
            }
            RedisTreeRow::Key(k, depth) => {
                let selected = st.selected_key.as_deref() == Some(k.key_raw.as_str());
                let on_sel = callbacks.on_select_key.clone();
                let key_name = k.key_raw.clone();
                let (tag, status) = short_type_tag(&k.key_type);
                let ttl_label = if k.ttl < 0 && k.size > 0 {
                    format_bytes_or_count(k.size, &k.key_type)
                } else {
                    format_ttl_compact(k.ttl)
                };

                key_rows = key_rows.child(
                    div()
                        .id(("rd-key", ix))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .pl(px(8.0 + depth as f32 * 14.0))
                        .pr(px(8.0))
                        .py(px(5.5))
                        .rounded(px(tokens.geometry.radius_sm))
                        .bg(if selected { c.selected } else { Rgba::TRANSPARENT }.hsla())
                        .hover(move |s| s.bg(c.hover_layer.hsla()))
                        .on_click(move |_, window, cx| on_sel(current_db, key_name.clone(), window, cx))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .flex_1()
                                .child(Badge::new(tag).status(status).plain())
                                .child(
                                    Text::new(k.key_display.clone())
                                        .role(TextRole::Caption)
                                        .weight(if selected {
                                            prism_ui::tokens::Weight::SEMIBOLD
                                        } else {
                                            prism_ui::tokens::Weight::MEDIUM
                                        })
                                        .truncate(),
                                ),
                        )
                        .child(Text::caption(ttl_label).tone(if selected { Tone::Primary } else { Tone::Secondary })),
                );
            }
        }
    }

    let left_pane = div()
        .w(px(268.0))
        .flex_shrink_0()
        .h_full()
        .flex()
        .flex_col()
        .bg(c.surface.hsla())
        .border_r_1()
        .border_color(c.separator.hsla())
        .child(key_rows)
        .child(
            div()
                .px(px(space.sm))
                .py(px(4.0))
                .border_t_1()
                .border_color(c.separator.hsla())
                .child(Text::caption(format!("{} key(s) matched", filtered_keys.len())).tone(Tone::Secondary)),
        );

    let detail: AnyElement = match (&st.selected_key, &st.selected_value) {
        (Some(key), Some(val)) => render_redis_value_detail(rd, key, val, callbacks, mono, mono_size, cx),
        (Some(_), None) => div().flex_1().h_full().into_any_element(),
        _ => div()
            .flex_1()
            .h_full()
            .child(
                EmptyState::new(IconName::KeyRound, "Select a key")
                    .message("Scan keys or choose a key on the left to inspect its decoded value, TTL, and fields."),
            )
            .into_any_element(),
    };

    div().flex_1().min_h_0().flex().child(left_pane).child(detail).into_any_element()
}

fn render_redis_value_detail(
    rd: &Entity<RedisWorkbenchState>,
    key: &str,
    val: &RedisValue,
    callbacks: &RedisWorkbenchCallbacks,
    mono: SharedString,
    mono_size: f32,
    cx: &App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let space = tokens.spacing;
    let st = rd.read(cx);
    let current_db = st.selected_db;
    let (tag, status) = short_type_tag(&val.redis_type);
    let key_owned = key.to_string();

    let ttl_inp = st.ttl_input.clone();
    let on_ttl = callbacks.on_set_ttl.clone();
    let on_persist = callbacks.on_set_ttl.clone();
    let key_ttl = key_owned.clone();
    let key_persist = key_owned.clone();

    let more_menu = MenuButton::new(
        "rd-key-more",
        IconButton::new("rd-key-more-btn", IconName::Ellipsis, "Key actions").small().variant(ButtonVariant::Secondary),
        {
            let on_ren = callbacks.on_rename_key.clone();
            let k_copy = val.key_display.clone();
            let k_del = key_owned.clone();
            let disp_del = val.key_display.clone();
            let on_del = callbacks.on_delete_key.clone();
            let read_only = st.read_only;
            move |menu, _, _| {
                let on_ren = on_ren.clone();
                let k_ren = k_del.clone();
                let k_copy = k_copy.clone();
                let k_del = k_del.clone();
                let disp_del = disp_del.clone();
                let on_del = on_del.clone();
                menu.item(PopupMenuItem::new("Copy Key Name").on_click(move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(k_copy.clone()));
                    toast(window, cx, Status::Info, "Key copied", None);
                }))
                .item(PopupMenuItem::new("Rename Key…").on_click(move |_, window, cx| {
                    if read_only {
                        return;
                    }
                    let (k, on_ren) = (k_ren.clone(), on_ren.clone());
                    let fields = vec![DialogField::new("New name", redis_key_name(&k))];
                    field_dialog(window, cx, "Rename Key", "", fields, "Rename", move |values, window, cx| {
                        let name = values[0].trim();
                        if name.is_empty() {
                            return Err("Enter a name.".into());
                        }
                        if name != redis_key_name(&k) {
                            on_ren(current_db, k.clone(), name.to_owned(), window, cx);
                        }
                        Ok(())
                    });
                }))
                .separator()
                .item(PopupMenuItem::new("Delete Key…").on_click(move |_, window, cx| {
                    if read_only {
                        return;
                    }
                    let k = k_del.clone();
                    let on_d = on_del.clone();
                    confirm(
                        window,
                        cx,
                        "Delete Redis Key",
                        format!("Permanently delete key \"{disp_del}\" from db{current_db}?"),
                        "Delete",
                        true,
                        move |window, cx| on_d(current_db, k.clone(), window, cx),
                    );
                }))
            }
        },
    );

    let key_header = div()
        .flex()
        .flex_col()
        .gap(px(space.xs))
        .px(px(space.md))
        .py(px(space.sm))
        .bg(c.surface.hsla())
        .border_b_1()
        .border_color(c.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(space.sm))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(space.xs))
                        .min_w_0()
                        .child(Badge::new(tag).status(status))
                        .child(Text::new(val.key_display.clone()).role(TextRole::Headline).truncate())
                        .child(Badge::new(format_ttl_human(val.ttl)).status(if val.ttl > 0 {
                            Status::Warning
                        } else {
                            Status::Neutral
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(space.xs))
                        .child(div().w(px(96.0)).child(control_sized(
                            Input::new(&st.ttl_input).disabled(st.read_only),
                            ControlSize::Small,
                            cx,
                        )))
                        .child(Button::new("rd-ttl-set", "Set TTL").outline().small().disabled(st.read_only).on_click(
                            move |_, window, cx| {
                                // -1 is Redis' own word for no time limit. Zero would delete the key.
                                match ttl_inp.read(cx).value().trim().parse::<i64>() {
                                    Ok(secs) if secs > 0 || secs == -1 => {
                                        on_ttl(current_db, key_ttl.clone(), secs, window, cx)
                                    }
                                    _ => toast(
                                        window,
                                        cx,
                                        Status::Warning,
                                        "Enter the TTL in whole seconds, 1 or more",
                                        Some("-1 keeps the key without a time limit.".into()),
                                    ),
                                }
                            },
                        ))
                        .when(val.ttl >= 0, |d| {
                            d.child(
                                Button::new("rd-ttl-persist", "Persist")
                                    .ghost()
                                    .small()
                                    .disabled(st.read_only)
                                    .on_click(move |_, window, cx| {
                                        on_persist(current_db, key_persist.clone(), -1, window, cx);
                                    }),
                            )
                        })
                        .child(more_menu),
                ),
        );

    let value_body: AnyElement = match &val.data {
        RedisValueData::String { total_bytes, truncated, .. } => {
            if let Some((bytes_len, hex_preview)) = &st.binary_preview {
                div()
                    .p(px(space.md))
                    .flex()
                    .flex_col()
                    .gap(px(space.sm))
                    .child(
                        Banner::new(Status::Info, format!("Binary payload ({bytes_len} bytes)"))
                            .message("Binary values cannot be edited safely as UTF-8 text."),
                    )
                    .child(
                        div()
                            .p(px(space.sm))
                            .rounded(px(tokens.geometry.radius_md))
                            .bg(c.code_background.hsla())
                            .border_1()
                            .border_color(c.border.hsla())
                            .font_family(mono)
                            .text_size(px(mono_size))
                            .child(audited_text(div().text_color(c.text.hsla()), hex_preview.clone())),
                    )
                    .into_any_element()
            } else {
                let ed = st.value_editor.clone();
                let on_save = callbacks.on_save_string.clone();
                let k_save = key_owned.clone();
                let rd_copy = st.value_editor.clone();
                let truncated = *truncated;

                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .p(px(space.md))
                    .gap(px(space.sm))
                    .when(truncated, |d| {
                        let msg = format!(
                            "Showing the beginning of a value of {}. It cannot be saved from here, because the rest would be lost.",
                            total_bytes.map(|b| format!("{b} B")).unwrap_or_else(|| "large".into())
                        );
                        d.child(Banner::new(Status::Warning, msg))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(space.xs))
                            .child(
                                div().flex().items_center().gap(px(space.xs)).child(
                                    SegmentedControl::new("rd-val-format")
                                        .option("Pretty")
                                        .option("Compact")
                                        .option("Raw")
                                        .selected(st.value_format)
                                        .on_select({
                                            let rd_fmt = rd.clone();
                                            move |ix, window, cx| {
                                                rd_fmt.update(cx, |s, cx| {
                                                    s.value_format = ix;
                                                    let cur = s.value_editor.read(cx).value().to_string();
                                                    if ix == 0
                                                        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&cur)
                                                        && let Ok(pretty) = serde_json::to_string_pretty(&v)
                                                    {
                                                        s.value_editor
                                                            .update(cx, |e, cx| e.set_value(pretty, window, cx));
                                                    } else if ix == 1
                                                        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&cur)
                                                        && let Ok(min) = serde_json::to_string(&v)
                                                    {
                                                        s.value_editor.update(cx, |e, cx| e.set_value(min, window, cx));
                                                    }
                                                    cx.notify();
                                                });
                                            }
                                        }),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(space.xs))
                                    .child(
                                        Button::new("rd-copy-val", "Copy")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Copy)
                                            .on_click(move |_, window, cx| {
                                                let txt = rd_copy.read(cx).value().to_string();
                                                cx.write_to_clipboard(ClipboardItem::new_string(txt));
                                                toast(window, cx, Status::Info, "Value copied", None);
                                            }),
                                    )
                                    .child(
                                        Button::new("rd-save-str", "Save Value")
                                            .primary()
                                            .small()
                                            .disabled(st.read_only || truncated)
                                            .on_click(move |_, window, cx| {
                                                let txt = ed.read(cx).value().to_string();
                                                on_save(current_db, k_save.clone(), txt, window, cx);
                                            }),
                                    ),
                            ),
                    )
                    .child(div().flex_1().min_h_0().child(CodeEditor::new(&st.value_editor).readonly(st.read_only || truncated)))
                    .into_any_element()
            }
        }
        RedisValueData::Json { .. } => {
            let ed = st.value_editor.clone();
            let on_save = callbacks.on_save_json.clone();
            let k_save = key_owned.clone();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .p(px(space.md))
                .gap(px(space.sm))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(Badge::new("RedisJSON").status(Status::Info))
                        .child(
                            Button::new("rd-save-json", "Save JSON").primary().small().disabled(st.read_only).on_click(
                                move |_, window, cx| {
                                    let txt = ed.read(cx).value().to_string();
                                    on_save(current_db, k_save.clone(), txt, window, cx);
                                },
                            ),
                        ),
                )
                .child(div().flex_1().min_h_0().child(CodeEditor::new(&st.value_editor).readonly(st.read_only)))
                .into_any_element()
        }
        RedisValueData::Hash { items, total, .. } => {
            let mut tbl = Table::new("rd-hash-table", "Hash Fields")
                .column(TableColumn::new("Field").width(200.0))
                .column(TableColumn::new("Value").grow(1.0))
                .column(TableColumn::new("TTL").width(76.0).trailing())
                .column(TableColumn::new("").width(44.0).trailing());
            for (ix, item) in items.iter().enumerate() {
                let field_s = decode_redis_blob(&item.field).display_compact();
                let val_s = decode_redis_blob(&item.value).display_compact();
                let ttl_s = item.field_ttl.map(format_ttl_compact).unwrap_or_else(|| "—".into());
                let on_hdel = callbacks.on_hash_del.clone();
                let k_del = key_owned.clone();
                let f_del = field_s.clone();
                tbl = tbl.row([
                    Text::new(field_s).weight(prism_ui::tokens::Weight::MEDIUM).truncate().into_any_element(),
                    Text::new(val_s).tone(Tone::Secondary).truncate().into_any_element(),
                    Text::caption(ttl_s).tone(Tone::Tertiary).into_any_element(),
                    IconButton::new(("rd-hdel", ix), IconName::Trash, "Delete field")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(st.read_only)
                        .on_click(move |_, window, cx| on_hdel(current_db, k_del.clone(), f_del.clone(), window, cx))
                        .into_any_element(),
                ]);
            }
            let hf = st.hash_field_input.clone();
            let hv = st.hash_val_input.clone();
            let on_hset = callbacks.on_hash_set.clone();
            let k_add = key_owned.clone();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .p(px(space.md))
                .gap(px(space.sm))
                .child(Text::caption(format!("{total} field(s)")).tone(Tone::Secondary))
                .child(div().flex_1().min_h_0().overflow_y_scrollbar().id("rd-hash-scroll").child(tbl))
                .when(!st.read_only, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space.xs))
                            .child(div().w(px(180.0)).child(control_sized(
                                Input::new(&st.hash_field_input),
                                ControlSize::Small,
                                cx,
                            )))
                            .child(div().flex_1().min_w_0().child(control_sized(
                                Input::new(&st.hash_val_input),
                                ControlSize::Small,
                                cx,
                            )))
                            .child(Button::new("rd-hset-btn", "HSET").primary().small().on_click(
                                move |_, window, cx| {
                                    let f = hf.read(cx).value().trim().to_string();
                                    let v = hv.read(cx).value().to_string();
                                    if !f.is_empty() {
                                        on_hset(current_db, k_add.clone(), (f, v), window, cx);
                                    }
                                },
                            )),
                    )
                })
                .into_any_element()
        }
        RedisValueData::List { items, total, .. } => {
            let mut tbl = Table::new("rd-list-table", "List Elements")
                .column(TableColumn::new("#").width(64.0).trailing())
                .column(TableColumn::new("Value").grow(1.0))
                .column(TableColumn::new("").width(44.0).trailing());
            for (ix, item) in items.iter().enumerate() {
                let val_s = decode_redis_blob(&item.value).display_compact();
                let on_rem = callbacks.on_list_remove.clone();
                let k_rem = key_owned.clone();
                let list_ix = item.index as i64;
                tbl = tbl.row([
                    Text::caption(format!("[{}]", item.index)).tone(Tone::Tertiary).into_any_element(),
                    Text::new(val_s).truncate().into_any_element(),
                    IconButton::new(("rd-lrem", ix), IconName::Trash, "Remove element")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(st.read_only)
                        .on_click(move |_, window, cx| on_rem(current_db, k_rem.clone(), list_ix, window, cx))
                        .into_any_element(),
                ]);
            }
            let lv_l = st.list_val_input.clone();
            let lv_r = st.list_val_input.clone();
            let on_lpush = callbacks.on_list_push.clone();
            let on_rpush = callbacks.on_list_push.clone();
            let k_l = key_owned.clone();
            let k_r = key_owned.clone();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .p(px(space.md))
                .gap(px(space.sm))
                .child(Text::caption(format!("{total} item(s)")).tone(Tone::Secondary))
                .child(div().flex_1().min_h_0().overflow_y_scrollbar().id("rd-list-scroll").child(tbl))
                .when(!st.read_only, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space.xs))
                            .child(div().flex_1().min_w_0().child(control_sized(
                                Input::new(&st.list_val_input),
                                ControlSize::Small,
                                cx,
                            )))
                            .child(Button::new("rd-lpush", "LPUSH").outline().small().on_click(move |_, window, cx| {
                                let v = lv_l.read(cx).value().to_string();
                                if !v.is_empty() {
                                    on_lpush(current_db, k_l.clone(), (v, ListPushSide::Left), window, cx);
                                }
                            }))
                            .child(Button::new("rd-rpush", "RPUSH").primary().small().on_click(
                                move |_, window, cx| {
                                    let v = lv_r.read(cx).value().to_string();
                                    if !v.is_empty() {
                                        on_rpush(current_db, k_r.clone(), (v, ListPushSide::Right), window, cx);
                                    }
                                },
                            )),
                    )
                })
                .into_any_element()
        }
        RedisValueData::Set { items, total, .. } => {
            let mut tbl = Table::new("rd-set-table", "Set Members")
                .column(TableColumn::new("Member").grow(1.0))
                .column(TableColumn::new("").width(44.0).trailing());
            for (ix, item) in items.iter().enumerate() {
                let m = decode_redis_blob(&item.member).display_compact();
                let on_rem = callbacks.on_set_remove.clone();
                let k_rem = key_owned.clone();
                let m_rem = m.clone();
                tbl = tbl.row([
                    Text::new(m).truncate().into_any_element(),
                    IconButton::new(("rd-srem", ix), IconName::Trash, "Remove member")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(st.read_only)
                        .on_click(move |_, window, cx| on_rem(current_db, k_rem.clone(), m_rem.clone(), window, cx))
                        .into_any_element(),
                ]);
            }
            let sm = st.set_member_input.clone();
            let on_sadd = callbacks.on_set_add.clone();
            let k_add = key_owned.clone();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .p(px(space.md))
                .gap(px(space.sm))
                .child(Text::caption(format!("{total} unique member(s)")).tone(Tone::Secondary))
                .child(div().flex_1().min_h_0().overflow_y_scrollbar().id("rd-set-scroll").child(tbl))
                .when(!st.read_only, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space.xs))
                            .child(div().flex_1().min_w_0().child(control_sized(
                                Input::new(&st.set_member_input),
                                ControlSize::Small,
                                cx,
                            )))
                            .child(Button::new("rd-sadd", "SADD").primary().small().on_click(move |_, window, cx| {
                                let m = sm.read(cx).value().trim().to_string();
                                if !m.is_empty() {
                                    on_sadd(current_db, k_add.clone(), m, window, cx);
                                }
                            })),
                    )
                })
                .into_any_element()
        }
        RedisValueData::Zset { items, total, .. } => {
            let mut tbl = Table::new("rd-zset-table", "Sorted Set Members")
                .column(TableColumn::new("#").width(52.0).trailing())
                .column(TableColumn::new("Score").width(110.0).trailing())
                .column(TableColumn::new("Member").grow(1.0))
                .column(TableColumn::new("").width(44.0).trailing());
            for (ix, item) in items.iter().enumerate() {
                let m = decode_redis_blob(&item.member).display_compact();
                let on_rem = callbacks.on_zrem.clone();
                let k_rem = key_owned.clone();
                let m_rem = m.clone();
                tbl = tbl.row([
                    Text::caption((ix + 1).to_string()).tone(Tone::Tertiary).into_any_element(),
                    Text::new(item.score.clone()).weight(prism_ui::tokens::Weight::MEDIUM).into_any_element(),
                    Text::new(m).truncate().into_any_element(),
                    IconButton::new(("rd-zrem", ix), IconName::Trash, "Remove member")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(st.read_only)
                        .on_click(move |_, window, cx| on_rem(current_db, k_rem.clone(), m_rem.clone(), window, cx))
                        .into_any_element(),
                ]);
            }
            let zs = st.zset_score_input.clone();
            let zm = st.zset_member_input.clone();
            let on_zadd = callbacks.on_zadd.clone();
            let k_add = key_owned.clone();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .p(px(space.md))
                .gap(px(space.sm))
                .child(Text::caption(format!("{total} scored member(s)")).tone(Tone::Secondary))
                .child(div().flex_1().min_h_0().overflow_y_scrollbar().id("rd-zset-scroll").child(tbl))
                .when(!st.read_only, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space.xs))
                            .child(div().w(px(110.0)).child(control_sized(
                                Input::new(&st.zset_score_input),
                                ControlSize::Small,
                                cx,
                            )))
                            .child(div().flex_1().min_w_0().child(control_sized(
                                Input::new(&st.zset_member_input),
                                ControlSize::Small,
                                cx,
                            )))
                            .child(Button::new("rd-zadd", "ZADD").primary().small().on_click(move |_, window, cx| {
                                let score =
                                    zs.read(cx).value().trim().parse::<f64>().ok().filter(|score| !score.is_nan());
                                let member = zm.read(cx).value().trim().to_string();
                                match score {
                                    _ if member.is_empty() => {}
                                    Some(score) => on_zadd(current_db, k_add.clone(), (score, member), window, cx),
                                    None => toast(window, cx, Status::Warning, "The score must be a number", None),
                                }
                            })),
                    )
                })
                .into_any_element()
        }
        RedisValueData::Stream { entries, total, .. } => {
            let mut tbl = Table::new("rd-stream-table", "Stream Entries")
                .column(TableColumn::new("Entry ID").width(170.0))
                .column(TableColumn::new("Fields").grow(1.0));
            for e in entries {
                let fields_str =
                    e.fields.iter().map(|f| format!("{}={}", f.field, f.value)).collect::<Vec<_>>().join("  ");
                tbl = tbl.row([
                    Text::new(e.id.clone()).weight(prism_ui::tokens::Weight::MEDIUM).truncate().into_any_element(),
                    Text::new(fields_str).tone(Tone::Secondary).truncate().into_any_element(),
                ]);
            }
            let se = st.stream_entry_input.clone();
            let on_xadd = callbacks.on_stream_add.clone();
            let k_add = key_owned;
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .p(px(space.md))
                .gap(px(space.sm))
                .child(
                    Text::caption(total.map(|n| format!("{n} stream entry(ies)")).unwrap_or_else(|| "Stream".into()))
                        .tone(Tone::Secondary),
                )
                .child(div().flex_1().min_h_0().overflow_y_scrollbar().id("rd-stream-scroll").child(tbl))
                .when(!st.read_only, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space.xs))
                            .child(div().flex_1().min_w_0().child(control_sized(
                                Input::new(&st.stream_entry_input),
                                ControlSize::Small,
                                cx,
                            )))
                            .child(Button::new("rd-xadd", "XADD *").primary().small().on_click(
                                move |_, window, cx| {
                                    let raw = se.read(cx).value().to_string();
                                    let pairs: Vec<(String, String)> = raw
                                        .split_whitespace()
                                        .filter_map(|tok| {
                                            tok.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))
                                        })
                                        .collect();
                                    if !pairs.is_empty() {
                                        on_xadd(current_db, k_add.clone(), pairs, window, cx);
                                    }
                                },
                            )),
                    )
                })
                .into_any_element()
        }
        RedisValueData::Bitmap { content, total_bytes, set_bits, .. } => {
            let mut props = PropertyList::new().label_width(140.0);
            if let Some(bytes) = total_bytes {
                props = props.row("Total Bytes", format!("{bytes} B"));
            }
            if let Some(bits) = set_bits {
                props = props.row("Set Bits (BITCOUNT)", bits.to_string());
            }
            props = props.row("Preview", decode_redis_blob(content).display_compact());
            div().flex_1().p(px(space.md)).child(Section::new("Bitmap Summary").child(props)).into_any_element()
        }
        RedisValueData::HyperLogLog { count } => {
            let props = PropertyList::new().label_width(180.0).row(
                "Estimated Cardinality (PFCOUNT)",
                count.map(|n| n.to_string()).unwrap_or_else(|| "Unavailable".into()),
            );
            div().flex_1().p(px(space.md)).child(Section::new("HyperLogLog").child(props)).into_any_element()
        }
        RedisValueData::Unknown { redis_type } => div()
            .flex_1()
            .p(px(space.md))
            .child(Banner::new(Status::Warning, format!("Unsupported Redis module type: {redis_type}")))
            .into_any_element(),
    };

    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .bg(c.background.hsla())
        .child(key_header)
        .child(value_body)
        .into_any_element()
}

fn render_slowlog_tab(slowlog: &[serde_json::Value], cx: &App) -> AnyElement {
    let space = cx.prism().tokens().spacing;
    if slowlog.is_empty() {
        return div()
            .flex_1()
            .child(
                EmptyState::new(IconName::Clock, "No slowlog entries")
                    .message("Commands slower than slowlog-log-slower-than appear here."),
            )
            .into_any_element();
    }

    let mut tbl = Table::new("rd-slowlog-table", "Redis Slowlog")
        .column(TableColumn::new("ID").width(72.0).trailing())
        .column(TableColumn::new("Timestamp").width(130.0))
        .column(TableColumn::new("Duration").width(96.0).trailing())
        .column(TableColumn::new("Command").grow(1.0))
        .column(TableColumn::new("Client").width(140.0).optional());

    for entry in slowlog {
        let id = entry.get("id").map(json_val_str).unwrap_or_else(|| "—".into());
        let ts =
            entry.get("timestamp").or_else(|| entry.get("started_at")).map(json_val_str).unwrap_or_else(|| "—".into());
        let dur_us = entry
            .get("duration_us")
            .or_else(|| entry.get("duration"))
            .and_then(|v| v.as_u64())
            .map(|us| format!("{:.2} ms", us as f64 / 1000.0))
            .unwrap_or_else(|| "—".into());
        let cmd = entry
            .get("command")
            .or_else(|| entry.get("args"))
            .map(|v| match v.as_array() {
                Some(arr) => arr.iter().map(json_val_str).collect::<Vec<_>>().join(" "),
                None => json_val_str(v),
            })
            .unwrap_or_else(|| "—".into());
        let client = entry
            .get("client_addr")
            .or_else(|| entry.get("client_name"))
            .map(json_val_str)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "—".into());
        tbl = tbl.row([
            Text::caption(id).tone(Tone::Tertiary).into_any_element(),
            Text::caption(ts).tone(Tone::Secondary).truncate().into_any_element(),
            Text::new(dur_us).weight(prism_ui::tokens::Weight::MEDIUM).into_any_element(),
            Text::new(cmd).truncate().into_any_element(),
            Text::caption(client).tone(Tone::Secondary).truncate().into_any_element(),
        ]);
    }

    div().id("rd-slowlog").flex_1().min_h_0().overflow_y_scrollbar().p(px(space.md)).child(tbl).into_any_element()
}

fn json_val_str(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub fn pretty_json_if_valid(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(trimmed).ok().and_then(|v| serde_json::to_string_pretty(&v).ok())
}

pub fn format_ttl_compact(ttl: i64) -> String {
    if ttl < 0 {
        "No TTL".to_string()
    } else if ttl < 60 {
        format!("{ttl}s")
    } else if ttl < 3600 {
        format!("{}m", ttl / 60)
    } else {
        format!("{}h {}m", ttl / 3600, (ttl % 3600) / 60)
    }
}

pub fn format_ttl_human(ttl: i64) -> String {
    if ttl < 0 {
        "Persistent".to_string()
    } else if ttl < 60 {
        format!("TTL {ttl}s")
    } else if ttl < 3600 {
        format!("TTL {}m {}s", ttl / 60, ttl % 60)
    } else {
        format!("TTL {}h {}m", ttl / 3600, (ttl % 3600) / 60)
    }
}

fn format_bytes_or_count(size: u64, key_type: &str) -> String {
    let ty = key_type.to_ascii_lowercase();
    if matches!(ty.as_str(), "string" | "ReJSON-RL" | "rejson-rl" | "json") {
        if size < 1024 { format!("{size} B") } else { format!("{:.1} KB", size as f64 / 1024.0) }
    } else {
        format!("{size} items")
    }
}

fn short_type_tag(ty: &str) -> (&'static str, Status) {
    match ty.to_ascii_lowercase().as_str() {
        "string" => ("STR", Status::Accent),
        "hash" => ("HASH", Status::Info),
        "list" => ("LIST", Status::Success),
        "set" => ("SET", Status::Warning),
        "zset" => ("ZSET", Status::Warning),
        "stream" => ("STRM", Status::Info),
        "rejson-rl" | "json" => ("JSON", Status::Accent),
        _ => ("KEY", Status::Neutral),
    }
}

fn is_redis_write_command(cmd: &str) -> bool {
    let first = cmd.split_whitespace().next().unwrap_or_default().to_ascii_uppercase();
    matches!(
        first.as_str(),
        "SET"
            | "MSET"
            | "DEL"
            | "UNLINK"
            | "EXPIRE"
            | "PEXPIRE"
            | "PERSIST"
            | "RENAME"
            | "HSET"
            | "HDEL"
            | "LPUSH"
            | "RPUSH"
            | "LPOP"
            | "RPOP"
            | "LREM"
            | "SADD"
            | "SREM"
            | "ZADD"
            | "ZREM"
            | "XADD"
            | "XDEL"
            | "FLUSHDB"
            | "FLUSHALL"
            | "JSON.SET"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_redis_keys_into_collapsible_namespace_tree() {
        let keys = vec![
            RedisKeyInfo {
                key_raw: "session:usr_104".into(),
                key_display: "session:usr_104".into(),
                key_type: "string".into(),
                ttl: 3600,
                size: 96,
                value_preview: "{}".into(),
            },
            RedisKeyInfo {
                key_raw: "user:104:profile".into(),
                key_display: "user:104:profile".into(),
                key_type: "hash".into(),
                ttl: -1,
                size: 5,
                value_preview: "name".into(),
            },
            RedisKeyInfo {
                key_raw: "user:105:profile".into(),
                key_display: "user:105:profile".into(),
                key_type: "hash".into(),
                ttl: -1,
                size: 5,
                value_preview: "name".into(),
            },
            RedisKeyInfo {
                key_raw: "standalone".into(),
                key_display: "standalone".into(),
                key_type: "string".into(),
                ttl: -1,
                size: 4,
                value_preview: "ok".into(),
            },
        ];
        let mut expanded = HashSet::new();
        expanded.insert("user".into());
        let rows = build_redis_namespace_tree(&keys, &expanded, ':');
        assert_eq!(rows.len(), 5);
        assert!(matches!(&rows[0], RedisTreeRow::Folder { prefix, count: 1, .. } if prefix == "session"));
        assert!(matches!(&rows[1], RedisTreeRow::Folder { prefix, count: 2, .. } if prefix == "user"));
        assert!(matches!(&rows[2], RedisTreeRow::Key(k, 1) if k.key_display == "user:104:profile"));
        assert!(matches!(&rows[3], RedisTreeRow::Key(k, 1) if k.key_display == "user:105:profile"));
        assert!(matches!(&rows[4], RedisTreeRow::Key(k, 0) if k.key_display == "standalone"));
    }
}
