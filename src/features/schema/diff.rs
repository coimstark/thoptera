use std::collections::HashMap;

use dbx_sql::schema_diff::SchemaDiffPreparation;
use dbx_sql::sql_dialect::is_schema_aware;
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::component::diff::DiffState;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::{AnyElement, App, Context, Entity, Subscription, Window, div, prelude::FluentBuilder as _, px};
use prism_ui::components::engineering::{DiffView, diff_state};
use prism_ui::prelude::*;

use crate::components::ProviderIcon;
use crate::theme::NavicatPalette;

#[derive(Clone, Debug)]
pub struct ConnectionChoice {
    pub id: String,
    pub label: String,
}

impl SelectItem for ConnectionChoice {
    type Value = String;
    fn title(&self) -> gpui_kit::SharedString {
        self.label.clone().into()
    }
    fn value(&self) -> &Self::Value {
        &self.id
    }
}

pub struct SchemaDiffState {
    pub source_select: Entity<SelectState<Vec<ConnectionChoice>>>,
    pub target_select: Entity<SelectState<Vec<ConnectionChoice>>>,
    pub source_conn_id: Option<String>,
    pub target_conn_id: Option<String>,
    /// The schema of each side, or the database where the engine has no schemas. Empty
    /// means the one the connection opens.
    schema_inputs: [Entity<InputState>; 2],
    pub conn_types: HashMap<String, DatabaseType>,
    pub running: bool,
    pub deploying: bool,
    pub prep: Option<SchemaDiffPreparation>,
    pub sync_statements: Vec<String>,
    pub diff_view_state: Option<Entity<DiffState>>,
    pub error: Option<String>,
    _subs: Vec<Subscription>,
}

impl SchemaDiffState {
    pub fn new(
        connections: &[ConnectionConfig],
        active_conn_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let conn_types: HashMap<String, DatabaseType> = connections.iter().map(|c| (c.id.clone(), c.db_type)).collect();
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
        let source_conn_id = source_select.read(cx).selected_value().cloned();
        let target_conn_id = target_select.read(cx).selected_value().cloned();

        let s1 = cx.subscribe(&source_select, |this, _, ev, cx| {
            if let SelectEvent::Confirm(Some(id)) = ev {
                this.source_conn_id = Some(id.clone());
                this.discard_result(cx);
            }
        });
        let s2 = cx.subscribe(&target_select, |this, _, ev, cx| {
            if let SelectEvent::Confirm(Some(id)) = ev {
                this.target_conn_id = Some(id.clone());
                this.discard_result(cx);
            }
        });

        let schema_inputs = [(); 2].map(|()| cx.new(|cx| InputState::new(window, cx).placeholder("Default schema")));
        let mut subs = vec![s1, s2];
        for input in &schema_inputs {
            subs.push(cx.subscribe(input, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.discard_result(cx);
                }
            }));
        }

        Self {
            source_select,
            target_select,
            source_conn_id,
            target_conn_id,
            schema_inputs,
            conn_types,
            running: false,
            deploying: false,
            prep: None,
            sync_statements: Vec::new(),
            diff_view_state: None,
            error: None,
            _subs: subs,
        }
    }

    /// Source and target with the schemas chosen here.
    pub fn sides(&self, connections: &[ConnectionConfig], cx: &App) -> Option<[ConnectionConfig; 2]> {
        let side = |id: &Option<String>, input: &Entity<InputState>| {
            let mut config = connections.iter().find(|c| Some(&c.id) == id.as_ref())?.clone();
            let schema = input.read(cx).value().trim().to_string();
            if !schema.is_empty() {
                if !is_schema_aware(config.db_type) {
                    config.database = Some(schema.clone());
                }
                config.default_schema = Some(schema);
            }
            Some(config)
        };
        let [source, target] = &self.schema_inputs;
        Some([side(&self.source_conn_id, source)?, side(&self.target_conn_id, target)?])
    }

    /// A script is only valid for the two schemas that were compared, and only once.
    pub fn discard_result(&mut self, cx: &mut Context<Self>) {
        self.prep = None;
        self.sync_statements.clear();
        self.diff_view_state = None;
        self.error = None;
        cx.notify();
    }

    pub fn set_preparation(&mut self, prep: SchemaDiffPreparation, cx: &mut Context<Self>) {
        self.running = false;
        self.error = None;
        let patch = build_unified_schema_patch(&prep);
        match diff_state(&patch, cx) {
            Ok(view) => self.diff_view_state = Some(view),
            Err(err) => self.error = Some(format!("The differences cannot be shown: {err}")),
        }
        // Exactly the script that is shown.
        self.sync_statements = dbx_sql::sql::split_sql_statements(&prep.sync_sql);
        self.prep = Some(prep);
        cx.notify();
    }
}

