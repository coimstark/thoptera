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

use crate::app::{DOCUMENT_PAGE, DocumentQuery};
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
    /// What the shown documents were asked with. The fields above may have changed since.
    pub query: Option<DocumentQuery>,
    /// The cursor each page up to the shown one started from. `None` where a store can skip.
    pub pages: Vec<Option<String>>,
    /// Counts the requests, so that a slow answer never replaces a newer one.
    pub request: usize,
    /// The editor holds the selected document for changing it.
    pub editing: bool,
}

/// Which page to load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentPage {
    /// The first one, for this query.
    First(DocumentQuery),
    Previous,
    Next,
    Reload,
}

/// What to do to the selected document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentCommand {
    Save,
    Delete,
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
            query: None,
            pages: vec![None],
            request: 0,
            editing: false,
        }
    }

    /// Only MongoDB returns documents in a form that keeps the type of every value.
    pub fn can_edit(&self) -> bool {
        !self.read_only && self.db_type == DatabaseType::MongoDb && self.canonical().is_some()
    }

    /// The selected document in canonical Extended JSON.
    pub fn canonical(&self) -> Option<&serde_json::Value> {
        self.result.as_ref()?.extended_documents.as_ref()?.get(self.selected_doc_ix)
    }

    pub fn has_unsaved_edit(&self, cx: &App) -> bool {
        let changed = |doc: &serde_json::Value| {
            serde_json::from_str::<serde_json::Value>(&self.doc_editor.read(cx).value()).ok().as_ref() != Some(doc)
        };
        self.editing && self.canonical().is_some_and(changed)
    }

    pub fn set_editing(&mut self, editing: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = editing && self.can_edit();
        self.show_selected(window, cx);
    }

    fn show_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.result.as_ref().and_then(|res| res.documents.get(self.selected_doc_ix));
        let doc = if self.editing { self.canonical() } else { shown };
        let text = doc.and_then(|doc| serde_json::to_string_pretty(doc).ok()).unwrap_or_else(|| "{}".into());
        self.doc_editor.update(cx, |ed, cx| ed.set_value(text, window, cx));
        cx.notify();
    }

    /// Prepares loading `page`: the query, where to start, and the number of the request.
    /// `None` if there is nothing to load, or while a document is being edited.
    pub fn begin_load(&mut self, page: DocumentPage) -> Option<(DocumentQuery, u64, Option<String>, usize)> {
        if self.editing {
            return None;
        }
        match page {
            DocumentPage::First(query) => (self.query, self.pages) = (Some(query), vec![None]),
            DocumentPage::Previous if self.pages.len() > 1 => drop(self.pages.pop()),
            DocumentPage::Next if self.has_next() => {
                self.pages.push(self.result.as_ref().and_then(|res| res.next_cursor.clone()));
            }
            DocumentPage::Previous | DocumentPage::Next => return None,
            DocumentPage::Reload => {}
        }
        let query = self.query.clone()?;
        self.selected_collection = Some(query.collection.clone());
        self.request += 1;
        self.loading = true;
        self.error = None;
        // Documents of another page must not stay under the new page's number.
        self.result = None;
        Some((query, self.skip(), self.pages.last().cloned().flatten(), self.request))
    }

    fn skip(&self) -> u64 {
        (self.pages.len() as u64 - 1) * DOCUMENT_PAGE
    }

    pub fn has_next(&self) -> bool {
        let Some(res) = &self.result else { return false };
        let shown = res.documents.len() as u64;
        res.next_cursor.is_some()
            || (self.db_type != DatabaseType::DynamoDb
                && shown >= DOCUMENT_PAGE
                && (!res.total_is_exact || self.skip() + shown < res.total))
    }

    /// Such as "101–200 of 1234". An estimate is called one.
    pub fn range_label(&self) -> String {
        let Some(res) = &self.result else { return String::new() };
        let (from, shown) = (self.skip(), res.documents.len() as u64);
        if shown == 0 {
            return "0 documents".into();
        }
        let to = from + shown;
        let of = if !self.has_next() {
            format!(" of {to}")
        } else if self.db_type == DatabaseType::DynamoDb || res.total <= to {
            " of more".into()
        } else {
            format!(" of {}{}", if res.total_is_exact { "" } else { "about " }, res.total)
        };
        format!("{}–{to}{of}", from + 1)
    }

    pub fn set_documents_result(&mut self, res: DocumentQueryResult, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_doc_ix = 0;
        self.result = Some(res);
        self.loading = false;
        self.error = None;
        self.editing = false;
        self.show_selected(window, cx);
    }

    pub fn select_document(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            self.selected_doc_ix = ix;
            self.show_selected(window, cx);
        }
    }
}

