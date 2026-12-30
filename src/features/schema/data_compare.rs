use std::collections::HashMap;

use dbx_core::data_compare::DataCompareFromTablesPreparation;
use dbx_core::db::QueryResult;
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::{AnyElement, App, Context, Entity, Subscription, Window, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;

use crate::components::{ProviderIcon, disabled_dim};
use crate::features::data_grid::GridTableDelegate;
use crate::features::schema::diff::ConnectionChoice;
use crate::theme::NavicatPalette;

pub struct DataCompareState {
    pub source_select: Entity<SelectState<Vec<ConnectionChoice>>>,
    pub target_select: Entity<SelectState<Vec<ConnectionChoice>>>,
    pub source_conn_id: String,
    pub target_conn_id: String,
    pub conn_meta: HashMap<String, (DatabaseType, bool)>,
    pub source_table_input: Entity<InputState>,
    pub target_table_input: Entity<InputState>,
    pub keys_input: Entity<InputState>,
    pub source_table: String,
    pub target_table: String,
    pub key_columns_csv: String,
    pub running: bool,
    pub prep: Option<DataCompareFromTablesPreparation>,
    pub diff_table: Option<Entity<TableState<GridTableDelegate>>>,
    pub error: Option<String>,
    _subs: Vec<Subscription>,
}

impl DataCompareState {
    pub fn new(
        connections: &[ConnectionConfig],
        active_conn_id: Option<&str>,
        default_table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let conn_meta: HashMap<String, (DatabaseType, bool)> =
            connections.iter().map(|c| (c.id.clone(), (c.db_type, c.read_only))).collect();
        let choices: Vec<ConnectionChoice> = connections
            .iter()
            .map(|c| ConnectionChoice { id: c.id.clone(), label: format!("{} ({})", c.name, c.db_type.as_str()) })
            .collect();
        let src_ix = active_conn_id
            .and_then(|id| choices.iter().position(|c| c.id == id))
            .or_else(|| (!choices.is_empty()).then_some(0))
            .map(|i| gpui_kit::component::IndexPath::default().row(i));
        let tgt_ix = if choices.len() > 1 { Some(gpui_kit::component::IndexPath::default().row(1)) } else { src_ix };
        let source_select = cx.new(|cx| SelectState::new(choices.clone(), src_ix, window, cx).searchable(true));
        let target_select = cx.new(|cx| SelectState::new(choices, tgt_ix, window, cx).searchable(true));
        let source_conn_id = source_select.read(cx).selected_value().cloned().unwrap_or_default();
        let target_conn_id = target_select.read(cx).selected_value().cloned().unwrap_or_default();

        let source_table_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("source table");
            s.set_value(default_table.clone(), window, cx);
            s
        });
        let target_table_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("target table");
            s.set_value(default_table.clone(), window, cx);
            s
        });
        let keys_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("key columns (e.g. id)");
            s.set_value("id", window, cx);
            s
        });

        let s_src = cx.subscribe(&source_select, |this, _, ev, cx| {
            if let SelectEvent::Confirm(Some(id)) = ev {
                this.source_conn_id = id.clone();
                this.discard_result(cx);
            }
        });
        let s_tgt = cx.subscribe(&target_select, |this, _, ev, cx| {
            if let SelectEvent::Confirm(Some(id)) = ev {
                this.target_conn_id = id.clone();
                this.discard_result(cx);
            }
        });
        let s1 = cx.subscribe(&source_table_input, |this, inp, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                this.source_table = inp.read(cx).value().to_string();
            }
        });
        let s2 = cx.subscribe(&target_table_input, |this, inp, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                this.target_table = inp.read(cx).value().to_string();
            }
        });
        let s3 = cx.subscribe(&keys_input, |this, inp, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                this.key_columns_csv = inp.read(cx).value().to_string();
            }
        });

        Self {
            source_select,
            target_select,
            source_conn_id,
            target_conn_id,
            conn_meta,
            source_table_input,
            target_table_input,
            keys_input,
            source_table: default_table.clone(),
            target_table: default_table,
            key_columns_csv: "id".into(),
            running: false,
            prep: None,
            diff_table: None,
            error: None,
            _subs: vec![s_src, s_tgt, s1, s2, s3],
        }
    }

    /// The statements are only valid for the two connections that were compared.
    fn discard_result(&mut self, cx: &mut Context<Self>) {
        self.prep = None;
        self.error = None;
        cx.notify();
    }

    pub fn set_result(&mut self, prep: DataCompareFromTablesPreparation, window: &mut Window, cx: &mut Context<Self>) {
        self.running = false;
        self.error = None;
        let mut rows = Vec::new();
        for r in &prep.result.added {
            rows.push(vec![
                serde_json::json!("ADDED"),
                serde_json::json!(r.key),
                serde_json::json!(serde_json::to_string(&r.values).unwrap_or_default()),
            ]);
        }
        for r in &prep.result.modified {
            rows.push(vec![
                serde_json::json!("MODIFIED"),
                serde_json::json!(r.key),
                serde_json::json!(serde_json::to_string(&r.changes).unwrap_or_default()),
            ]);
        }
        for r in &prep.result.removed {
            rows.push(vec![
                serde_json::json!("REMOVED"),
                serde_json::json!(r.key),
                serde_json::json!(serde_json::to_string(&r.values).unwrap_or_default()),
            ]);
        }

        let qr = QueryResult {
            deferred_large_value_cells: Vec::new(),
            columns: vec!["status".into(), "key".into(), "detail".into()],
            column_types: vec!["TEXT".into(), "TEXT".into(), "TEXT".into()],
            column_sortables: vec![true; 3],
            spatial_columns: Vec::new(),
            spatial_values: Vec::new(),
            rows,
            raw_key_cells: Vec::new(),
            raw_blob_cells: None,
            affected_rows: 0,
            execution_time_ms: 0,
            server_execute_time_us: None,
            query_timings_ms: None,
            truncated: prep.source_truncated || prep.target_truncated,
            session_id: None,
            has_more: false,
            elasticsearch_raw_body: None,
            messages: Vec::new(),
        };
        let del = GridTableDelegate::from_result(&qr);
        self.diff_table = Some(cx.new(|cx| TableState::new(del, window, cx).col_resizable(true)));
        self.prep = Some(prep);
        cx.notify();
    }
}

