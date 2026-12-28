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
use tokio_util::sync::CancellationToken;

use crate::app::{DOCUMENT_PAGE, DocumentQuery, MongoIndexDraft};
use crate::components::toast;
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
    /// The collection that `stats` and `indexes` are of.
    pub meta_of: Option<String>,
    pub index_form: IndexForm,
    pub aggregation: Aggregation,
    pub active_tab: usize, // 0=Documents, 1=Insert JSON, 2=Indexes & Stats, 3=Aggregate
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

/// What a new index should be.
pub struct IndexForm {
    pub keys: Entity<InputState>,
    pub name: Entity<InputState>,
    pub expire: Entity<InputState>,
    pub partial: Entity<InputState>,
    pub options: Entity<InputState>,
    pub unique: bool,
    pub sparse: bool,
}

impl IndexForm {
    pub fn draft(&self, cx: &App) -> MongoIndexDraft {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        MongoIndexDraft {
            keys: text(&self.keys),
            name: text(&self.name),
            unique: self.unique,
            sparse: self.sparse,
            expire_after_seconds: text(&self.expire),
            partial_filter: text(&self.partial),
            options: text(&self.options),
        }
    }
}

/// A pipeline and what came of it.
pub struct Aggregation {
    pub pipeline: Entity<EditorState>,
    pub options: Entity<InputState>,
    pub output: Entity<EditorState>,
    /// What the output is, such as "orders: 12 documents".
    pub summary: Option<String>,
    pub running: Option<CancellationToken>,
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

/// What an aggregation was run for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AggregationKind {
    Read,
    Write,
    Plan,
}