pub struct DocumentWorkbenchCallbacks {
    pub on_refresh: crate::features::UiFn,
    pub on_load: crate::features::UiFn1<DocumentPage>,
    pub on_document: crate::features::UiFn1<DocumentCommand>,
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
    let on_find = callbacks.on_load.clone();
    let on_meta = callbacks.on_load_meta.clone();
    let sel_coll = st.selected_collection.clone();
    let filt_inp = st.filter_input.clone();
    let sort_inp = st.sort_input.clone();

    let header = div()
        .min_h(px(34.0))
        .flex()
        .flex_wrap()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(space.xs))
        .px(px(10.0))
        .py(px(4.0))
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
                        .disabled(sel_coll.is_none() || st.editing)
                        .on_click({
                            let coll = sel_coll.clone();
                            move |_, window, cx| {
                                if let Some(collection) = coll.clone() {
                                    let filter = filt_inp.read(cx).value().to_string();
                                    let sort = sort_inp.read(cx).value().to_string();
                                    on_find(
                                        DocumentPage::First(DocumentQuery { collection, filter, sort }),
                                        window,
                                        cx,
                                    );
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
        let on_f = callbacks.on_load.clone();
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
                    let collection = cname.clone();
                    let filter = f_inp.read(cx).value().to_string();
                    let sort = s_inp.read(cx).value().to_string();
                    on_f(DocumentPage::First(DocumentQuery { collection, filter, sort }), window, cx);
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
                            .flex_wrap()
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
                                div()
                                    .flex()
                                    .gap(px(space.xs))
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
                                    )
                                    .when(st.can_edit(), |row| {
                                        let edit = |id, label, editing: bool| {
                                            let doc = doc.clone();
                                            Button::new(id, label).ghost().small().on_click(move |_, window, cx| {
                                                doc.update(cx, |s, cx| s.set_editing(editing, window, cx));
                                            })
                                        };
                                        let run = |command: DocumentCommand| {
                                            let run = callbacks.on_document.clone();
                                            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                                                run(command, window, cx)
                                            }
                                        };
                                        if st.editing {
                                            row.child(edit("doc-edit-cancel", "Cancel", false)).child(
                                                Button::new("doc-save", "Save")
                                                    .primary()
                                                    .small()
                                                    .loading(st.loading)
                                                    .on_click(run(DocumentCommand::Save)),
                                            )
                                        } else {
                                            row.child(edit("doc-edit", "Edit", true)).child(
                                                Button::new("doc-delete", "Delete…")
                                                    .ghost()
                                                    .small()
                                                    .on_click(run(DocumentCommand::Delete)),
                                            )
                                        }
                                    }),
                            ),
                    )
                    .when(st.editing, |d| {
                        d.child(
                            Text::caption(
                                "Extended JSON: every value keeps its type, such as {\"$numberInt\": \"5\"}.",
                            )
                            .tone(Tone::Secondary),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(CodeEditor::new(&st.doc_editor).readonly(!st.editing || st.loading)),
                    );

                div().flex_1().min_w_0().min_h_0().flex().child(doc_cards).child(inspector).into_any_element()
            }
            Some(_) => div()
                .flex_1()
                .child(
                    EmptyState::new(IconName::Braces, "No documents matched").message("Adjust your JSON filter query."),
                )
                .into_any_element(),
            None if st.loading => {
                div().flex_1().child(EmptyState::new(IconName::Braces, "Loading…")).into_any_element()
            }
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
        .when(st.active_tab == 0 && st.query.is_some(), |d| {
            let step = |id, icon, label, page: DocumentPage, enabled: bool| {
                let load = callbacks.on_load.clone();
                IconButton::new(id, icon, label)
                    .small()
                    .variant(ButtonVariant::Ghost)
                    .disabled(!enabled || st.loading || st.editing)
                    .on_click(move |_, window, cx| load(page.clone(), window, cx))
            };
            d.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_end()
                    .gap(px(space.xs))
                    .h(px(28.0))
                    .px(px(10.0))
                    .bg(pal.toolbar_bg.hsla())
                    .border_t_1()
                    .border_color(pal.separator.hsla())
                    .child(Text::caption(st.range_label()).tone(Tone::Secondary))
                    .child(step(
                        "doc-prev",
                        IconName::ChevronLeft,
                        "Previous page",
                        DocumentPage::Previous,
                        st.pages.len() > 1,
                    ))
                    .child(step("doc-next", IconName::ChevronRight, "Next page", DocumentPage::Next, st.has_next())),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(from: u64, count: u64, total: u64, exact: bool, cursor: Option<&str>) -> DocumentQueryResult {
        let typed = |n: u64| serde_json::json!({ "_id": { "$numberInt": n.to_string() } });
        DocumentQueryResult {
            documents: (from..from + count).map(|n| serde_json::json!({ "_id": n })).collect(),
            raw_documents: None,
            extended_documents: Some((from..from + count).map(typed).collect()),
            total,
            total_is_exact: exact,
            next_cursor: cursor.map(String::from),
        }
    }

    #[gpui_kit::test]
    fn every_page_can_be_reached_and_an_edit_is_kept(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        cx.add_empty_window().update(|window, cx| {
            let new = |db_type, window: &mut Window, cx: &mut App| {
                cx.new(|cx| DocumentWorkbenchState::new("c".into(), db_type, "shop".into(), false, window, cx))
            };
            let query = DocumentQuery { collection: "orders".into(), ..Default::default() };
            let doc = new(DatabaseType::MongoDb, window, cx);
            doc.update(cx, |s, cx| {
                assert_eq!(s.begin_load(DocumentPage::Next), None, "nothing was asked for yet");
                let first = s.begin_load(DocumentPage::First(query.clone()));
                assert_eq!(first, Some((query.clone(), 0, None, 1)));
                s.set_documents_result(page(0, 100, 150, true, None), window, cx);
                assert_eq!((s.range_label().as_str(), s.has_next()), ("1–100 of 150", true));
                assert_eq!(s.begin_load(DocumentPage::Next).map(|load| load.1), Some(100));
                assert!(s.result.is_none(), "the first page is not shown as the second");
                s.set_documents_result(page(100, 50, 150, true, None), window, cx);
                assert_eq!((s.range_label().as_str(), s.has_next()), ("101–150 of 150", false));
                assert_eq!(s.begin_load(DocumentPage::Next), None);

                s.set_editing(true, window, cx);
                assert!(s.doc_editor.read(cx).value().contains("$numberInt"), "types are shown");
                assert!(!s.has_unsaved_edit(cx));
                s.doc_editor.update(cx, |ed, cx| ed.set_value("{\"unfinished", window, cx));
                assert!(s.has_unsaved_edit(cx));
                s.select_document(1, window, cx);
                assert_eq!(s.selected_doc_ix, 0);
                assert_eq!(s.begin_load(DocumentPage::Previous), None);
                assert_eq!(s.doc_editor.read(cx).value().as_ref(), "{\"unfinished");
                s.set_editing(false, window, cx);
                assert!(!s.has_unsaved_edit(cx));
                assert_eq!(s.begin_load(DocumentPage::Previous).map(|load| load.1), Some(0));

                s.set_documents_result(page(0, 100, 5000, false, None), window, cx);
                assert_eq!(s.range_label(), "1–100 of about 5000");
                s.set_documents_result(page(0, 100, 100, true, None), window, cx);
                assert!(!s.has_next(), "exactly one full page");
            });
            // DynamoDB continues from a cursor and does not know a total.
            new(DatabaseType::DynamoDb, window, cx).update(cx, |s, cx| {
                s.begin_load(DocumentPage::First(query));
                s.set_documents_result(page(0, 100, 100, true, Some("after 100")), window, cx);
                assert_eq!((s.range_label().as_str(), s.can_edit()), ("1–100 of more", false));
                let next = s.begin_load(DocumentPage::Next).expect("a second page");
                assert_eq!(next.2.as_deref(), Some("after 100"));
            });
        });
    }
}
