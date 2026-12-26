use dbx_core::document_ops::CollectionInfo;
use dbx_drivers::db::document_result::DocumentQueryResult;
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{EditorState, Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, InteractiveElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;

use crate::components::{ProviderIcon, disabled_dim};
use crate::theme::NavicatPalette;

pub struct DocumentWorkbenchState {
    pub connection_id: String,
    pub db_type: DatabaseType,
    pub database: String,
    pub read_only: bool,
    pub collections: Vec<CollectionInfo>,
    pub selected_collection: Option<String>,
    pub selected_doc_ix: usize,
    pub filter_input: Entity<InputState>,
    pub sort_input: Entity<InputState>,
    pub doc_editor: Entity<EditorState>,
    pub insert_editor: Entity<EditorState>,
    pub result: Option<DocumentQueryResult>,
    pub stats: Option<serde_json::Value>,
    pub indexes: Vec<serde_json::Value>,
    pub active_tab: usize, // 0=Documents, 1=Insert JSON, 2=Indexes & Stats
    pub loading: bool,
    pub error: Option<String>,
}

impl DocumentWorkbenchState {
    pub fn new(
        connection_id: String,
        db_type: DatabaseType,
        database: String,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Filter JSON (e.g. {\"status\":\"paid\"})");
            s.set_value("{}", window, cx);
            s
        });
        let sort_input = cx.new(|cx| InputState::new(window, cx).placeholder("Sort JSON (e.g. {\"_id\":-1})"));
        let doc_editor = crate::theme::code_editor_no_fold("json", "{}", window, cx);
        let insert_editor = crate::theme::code_editor_no_fold("json", "{\n  \"example\": true\n}", window, cx);
        Self {
            connection_id,
            db_type,
            database,
            read_only,
            collections: Vec::new(),
            selected_collection: None,
            selected_doc_ix: 0,
            filter_input,
            sort_input,
            doc_editor,
            insert_editor,
            result: None,
            stats: None,
            indexes: Vec::new(),
            active_tab: 0,
            loading: false,
            error: None,
        }
    }

    pub fn set_documents_result(&mut self, res: DocumentQueryResult, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_doc_ix = 0;
        let first_json =
            res.documents.first().and_then(|d| serde_json::to_string_pretty(d).ok()).unwrap_or_else(|| "{}".into());
        self.doc_editor.update(cx, |ed, cx| ed.set_value(first_json, window, cx));
        self.result = Some(res);
        self.loading = false;
        self.error = None;
        cx.notify();
    }

    pub fn select_document(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_doc_ix = ix;
        if let Some(doc) = self.result.as_ref().and_then(|r| r.documents.get(ix)) {
            let pretty = serde_json::to_string_pretty(doc).unwrap_or_else(|_| "{}".into());
            self.doc_editor.update(cx, |ed, cx| ed.set_value(pretty, window, cx));
        }
        cx.notify();
    }
}

pub struct DocumentWorkbenchCallbacks {
    pub on_refresh: crate::features::UiFn,
    pub on_find: crate::features::UiFn3<String, String, String>,
    pub on_insert: crate::features::UiFn2<String, String>,
    pub on_load_meta: crate::features::UiFn1<String>,
}