/// What to do on the pages for one collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CollectionCommand {
    Aggregate,
    Explain,
    StopAggregation,
    CreateIndex,
    DropIndex(String),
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
        let mut input = |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let index_form = IndexForm {
            keys: input("Keys JSON (e.g. {\"customer\":1,\"at\":-1})"),
            name: input("Name (optional)"),
            expire: input("Expires after seconds"),
            partial: input("Partial filter JSON"),
            options: input("Other options JSON (e.g. {\"hidden\":true})"),
            unique: false,
            sparse: false,
        };
        let options = input("Options JSON (e.g. {\"allowDiskUse\":true})");
        let aggregation = Aggregation {
            pipeline: crate::theme::code_editor_no_fold("json", "[\n  { \"$match\": {} }\n]", window, cx),
            options,
            output: crate::theme::code_editor_no_fold("json", "", window, cx),
            summary: None,
            running: None,
        };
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
            meta_of: None,
            index_form,
            aggregation,
            active_tab: 0,
            loading: false,
            error: None,
            query: None,
            pages: vec![None],
            request: 0,
            editing: false,
        }
    }

    /// Turns to another database of the server. Its collections are loaded by the caller.
    pub fn show_database(&mut self, database: String, window: &mut Window, cx: &mut Context<Self>) {
        self.database = database;
        self.collections.clear();
        (self.selected_collection, self.meta_of, self.query, self.result) = (None, None, None, None);
        self.pages = vec![None];
        self.request += 1; // What is still on its way belongs to the other database.
        (self.loading, self.error, self.stats) = (false, None, None);
        self.indexes.clear();
        self.selected_doc_ix = 0;
        if let Some(running) = &self.aggregation.running {
            running.cancel();
        }
        self.show_selected(window, cx);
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

    /// The statistics and indexes that are read for `collection` replace all others.
    pub fn begin_meta(&mut self, collection: String, cx: &mut Context<Self>) {
        self.meta_of = Some(collection);
        self.stats = None;
        self.indexes.clear();
        self.error = None;
        cx.notify();
    }

    /// `None` while another aggregation runs.
    pub fn begin_aggregation(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<CancellationToken> {
        if self.aggregation.running.is_some() {
            return None;
        }
        let cancel = CancellationToken::new();
        self.aggregation.running = Some(cancel.clone());
        // An old answer must not stand under a new pipeline.
        self.aggregation.summary = None;
        self.aggregation.output.update(cx, |ed, cx| ed.set_value("", window, cx));
        self.error = None;
        cx.notify();
        Some(cancel)
    }

    pub fn end_aggregation(
        &mut self,
        collection: &str,
        done: AggregationKind,
        res: Result<DocumentQueryResult, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.aggregation.running = None;
        match res {
            Ok(res) => {
                let count = res.documents.len();
                let what = match done {
                    AggregationKind::Plan => "the server's plan".into(),
                    AggregationKind::Write => "written to the target collection".into(),
                    AggregationKind::Read if res.total > count as u64 => {
                        format!("the first {count} documents. There are more: add a $limit or $skip stage")
                    }
                    AggregationKind::Read => format!("{count} documents"),
                };
                self.aggregation.summary = Some(format!("{collection}: {what}"));
                let text = serde_json::to_string_pretty(&res.documents).unwrap_or_else(|e| e.to_string());
                self.aggregation.output.update(cx, |ed, cx| ed.set_value(text, window, cx));
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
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
    pub on_collection: crate::features::UiFn1<CollectionCommand>,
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
                .child({
                    let tabs = Tabs::new("doc-wb-tabs")
                        .tab_with(
                            "Documents",
                            Some(IconName::Braces),
                            st.result.as_ref().map(|r| r.documents.len().to_string().into()),
                        )
                        .tab("Insert JSON")
                        .tab("Indexes & Stats");
                    let tabs = if st.db_type == DatabaseType::MongoDb { tabs.tab("Aggregate") } else { tabs };
                    tabs.selected(st.active_tab).on_select({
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
                    })
                }),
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
        let (on_meta, doc_c) = (callbacks.on_load_meta.clone(), doc.clone());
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
                    // Not while an edited document keeps the other collection selected.
                    let st = doc_c.read(cx);
                    if st.active_tab == 2 && st.selected_collection.as_ref() == Some(&cname) {
                        on_meta(cname.clone(), window, cx);
                    }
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
        3 => render_aggregation(st, callbacks.on_collection.clone(), cx),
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
                .column(TableColumn::new("Keys").grow(1.0))
                .column(TableColumn::new("Options").grow(1.0))
                .column(TableColumn::new("").width(80.0));
            for idx in &st.indexes {
                let name = idx.get("name").and_then(|v| v.as_str()).unwrap_or("index").to_string();
                let run = callbacks.on_collection.clone();
                let drop = (st.db_type == DatabaseType::MongoDb && name != "_id_").then(|| {
                    let name = name.clone();
                    Button::new(SharedString::from(format!("doc-index-drop-{name}")), "Delete…")
                        .ghost()
                        .small()
                        .disabled(st.read_only || st.loading)
                        .on_click(move |_, window, cx| run(CollectionCommand::DropIndex(name.clone()), window, cx))
                });
                idx_tbl = idx_tbl.row([
                    Text::new(name).weight(prism_ui::tokens::Weight::MEDIUM).truncate().into_any_element(),
                    Text::caption(index_keys(idx)).tone(Tone::Secondary).truncate().into_any_element(),
                    Text::caption(index_options(idx)).tone(Tone::Secondary).truncate().into_any_element(),
                    div().children(drop).into_any_element(),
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
                .when(st.db_type == DatabaseType::MongoDb && st.meta_of.is_some(), |d| {
                    d.child(render_index_form(doc, callbacks.on_collection.clone(), cx))
                })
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

/// Such as "customer: 1, at: -1".
fn index_keys(index: &serde_json::Value) -> String {
    let text = |key: &serde_json::Value, name: &str| key.get(name).and_then(|v| v.as_str()).map(String::from);
    let keys = index.get("keys").and_then(|keys| keys.as_array()).and_then(|keys| {
        let keys = keys.iter().map(|key| Some(format!("{}: {}", text(key, "field")?, text(key, "direction")?)));
        keys.collect::<Option<Vec<_>>>()
    });
    keys.map(|keys| keys.join(", ")).unwrap_or_else(|| index.to_string())
}

/// What the server told about an index besides its keys.
fn index_options(index: &serde_json::Value) -> String {
    if index.get("properties_complete").and_then(|v| v.as_bool()) == Some(false) {
        return "not read".into();
    }
    let flag =
        |key: &str, name: &str| (index.get(key).and_then(|v| v.as_bool()) == Some(true)).then(|| name.to_string());
    let value = |key: &str| index.get(key).filter(|v| !v.is_null());
    let text = |v: &serde_json::Value| v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
    let options = [
        flag("is_unique", "unique"),
        flag("is_sparse", "sparse"),
        flag("hidden", "hidden"),
        value("expire_after_seconds").map(|v| format!("expires after {v} s")),
        value("partial_filter_expression").map(|v| format!("only {}", text(v))),
        value("extra_options").map(text),
    ];
    options.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

fn render_index_form(
    doc: &Entity<DocumentWorkbenchState>,
    run: crate::features::UiFn1<CollectionCommand>,
    cx: &App,
) -> AnyElement {
    let st = doc.read(cx);
    let form = &st.index_form;
    let input = |state: &Entity<InputState>, width: f32| {
        div().w(px(width)).child(control_sized(Input::new(state), ControlSize::Small, cx))
    };
    let check = |id, label, on: bool, set: fn(&mut IndexForm, bool)| {
        let doc = doc.clone();
        Checkbox::new(id).label(label).checked(on).disabled(st.read_only).on_change(move |on, _, cx| {
            doc.update(cx, |st, cx| {
                set(&mut st.index_form, on);
                cx.notify();
            });
        })
    };
    let row = || div().flex().flex_wrap().items_center().gap(px(16.0));
    let title = format!("New Index on {}", st.meta_of.as_deref().unwrap_or_default());
    Section::new(title)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(row().child(input(&form.keys, 340.0)).child(input(&form.name, 200.0)))
                .child(
                    row()
                        .child(check("doc-index-unique", "Unique", form.unique, |form, on| form.unique = on))
                        .child(check("doc-index-sparse", "Sparse", form.sparse, |form, on| form.sparse = on))
                        .child(input(&form.expire, 170.0))
                        .child(input(&form.partial, 230.0)),
                )
                .child(
                    row().child(input(&form.options, 340.0)).child(
                        Button::new("doc-index-create", "Create Index")
                            .primary()
                            .small()
                            .loading(st.loading)
                            .disabled(st.read_only)
                            .on_click(move |_, window, cx| run(CollectionCommand::CreateIndex, window, cx)),
                    ),
                ),
        )
        .into_any_element()
}

fn render_aggregation(
    st: &DocumentWorkbenchState,
    run: crate::features::UiFn1<CollectionCommand>,
    cx: &App,
) -> AnyElement {
    let separator = cx.prism().colors().separator;
    let agg = &st.aggregation;
    let on = |command: CollectionCommand| {
        let run = run.clone();
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| run(command.clone(), window, cx)
    };
    let idle = agg.running.is_none();
    let title = match &st.selected_collection {
        Some(name) => format!("Pipeline on {name}"),
        None => "Select a collection on the left".into(),
    };
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().child(Text::headline(title).truncate()))
                .child(div().w(px(230.0)).child(control_sized(Input::new(&agg.options), ControlSize::Small, cx)))
                .child(
                    Button::new("doc-agg-explain", "Explain")
                        .ghost()
                        .small()
                        .disabled(!idle || st.selected_collection.is_none())
                        .on_click(on(CollectionCommand::Explain)),
                )
                .when(!idle, |d| {
                    let stop = Button::new("doc-agg-stop", "Stop").small();
                    d.child(stop.on_click(on(CollectionCommand::StopAggregation)))
                })
                .child(
                    Button::new("doc-agg-run", "Run")
                        .primary()
                        .small()
                        .loading(!idle)
                        .disabled(!idle || st.selected_collection.is_none())
                        .on_click(on(CollectionCommand::Aggregate)),
                ),
        )
        .child(div().h(px(200.0)).flex_shrink_0().child(CodeEditor::new(&agg.pipeline)))
        .children(agg.summary.clone().map(|text| Text::caption(text).tone(Tone::Secondary)))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(separator.hsla())
                .child(CodeEditor::new(&agg.output).readonly(true)),
        )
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
    fn an_aggregation_says_what_it_shows(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        cx.add_empty_window().update(|window, cx| {
            let new = DocumentWorkbenchState::new;
            let doc = cx.new(|cx| new("c".into(), DatabaseType::MongoDb, "shop".into(), false, window, cx));
            doc.update(cx, |s, cx| {
                s.begin_aggregation(window, cx).expect("free");
                assert!(s.begin_aggregation(window, cx).is_none(), "one at a time");
                let res = Ok(page(0, 100, 101, true, None));
                s.end_aggregation("orders", AggregationKind::Read, res, window, cx);
                assert!(s.aggregation.summary.as_ref().unwrap().contains("There are more"));
                assert!(s.aggregation.output.read(cx).value().contains("\"_id\": 99"));
                s.begin_aggregation(window, cx).expect("free again");
                assert!(s.aggregation.output.read(cx).value().is_empty());
                s.end_aggregation("orders", AggregationKind::Read, Err("no".into()), window, cx);
                assert_eq!((&s.aggregation.summary, s.error.as_deref()), (&None, Some("no")));
            });
        });
        let index = serde_json::json!({
            "name": "a", "keys": [{ "field": "customer", "direction": "1" }, { "field": "at", "direction": "-1" }],
            "is_unique": true, "expire_after_seconds": 60, "properties_complete": true, "extra_options": null,
        });
        assert_eq!(index_keys(&index), "customer: 1, at: -1");
        assert_eq!(index_options(&index), "unique, expires after 60 s");
        assert_eq!(index_options(&serde_json::json!({ "properties_complete": false })), "not read");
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