/// What differs, and below it the whole script that a deployment runs.
fn build_unified_schema_patch(prep: &SchemaDiffPreparation) -> String {
    let mut lines: Vec<(char, String)> = Vec::new();
    let mut add = |mark: char, text: &str| lines.extend(text.lines().map(|line| (mark, line.to_owned())));
    for d in &prep.diffs {
        match d.diff_type.as_str() {
            "added" => {
                add('+', &format!("-- {} is missing in the target", d.name));
                add('+', d.ddl.as_deref().unwrap_or_default());
            }
            "removed" => {
                add('-', &format!("-- {} exists only in the target", d.name));
                add('-', d.target_ddl.as_deref().unwrap_or_default());
            }
            _ => {
                add(' ', &format!("-- {} is different", d.name));
                for column in d.columns.iter().flatten() {
                    let mark = if column.diff_type == "removed" { '-' } else { '+' };
                    add(mark, &format!("--   column {} ({})", column.name, column.diff_type));
                }
            }
        }
    }
    if !prep.sync_sql.trim().is_empty() {
        add('+', "-- The script for the target:");
        add('+', &prep.sync_sql);
    }
    // The numbers of the header have to agree with the lines, or the text is not a patch.
    let count = |other: char| lines.iter().filter(|(mark, _)| *mark != other).count();
    let range = |count: usize| format!("{},{count}", count.min(1));
    let header = format!("@@ -{} +{} @@", range(count('+')), range(count('-')));
    let body: String = lines.iter().map(|(mark, line)| format!("{mark}{line}\n")).collect();
    format!("--- a/target_schema.sql\n+++ b/sync_migration.sql\n{header}\n{body}")
}

pub struct SchemaDiffCallbacks {
    pub on_compare: crate::features::UiFn,
    pub on_deploy: crate::features::UiFn1<Vec<String>>,
}

pub fn render_schema_diff_view(
    diff: &Entity<SchemaDiffState>,
    callbacks: SchemaDiffCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let st = diff.read(cx);
    let src_type = st.source_conn_id.as_ref().and_then(|id| st.conn_types.get(id)).copied();
    let tgt_type = st.target_conn_id.as_ref().and_then(|id| st.conn_types.get(id)).copied();

    let on_compare = callbacks.on_compare.clone();
    let on_deploy = callbacks.on_deploy.clone();
    let stmts = st.sync_statements.clone();
    let diff_count = st.prep.as_ref().map(|p| p.diffs.len()).unwrap_or(0);

    let schema_field =
        |ix: usize| div().w(px(110.0)).child(control_sized(Input::new(&st.schema_inputs[ix]), ControlSize::Small, cx));

    let toolbar = div()
        .flex()
        .flex_shrink_0()
        .flex_wrap()
        .items_center()
        .justify_between()
        .min_h(px(34.0))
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
                .gap(px(space.xs))
                .child(Text::caption("Source:").tone(Tone::Secondary))
                .when_some(src_type, |d, ty| d.child(ProviderIcon::new(ty).size(16.0)))
                .child(div().w(px(180.0)).child(control_sized(Select::new(&st.source_select), ControlSize::Small, cx)))
                .child(schema_field(0))
                .child(Icon::new(IconName::ArrowRight).size(13.0).tone(Tone::Secondary))
                .child(Text::caption("Target:").tone(Tone::Secondary))
                .when_some(tgt_type, |d, ty| d.child(ProviderIcon::new(ty).size(16.0)))
                .child(div().w(px(180.0)).child(control_sized(Select::new(&st.target_select), ControlSize::Small, cx)))
                .child(schema_field(1)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space.xs))
                .when(diff_count > 0, |d| {
                    d.child(Badge::new(format!("{diff_count} table diff(s)")).status(Status::Warning))
                })
                .child(
                    Button::new("sd-compare-btn", "Compare")
                        .primary()
                        .small()
                        .loading(st.running)
                        .disabled(
                            st.source_conn_id.is_none() || st.target_conn_id.is_none() || st.running || st.deploying,
                        )
                        .on_click(move |_, window, cx| on_compare(window, cx)),
                )
                .child(
                    Button::new("sd-deploy-btn", "Deploy Sync SQL")
                        .tonal()
                        .small()
                        .loading(st.deploying)
                        .disabled(stmts.is_empty() || st.deploying || st.running)
                        .on_click({
                            let stmts = stmts.clone();
                            move |_, window, cx| on_deploy(stmts.clone(), window, cx)
                        }),
                ),
        );

    let body: AnyElement = match &st.diff_view_state {
        Some(_) if diff_count == 0 && stmts.is_empty() => div()
            .flex_1()
            .child(
                EmptyState::new(IconName::Check, "No Differences")
                    .message("Tables, indexes, foreign keys, triggers and views are the same."),
            )
            .into_any_element(),
        Some(ds) => div().flex_1().min_h_0().p(px(space.sm)).child(DiffView::new(ds)).into_any_element(),
        None => div()
            .flex_1()
            .child(
                EmptyState::new(IconName::GitCompare, "Schema Compare")
                    .message("Choose source and target connections, then click Compare to inspect DDL differences."),
            )
            .into_any_element(),
    };

    div()
        .id("schema-diff-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(toolbar)
        .when_some(st.error.clone(), |d, err| d.child(div().p(px(space.xs)).child(Banner::new(Status::Danger, err))))
        .child(body)
        .into_any_element()
}