pub fn render_document_workbench(
    doc: &Entity<DocumentWorkbenchState>,
    callbacks: DocumentWorkbenchCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let st = doc.read(cx);

    let on_refresh = callbacks.on_refresh.clone();
    let on_find = callbacks.on_find.clone();
    let on_meta = callbacks.on_load_meta.clone();
    let sel_coll = st.selected_collection.clone();
    let filt_inp = st.filter_input.clone();
    let sort_inp = st.sort_input.clone();

    let header = div()
        .h(px(34.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(space.sm))
        .px(px(10.0))
        .bg(pal.toolbar_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(ProviderIcon::new(st.db_type).size(15.0))
                .when(st.read_only, |d| d.child(Badge::new("Read-only").status(Status::Warning)))
                .child(
                    Tabs::new("doc-wb-tabs")
                        .tab_with(
                            "Documents",
                            Some(IconName::Braces),
                            st.result.as_ref().map(|r| r.documents.len().to_string().into()),
                        )
                        .tab("Insert JSON")
                        .tab("Indexes & Stats")
                        .selected(st.active_tab)
                        .on_select({
                            let doc = doc.clone();
                            let coll_c = sel_coll.clone();
                            move |ix, window, cx| {
                                doc.update(cx, |s, cx| {
                                    s.active_tab = ix;
                                    cx.notify();
                                });
                                if ix == 2
                                    && let Some(cname) = &coll_c
                                {
                                    on_meta(cname.clone(), window, cx);
                                }
                            }
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(space.xs))
                .child(div().w(px(210.0)).child(control_sized(Input::new(&st.filter_input), ControlSize::Small, cx)))
                .child(div().w(px(140.0)).child(control_sized(Input::new(&st.sort_input), ControlSize::Small, cx)))
                .child(
                    Button::new("doc-find-btn", "Find")
                        .primary()
                        .small()
                        .loading(st.loading)
                        .disabled(sel_coll.is_none())
                        .on_click({
                            let coll = sel_coll.clone();
                            move |_, window, cx| {
                                if let Some(cname) = &coll {
                                    let f = filt_inp.read(cx).value().to_string();
                                    let s = sort_inp.read(cx).value().to_string();
                                    on_find(cname.clone(), f, s, window, cx);
                                }
                            }
                        }),
                )
                .child(
                    IconButton::new("doc-refresh", IconName::RefreshCw, "Reload collections")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, window, cx| on_refresh(window, cx)),
                ),
        );

    let mut coll_list = div()
        .id("doc-coll-list")
        .w(px(220.0))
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
    for (ix, item) in st.collections.iter().enumerate() {
        let selected = st.selected_collection.as_deref() == Some(item.name.as_str());
        let cname = item.name.clone();
        let f_inp = st.filter_input.clone();
        let s_inp = st.sort_input.clone();
        let on_f = callbacks.on_find.clone();
        let doc_c = doc.clone();
        coll_list = coll_list.child(
            div()
                .id(("doc-coll-row", ix))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(space.sm))
                .py(px(space.xs))
                .rounded(px(tokens.geometry.radius_sm))
                .bg(if selected { c.selected } else { Rgba::TRANSPARENT }.hsla())
                .hover(move |s| s.bg(c.hover_layer.hsla()))
                .on_click(move |_, window, cx| {
                    doc_c.update(cx, |d, cx| {
                        d.selected_collection = Some(cname.clone());
                        cx.notify();
                    });
                    let f = f_inp.read(cx).value().to_string();
                    let s = s_inp.read(cx).value().to_string();
                    on_f(cname.clone(), f, s, window, cx);
                })
                .child(Icon::new(IconName::Braces).size(13.0).tone(Tone::Secondary))
                .child(Text::new(item.name.clone()).role(TextRole::Subheadline).truncate()),
        );
    }

    let main_pane: AnyElement = match st.active_tab {
        0 => match &st.result {
            Some(res) if !res.documents.is_empty() => {
                let mut doc_cards = div()
                    .id("doc-items-list")
                    .w(px(280.0))
                    .flex_shrink_0()
                    .h_full()
                    .overflow_y_scrollbar()
                    .border_r_1()
                    .border_color(c.separator.hsla())
                    .p(px(space.xs))
                    .flex()
                    .flex_col()
                    .gap(px(2.0));

                for (ix, item) in res.documents.iter().enumerate() {
                    let active = st.selected_doc_ix == ix;
                    let id_label = item
                        .get("_id")
                        .map(|v| match v {
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .unwrap_or_else(|| format!("Document #{}", ix + 1));
                    let summary = serde_json::to_string(item).unwrap_or_default();
                    let doc_sel = doc.clone();
                    doc_cards = doc_cards.child(
                        div()
                            .id(("doc-item", ix))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .px(px(space.sm))
                            .py(px(6.0))
                            .rounded(px(tokens.geometry.radius_sm))
                            .bg(if active { c.selected } else { Rgba::TRANSPARENT }.hsla())
                            .hover(move |s| s.bg(c.hover_layer.hsla()))
                            .on_click(move |_, window, cx| {
                                doc_sel.update(cx, |s, cx| s.select_document(ix, window, cx));
                            })
                            .child(
                                Text::new(id_label)
                                    .role(TextRole::Subheadline)
                                    .weight(prism_ui::tokens::Weight::MEDIUM)
                                    .truncate(),
                            )
                            .child(Text::caption(summary).tone(Tone::Secondary).truncate()),
                    );
                }

                let ed_copy = st.doc_editor.clone();
                let inspector = div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .p(px(space.md))
                    .gap(px(space.xs))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Text::caption(format!(
                                    "Document {} of {}",
                                    st.selected_doc_ix + 1,
                                    res.documents.len()
                                ))
                                .tone(Tone::Secondary),
                            )
                            .child(
                                Button::new("doc-copy-json", "Copy JSON")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Copy)
                                    .on_click(move |_, window, cx| {
                                        let txt = ed_copy.read(cx).value().to_string();
                                        cx.write_to_clipboard(ClipboardItem::new_string(txt));
                                        toast(window, cx, Status::Info, "Document JSON copied", None);
                                    }),
                            ),
                    )
                    .child(div().flex_1().min_h_0().child(CodeEditor::new(&st.doc_editor).readonly(true)));

                div().flex_1().min_w_0().min_h_0().flex().child(doc_cards).child(inspector).into_any_element()
            }
            Some(_) => div()
                .flex_1()
                .child(
                    EmptyState::new(IconName::Braces, "No documents matched").message("Adjust your JSON filter query."),
                )
                .into_any_element(),
            None => div()
                .flex_1()
                .child(
                    EmptyState::new(IconName::FileCode, "Select a collection or index")
                        .message("Choose a collection on the left to query JSON documents."),
                )
                .into_any_element(),
        },
        1 => {
            let ins_ed = st.insert_editor.clone();
            let on_ins = callbacks.on_insert.clone();
            let coll = sel_coll;
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .p(px(space.md))
                .flex()
                .flex_col()
                .gap(px(space.sm))
                .child(
                    div().flex().items_center().justify_between().child(Text::headline("Insert Document JSON")).child(
                        disabled_dim(
                            st.read_only || coll.is_none(),
                            Button::new("doc-insert-btn", "Insert Document")
                                .primary()
                                .small()
                                .disabled(st.read_only || coll.is_none())
                                .on_click(move |_, window, cx| {
                                    if let Some(cname) = &coll {
                                        let json = ins_ed.read(cx).value().to_string();
                                        on_ins(cname.clone(), json, window, cx);
                                    }
                                }),
                        ),
                    ),
                )
                .child(div().flex_1().min_h_0().child(CodeEditor::new(&st.insert_editor).readonly(st.read_only)))
                .into_any_element()
        }
        _ => {
            let mut props = PropertyList::new().label_width(160.0);
            if let Some(stats_obj) = st.stats.as_ref().and_then(|v| v.as_object()) {
                for (k, v) in stats_obj {
                    let s = match v {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    props = props.row(k.clone(), s);
                }
            }
            let mut idx_tbl = Table::new("doc-indexes-table", "Collection Indexes")
                .column(TableColumn::new("Name").width(200.0))
                .column(TableColumn::new("Keys / Definition").grow(1.0));
            for idx in &st.indexes {
                let name = idx.get("name").and_then(|v| v.as_str()).unwrap_or("index").to_string();
                let keys = idx.get("key").map(|v| v.to_string()).unwrap_or_else(|| idx.to_string());
                idx_tbl = idx_tbl.row([
                    Text::new(name).weight(prism_ui::tokens::Weight::MEDIUM).truncate().into_any_element(),
                    Text::caption(keys).tone(Tone::Secondary).truncate().into_any_element(),
                ]);
            }

            div()
                .id("doc-meta-scroll")
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scrollbar()
                .p(px(space.md))
                .flex()
                .flex_col()
                .gap(px(space.lg))
                .when(st.stats.is_some(), |d| d.child(Section::new("Collection Statistics").child(props)))
                .child(Section::new("Indexes").child(idx_tbl))
                .into_any_element()
        }
    };

    div()
        .id("document-workbench-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(header)
        .when_some(st.error.clone(), |d, err| d.child(div().p(px(space.xs)).child(Banner::new(Status::Danger, err))))
        .child(div().flex_1().min_h_0().flex().child(coll_list).child(main_pane))
        .into_any_element()
}