pub struct DataCompareCallbacks {
    pub on_compare: crate::features::UiFn,
    pub on_apply_sync: crate::features::UiFn1<Vec<String>>,
}

pub fn render_data_compare_view(
    dc: &Entity<DataCompareState>,
    callbacks: DataCompareCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let st = dc.read(cx);

    let on_compare = callbacks.on_compare.clone();
    let on_apply = callbacks.on_apply_sync.clone();
    let sync_stmts = st.prep.as_ref().map(|p| p.sync_statements.clone()).unwrap_or_default();
    let src_type = st.conn_meta.get(&st.source_conn_id).map(|m| m.0);
    let tgt_meta = st.conn_meta.get(&st.target_conn_id).copied();
    let tgt_ro = tgt_meta.is_some_and(|m| m.1);
    let sync_ok = !tgt_ro && st.prep.as_ref().is_some_and(|p| p.sync_eligible && !p.sync_statements.is_empty());

    let toolbar = div()
        .flex()
        .flex_shrink_0()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(6.0))
        .bg(pal.toolbar_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .when_some(src_type, |d, ty| d.child(ProviderIcon::new(ty).size(15.0)))
                .child(div().w(px(160.0)).child(control_sized(Select::new(&st.source_select), ControlSize::Small, cx)))
                .child(div().w(px(120.0)).child(control_sized(
                    Input::new(&st.source_table_input),
                    ControlSize::Small,
                    cx,
                )))
                .child(Icon::new(IconName::ArrowRight).size(13.0).tone(Tone::Secondary))
                .when_some(tgt_meta.map(|m| m.0), |d, ty| d.child(ProviderIcon::new(ty).size(15.0)))
                .child(div().w(px(160.0)).child(control_sized(Select::new(&st.target_select), ControlSize::Small, cx)))
                .child(div().w(px(120.0)).child(control_sized(
                    Input::new(&st.target_table_input),
                    ControlSize::Small,
                    cx,
                )))
                .child(div().w(px(90.0)).child(control_sized(Input::new(&st.keys_input), ControlSize::Small, cx))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(tgt_ro, |d| d.child(Badge::new("Target Read-only").status(Status::Warning)))
                .when_some(st.prep.as_ref(), |d, p| {
                    d.child(Badge::new(format!("+{}", p.result.added.len())).status(Status::Success))
                        .child(Badge::new(format!("~{}", p.result.modified.len())).status(Status::Warning))
                        .child(Badge::new(format!("-{}", p.result.removed.len())).status(Status::Danger))
                })
                .child(
                    Button::new("dc-run-btn", "Compare Rows")
                        .primary()
                        .small()
                        .loading(st.running)
                        .disabled(st.running || st.source_table.trim().is_empty())
                        .on_click(move |_, window, cx| on_compare(window, cx)),
                )
                .child(disabled_dim(
                    !sync_ok,
                    Button::new("dc-sync-btn", "Apply Sync")
                        .outline()
                        .small()
                        .disabled(!sync_ok)
                        .on_click(move |_, window, cx| on_apply(sync_stmts.clone(), window, cx)),
                )),
        );

    let body: AnyElement = match &st.diff_table {
        Some(tbl) => div()
            .flex_1()
            .min_h_0()
            .p(px(space.xs))
            .child(DataTable::new(tbl).stripe(true).bordered(true))
            .into_any_element(),
        None => div()
            .flex_1()
            .child(EmptyState::new(IconName::Table, "Data Compare").message(
                "Choose source/target connections, tables, and key column(s) to compare rows and generate sync SQL.",
            ))
            .into_any_element(),
    };

    div()
        .id("data-compare-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(toolbar)
        .when_some(st.error.clone(), |d, err| d.child(div().p(px(space.xs)).child(Banner::new(Status::Danger, err))))
        .child(body)
        .into_any_element()
}
