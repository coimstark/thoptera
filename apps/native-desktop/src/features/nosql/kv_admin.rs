use gpui_kit::component::input::{EditorState, Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;

use crate::components::{NavIcon, NavIconKind, disabled_dim};
use crate::theme::NavicatPalette;

pub struct KvAdminState {
    pub connection_id: String,
    pub read_only: bool,
    pub prefix_input: Entity<InputState>,
    pub key_input: Entity<InputState>,
    pub value_editor: Entity<EditorState>,
    pub keys: Vec<String>,
    pub selected_key: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
}

impl KvAdminState {
    pub fn new(connection_id: String, read_only: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prefix_input = cx.new(|cx| InputState::new(window, cx).placeholder("Prefix (e.g. config/)"));
        let key_input = cx.new(|cx| InputState::new(window, cx).placeholder("Key path"));
        let value_editor = crate::theme::code_editor_no_fold("text", "", window, cx);
        Self {
            connection_id,
            read_only,
            prefix_input,
            key_input,
            value_editor,
            keys: Vec::new(),
            selected_key: None,
            loading: false,
            error: None,
        }
    }

    pub fn set_loaded_value(&mut self, key: String, value: String, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_key = Some(key.clone());
        self.key_input.update(cx, |i, cx| i.set_value(key, window, cx));
        let is_json = value.trim_start().starts_with('{') || value.trim_start().starts_with('[');
        self.value_editor = crate::theme::code_editor_no_fold(if is_json { "json" } else { "text" }, value, window, cx);
        self.loading = false;
        self.error = None;
        cx.notify();
    }
}

pub struct KvAdminCallbacks {
    pub on_list: crate::features::UiFn1<String>,
    pub on_get: crate::features::UiFn1<String>,
    pub on_put: crate::features::UiFn2<String, String>,
    pub on_delete: crate::features::UiFn1<String>,
}

pub fn render_kv_admin_workbench(
    kv: &Entity<KvAdminState>,
    callbacks: KvAdminCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let st = kv.read(cx);
    let p_inp = st.prefix_input.clone();
    let k_inp = st.key_input.clone();
    let k_del_inp = st.key_input.clone();
    let v_ed = st.value_editor.clone();
    let on_list = callbacks.on_list.clone();
    let on_put = callbacks.on_put.clone();
    let on_delete = callbacks.on_delete.clone();

    let header = div()
        .h(px(34.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .px(px(10.0))
        .bg(pal.toolbar_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(NavIcon::new(NavIconKind::Schema).size(15.0))
                .child(Text::headline("KV Store & Service Config"))
                .when(st.read_only, |d| d.child(Badge::new("Read-only").status(Status::Warning))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space.xs))
                .child(div().w(px(220.0)).child(control_sized(
                    Input::new(&st.prefix_input).cleanable(true),
                    ControlSize::Small,
                    cx,
                )))
                .child(Button::new("kv-list-btn", "List Prefix").primary().small().loading(st.loading).on_click(
                    move |_, window, cx| {
                        let prefix = p_inp.read(cx).value().to_string();
                        on_list(prefix, window, cx);
                    },
                )),
        );

    let mut key_list = div()
        .id("kv-key-list")
        .w(px(270.0))
        .flex_shrink_0()
        .h_full()
        .bg(pal.nav_pane_bg.hsla())
        .overflow_y_scrollbar()
        .border_r_1()
        .border_color(pal.separator.hsla())
        .p(px(space.xs))
        .flex()
        .flex_col()
        .gap(px(2.0));
    for (ix, key) in st.keys.iter().enumerate() {
        let selected = st.selected_key.as_deref() == Some(key.as_str());
        let on_get = callbacks.on_get.clone();
        let k = key.clone();
        key_list = key_list.child(
            div()
                .id(("kv-row", ix))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(space.sm))
                .py(px(space.xs))
                .rounded(px(tokens.geometry.radius_sm))
                .bg(if selected { c.selected } else { Rgba::TRANSPARENT }.hsla())
                .hover(move |s| s.bg(c.hover_layer.hsla()))
                .on_click(move |_, window, cx| on_get(k.clone(), window, cx))
                .child(Icon::new(IconName::KeyRound).size(13.0).tone(Tone::Secondary))
                .child(Text::new(key.clone()).role(TextRole::Subheadline).truncate()),
        );
    }

    let read_only = st.read_only;
    let editor = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .p(px(space.md))
        .flex()
        .flex_col()
        .gap(px(space.sm))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space.xs))
                .child(div().flex_1().min_w_0().child(control_sized(
                    Input::new(&st.key_input),
                    ControlSize::Medium,
                    cx,
                )))
                .child(disabled_dim(
                    read_only,
                    Button::new("kv-put-btn", "Save Key").primary().small().disabled(read_only).on_click(
                        move |_, window, cx| {
                            let key = k_inp.read(cx).value().to_string();
                            let val = v_ed.read(cx).value().to_string();
                            on_put(key, val, window, cx);
                        },
                    ),
                ))
                .child(disabled_dim(
                    read_only,
                    Button::new("kv-del-btn", "Delete").destructive().small().disabled(read_only).on_click(
                        move |_, window, cx| {
                            let key = k_del_inp.read(cx).value().to_string();
                            let on_del = on_delete.clone();
                            confirm(
                                window,
                                cx,
                                "Delete Key",
                                format!("Delete configuration key \"{key}\"?"),
                                "Delete",
                                true,
                                move |window, cx| on_del(key.clone(), window, cx),
                            );
                        },
                    ),
                )),
        )
        .child(div().flex_1().min_h_0().child(CodeEditor::new(&st.value_editor).readonly(read_only)));

    div()
        .id("kv-admin-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(header)
        .when_some(st.error.clone(), |d, err| d.child(div().p(px(space.xs)).child(Banner::new(Status::Danger, err))))
        .child(div().flex_1().min_h_0().flex().child(key_list).child(editor))
        .into_any_element()
}
