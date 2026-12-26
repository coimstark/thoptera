//! The visual query builder: tables on a canvas, their joins, the criteria and the statement.

use std::collections::{BTreeMap, HashMap, HashSet};

use dbx_core::db::{ColumnInfo, ForeignKeyInfo};
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    PathBuilder, Render, ScrollEvent, StatefulInteractiveElement as _, Styled as _, Subscription, Window, canvas, div,
    point, prelude::FluentBuilder as _, px, uniform_list,
};
use prism_ui::prelude::*;

use super::QueryTabState;
use super::builder::{AGGREGATES, BuilderTable, BuiltQuery, ColumnRef, Field, JoinKind, QueryModel, needs_value};
use crate::app::BuilderCatalog;
use crate::components::{NavIcon, NavIconKind};
use crate::features::UiFn;
use crate::features::data_grid::FILTER_OPERATORS;
use crate::features::explorer::{DraggedTables, drag_label};
use crate::features::schema::unread_parts;
use crate::theme::NavicatPalette;

const CARD_W: f32 = 210.0;
const HEADER_H: f32 = 26.0;
const ROW_H: f32 = 22.0;

struct FieldInputs {
    alias: Entity<InputState>,
    value: Entity<InputState>,
    _subs: [Subscription; 2],
}

/// What the mouse button holds on the canvas.
enum Drag {
    /// A table, and where in its header it was taken.
    Table(u32, f32, f32),
    Canvas(f32, f32),
}

pub struct QueryBuilderState {
    pub model: BuiltQuery,
    schemas: Vec<String>,
    catalog: BTreeMap<String, Vec<ColumnInfo>>,
    keys: HashMap<String, Vec<ForeignKeyInfo>>,
    loading: bool,
    error: Option<String>,
    load_seq: u64,
    pan: (f32, f32),
    drag: Option<Drag>,
    /// Where on the canvas the tables under the pointer would be put.
    drop_at: Option<(f32, f32)>,
    filter: Entity<InputState>,
    inputs: HashMap<u32, FieldInputs>,
    _filter_sub: Subscription,
}

impl QueryBuilderState {
    pub fn new(db_type: DatabaseType, schema: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let _filter_sub = cx.subscribe(&filter, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            model: BuiltQuery::new(db_type, schema),
            schemas: Vec::new(),
            catalog: BTreeMap::new(),
            keys: HashMap::new(),
            loading: false,
            error: None,
            load_seq: 0,
            pan: (0.0, 0.0),
            drag: None,
            drop_at: None,
            filter,
            inputs: HashMap::new(),
            _filter_sub,
        }
    }

    /// The number of this load, and the schema to read.
    pub fn begin_loading(&mut self, cx: &mut Context<Self>) -> (u64, String) {
        self.load_seq += 1;
        self.loading = true;
        self.error = None;
        cx.notify();
        (self.load_seq, self.model.schema.clone())
    }

    /// Takes over what was read, unless a later load has begun.
    pub fn loaded(&mut self, seq: u64, catalog: Result<BuilderCatalog, String>, cx: &mut Context<Self>) {
        if seq != self.load_seq {
            return;
        }
        self.loading = false;
        match catalog {
            Ok(catalog) => {
                self.model.schema = catalog.schema;
                self.schemas = catalog.schemas;
                self.catalog = catalog.columns.into_iter().collect();
                self.keys = catalog.keys;
                self.error = unread_parts(&catalog.problems);
            }
            Err(error) => {
                // What was read before may belong to another schema.
                self.catalog.clear();
                self.keys.clear();
                self.error = Some(error);
            }
        }
        cx.notify();
    }

    pub fn add_table(&mut self, name: &str, cx: &mut Context<Self>) {
        self.add_table_at(name, None, cx);
    }

    /// Adds a table with its corner at `place` on the canvas, or in the next free place.
    fn add_table_at(&mut self, name: &str, place: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let Some(columns) = self.catalog.get(name) else { return };
        let id = self.model.add_table(name, columns.clone(), &self.keys);
        if let Some(place) = place
            && let Some(table) = self.model.tables.iter_mut().find(|table| table.id == id)
        {
            (table.x, table.y) = place;
        }
        cx.notify();
    }

    fn add_subquery(&mut self, id: u32, cx: &mut Context<Self>) {
        self.model.add_subquery_table(id);
        cx.notify();
    }

    /// Every line of the criteria has its two text fields, however it was added.
    fn change(&mut self, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&mut BuiltQuery)) {
        change(&mut self.model);
        self.model.refresh_subqueries();
        let model = &self.model;
        let known = |id: u32| model.parts().iter().any(|part| part.model.fields.iter().any(|field| field.id == id));
        self.inputs.retain(|id, _| known(*id));
        for Field { id, .. } in &model.fields {
            let id = *id;
            self.inputs.entry(id).or_insert_with(|| {
                let alias = cx.new(|cx| InputState::new(window, cx).placeholder("Alias"));
                let value = cx.new(|cx| InputState::new(window, cx).placeholder("Value"));
                let follow = |input: &Entity<InputState>, cx: &mut Context<Self>, set: fn(&mut Field, String)| {
                    cx.subscribe(input, move |this, input, event, cx| {
                        if matches!(event, InputEvent::Change)
                            && let Some(field) = this.model.fields.iter_mut().find(|field| field.id == id)
                        {
                            set(field, input.read(cx).value().to_string());
                            this.model.refresh_subqueries();
                            cx.notify();
                        }
                    })
                };
                let _subs = [
                    follow(&alias, cx, |field, text| field.alias = text),
                    follow(&value, cx, |field, text| field.value = text),
                ];
                FieldInputs { alias, value, _subs }
            });
        }
        cx.notify();
    }

    pub fn set_shown(&mut self, column: ColumnRef, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.change(window, cx, |model| model.set_shown(column, shown));
    }

    fn change_field(&mut self, id: u32, cx: &mut Context<Self>, change: impl FnOnce(&mut Field)) {
        if let Some(field) = self.model.fields.iter_mut().find(|field| field.id == id) {
            change(field);
            self.model.refresh_subqueries();
            cx.notify();
        }
    }
}

/// The column under the pointer while a join is drawn.
#[derive(Clone)]
struct DraggedColumn {
    column: ColumnRef,
    label: SharedString,
}

impl Render for DraggedColumn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        drag_label(self.label.clone(), cx)
    }
}

pub fn render_query_builder(
    query: &Entity<QueryTabState>,
    builder: &Entity<QueryBuilderState>,
    on_load: UiFn,
    cx: &mut App,
) -> AnyElement {
    let error = builder.read(cx).error.clone();
    let is_view = |(name, kind): &(String, String)| kind.to_uppercase().contains("VIEW").then(|| name.clone());
    let known = query.read(cx).completion_catalog.read();
    let views = known.map(|known| known.tables.iter().filter_map(is_view).collect()).unwrap_or_default();
    let tables = render_table_list(builder, views, on_load, cx);
    let (from, schema) = (query.clone(), builder.clone());
    let (over, add_to) = (builder.clone(), builder.clone());
    let canvas = div()
        .id("qb-drop")
        .debug_selector(|| "qb-drop".into())
        .size_full()
        .can_drop(move |dragged, _, cx| {
            dragged.downcast_ref::<DraggedTables>().is_some_and(|dragged| {
                let schema = &schema.read(cx).model.schema;
                // Where databases have no schemas, the builder names the database.
                let same = *schema == dragged.schema || (dragged.schema.is_empty() && *schema == dragged.database);
                same && from.read(cx).is_place_of(dragged)
            })
        })
        .on_drag_move::<DraggedTables>(move |event, _, cx| {
            let at = event.event.position - event.bounds.origin;
            over.update(cx, |st, _| {
                st.drop_at = Some((at.x.as_f32() - st.pan.0, at.y.as_f32() - st.pan.1));
            });
        })
        .on_drop::<DraggedTables>(move |dragged, _, cx| {
            add_to.update(cx, |st, cx| {
                let place = st.drop_at.take();
                for (ix, table) in dragged.tables.iter().enumerate() {
                    st.add_table_at(table, place.map(|(x, y)| (x + ix as f32 * (CARD_W + 30.0), y)), cx);
                }
            });
        })
        .child(render_canvas(builder, cx));
    let selects = render_selects(builder, cx);
    let criteria = render_criteria(builder, cx);
    let statement = render_statement(query, builder, cx);
    div()
        .id("query-builder")
        .size_full()
        .flex()
        .flex_col()
        .when_some(error, |d, error| d.child(div().p(px(4.0)).child(Banner::new(Status::Danger, error))))
        .child(selects)
        .child(
            div().flex_1().min_h_0().child(
                v_resizable("qb-rows")
                    .child(
                        resizable_panel().child(
                            h_resizable("qb-top")
                                .child(resizable_panel().size(px(200.0)).child(tables))
                                .child(resizable_panel().child(canvas)),
                        ),
                    )
                    .child(
                        resizable_panel().size(px(240.0)).child(
                            h_resizable("qb-bottom")
                                .child(resizable_panel().child(criteria))
                                .child(resizable_panel().size(px(280.0)).child(statement)),
                        ),
                    ),
            ),
        )
        .into_any_element()
}

/// The queries that make up the statement, and the SELECTs that a union puts together. One is on the canvas.
fn render_selects(builder: &Entity<QueryBuilderState>, cx: &mut App) -> AnyElement {
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), cx.prism().colors());
    let model = &builder.read(cx).model;
    let (active, query) = (model.active().id, model.active_query());
    let choice = |label: String, id: u32, chosen: bool| {
        let builder = builder.clone();
        Button::new(("qb-select", id as usize), label).small().when_else(chosen, |b| b.tonal(), |b| b.ghost()).on_click(
            move |_, window, cx| {
                builder.update(cx, |st, cx| {
                    st.pan = (0.0, 0.0);
                    st.change(window, cx, |model| model.select(id));
                });
            },
        )
    };
    let add = |id: &'static str, label: &'static str, add: fn(&mut BuiltQuery) -> u32| {
        let builder = builder.clone();
        Button::new(id, label).ghost().small().icon(IconName::Plus).on_click(move |_, window, cx| {
            builder.update(cx, |st, cx| {
                st.pan = (0.0, 0.0);
                st.change(window, cx, |model| _ = add(model));
            });
        })
    };
    let mut row = div()
        .debug_selector(|| "qb-selects".into())
        .flex()
        .flex_wrap()
        .flex_shrink_0()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(3.0))
        .bg(pal.toolbar_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla());
    for part in model.queries() {
        row = row.child(choice(BuiltQuery::query_name(part.id), part.id, part.id == active));
        if part.id != query {
            continue;
        }
        for (ix, other) in model.selects(part.id).into_iter().skip(1).enumerate() {
            let (id, all, builder) = (other.id, other.all, builder.clone());
            row = row
                .child(
                    Button::new(("qb-union-all", id as usize), if all { "UNION ALL" } else { "UNION" })
                        .outline()
                        .small()
                        .tooltip("UNION leaves out rows that are there already. UNION ALL keeps every row.")
                        .on_click(move |_, window, cx| {
                            builder.update(cx, |st, cx| st.change(window, cx, |model| model.set_all(id, !all)));
                        }),
                )
                .child(choice(format!("SELECT {}", ix + 2), id, id == active));
        }
    }
    row = row.child(add("qb-add-union", "Union", BuiltQuery::add_union)).child(add(
        "qb-add-subquery",
        "Subquery",
        BuiltQuery::add_subquery,
    ));
    if active != 0 {
        let remove = builder.clone();
        let usable = model.can_remove(active);
        row = row.child(
            Button::new("qb-remove-select", "Remove")
                .ghost()
                .small()
                .disabled(!usable)
                .when(!usable, |b| b.tooltip("Another query uses this one."))
                .on_click(move |_, window, cx| {
                    remove.update(cx, |st, cx| st.change(window, cx, |model| model.remove(active)));
                }),
        );
    }
    row.into_any_element()
}

/// A line in the list of what can be added.
#[derive(Clone)]
enum Source {
    Table(String),
    Subquery(u32),
}

fn render_table_list(
    builder: &Entity<QueryBuilderState>,
    views: HashSet<String>,
    on_load: UiFn,
    cx: &mut App,
) -> AnyElement {
    let c = *cx.prism().colors();
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let st = builder.read(cx);
    let filter = st.filter.read(cx).value().trim().to_lowercase();
    let matches = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
    let subqueries = st.model.usable().into_iter().filter(|id| matches(&BuiltQuery::query_name(*id)));
    let tables = st.catalog.keys().filter(|name| matches(name)).cloned().map(Source::Table);
    let names: Vec<Source> = subqueries.map(Source::Subquery).chain(tables).collect();
    let empty = if st.loading {
        Some("Loading…")
    } else if names.is_empty() {
        Some("No tables")
    } else {
        None
    };
    let schema_menu = (st.schemas.len() > 1).then(|| {
        let schemas = st.schemas.clone();
        let builder = builder.clone();
        let on_load = on_load.clone();
        MenuButton::new(
            "qb-schema-menu",
            Button::new("qb-schema", st.model.schema.clone()).tonal().small(),
            move |mut menu, _, _| {
                for schema in &schemas {
                    let (builder, on_load, schema) = (builder.clone(), on_load.clone(), schema.clone());
                    menu = menu.item(PopupMenuItem::new(schema.clone()).on_click(move |_, window, cx| {
                        builder.update(cx, |st, _| st.model.schema = schema.clone());
                        on_load(window, cx);
                    }));
                }
                menu
            },
        )
    });
    let filter_input = control_sized(Input::new(&st.filter).cleanable(true), ControlSize::Small, cx);
    let count = names.len();
    let add_to = builder.clone();
    let list = uniform_list("qb-tables", count, move |range, _, _| {
        range
            .map(|ix| {
                let source = names[ix].clone();
                let builder = add_to.clone();
                let (name, kind) = match &source {
                    Source::Subquery(id) => (BuiltQuery::query_name(*id), NavIconKind::ObjQuery),
                    Source::Table(name) if views.contains(name) => (name.clone(), NavIconKind::ObjView),
                    Source::Table(name) => (name.clone(), NavIconKind::ObjTable),
                };
                div()
                    .id(("qb-table", ix))
                    .h(px(ROW_H))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .hover(|s| s.bg(pal.hover_bg.hsla()))
                    .child(NavIcon::new(kind).size(13.0))
                    .child(Text::caption(name).truncate())
                    .on_click(move |event, _, cx| {
                        if event.click_count() == 2 {
                            builder.update(cx, |st, cx| match &source {
                                Source::Table(name) => st.add_table(name, cx),
                                Source::Subquery(id) => st.add_subquery(*id, cx),
                            });
                        }
                    })
            })
            .collect::<Vec<_>>()
    })
    .size_full();
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.info_pane_bg.hsla())
        .child(
            div()
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div().flex().items_center().gap(px(4.0)).child(div().flex_1().min_w_0().child(filter_input)).child(
                        IconButton::new("qb-reload", IconName::RefreshCw, "Read the tables again")
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .on_click(move |_, window, cx| on_load(window, cx)),
                    ),
                )
                .children(schema_menu),
        )
        .child(match empty {
            Some(text) => div().p(px(8.0)).child(Text::caption(text).tone(Tone::Secondary)).into_any_element(),
            None => div().flex_1().min_h_0().child(list).into_any_element(),
        })
        .into_any_element()
}

/// The side of each table a join leaves on, 0 for left: the one that faces the other table.
/// Tables above each other have none, and the line passes both on the right.
fn join_sides(from: f32, to: f32) -> (f32, f32) {
    if (from - to).abs() < CARD_W {
        (1.0, 1.0)
    } else if from > to {
        (0.0, 1.0)
    } else {
        (1.0, 0.0)
    }
}

/// Where a join meets the card, from the card's top.
fn column_y(table: &BuilderTable, column: &str) -> f32 {
    match table.columns.iter().position(|known| known.name == column) {
        Some(ix) => HEADER_H + (ix as f32 + 0.5) * ROW_H,
        None => HEADER_H * 0.5,
    }
}

fn render_canvas(builder: &Entity<QueryBuilderState>, cx: &mut App) -> AnyElement {
    let c = *cx.prism().colors();
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let st = builder.read(cx);
    let (pan_x, pan_y) = st.pan;
    if st.model.tables.is_empty() {
        return div()
            .size_full()
            .bg(pal.content_bg.hsla())
            .child(
                EmptyState::new(IconName::Table, "No tables in the query")
                    .message("Double-click a table to add it. Drag a column onto another to join them."),
            )
            .into_any_element();
    }

    let model = st.model.clone();
    let line = c.text_secondary;
    let joins = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for join in &model.joins {
                let (Some(from), Some(to)) = (model.table(join.from.table), model.table(join.to.table)) else {
                    continue;
                };
                let (from_side, to_side) = join_sides(from.x, to.x);
                let at = |table: &BuilderTable, side: f32, column: &str| {
                    point(
                        bounds.origin.x + px(pan_x + table.x + side * CARD_W),
                        bounds.origin.y + px(pan_y + table.y + column_y(table, column)),
                    )
                };
                let (start, end) = (at(from, from_side, &join.from.column), at(to, to_side, &join.to.column));
                let bend = |side: f32| px(if side > 0.5 { 48.0 } else { -48.0 });
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(start);
                path.cubic_bezier_to(
                    end,
                    point(start.x + bend(from_side), start.y),
                    point(end.x + bend(to_side), end.y),
                );
                if let Ok(path) = path.build() {
                    window.paint_path(path, line.hsla());
                }
            }
        },
    )
    .size_full();

    let mut cards = div().absolute().inset_0();
    for table in &st.model.tables {
        cards = cards.child(render_card(builder, table, &st.model, (pan_x, pan_y), &pal));
    }

    let (down, moved, up, wheel) = (builder.clone(), builder.clone(), builder.clone(), builder.clone());
    div()
        .id("qb-canvas")
        .debug_selector(|| "qb-canvas".into())
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(pal.content_bg.hsla())
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            let at = event.position;
            down.update(cx, |st, _| st.drag = Some(Drag::Canvas(at.x.as_f32(), at.y.as_f32())));
        })
        .on_mouse_move(move |event, _, cx| {
            let (x, y) = (event.position.x.as_f32(), event.position.y.as_f32());
            // Released outside the canvas.
            let held = event.pressed_button == Some(MouseButton::Left);
            moved.update(cx, |st, cx| match st.drag {
                None => {}
                Some(_) if !held => st.drag = None,
                Some(Drag::Table(id, dx, dy)) => {
                    if let Some(table) = st.model.tables.iter_mut().find(|table| table.id == id) {
                        (table.x, table.y) = (x - dx, y - dy);
                        cx.notify();
                    }
                }
                Some(Drag::Canvas(from_x, from_y)) => {
                    st.pan.0 += x - from_x;
                    st.pan.1 += y - from_y;
                    st.drag = Some(Drag::Canvas(x, y));
                    cx.notify();
                }
            });
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| up.update(cx, |st, _| st.drag = None))
        .on_scroll(move |event: &ScrollEvent, _, cx| {
            let delta = event.delta.pixel_delta(px(20.0));
            wheel.update(cx, |st, cx| {
                st.pan.0 += delta.x.as_f32();
                st.pan.1 += delta.y.as_f32();
                cx.notify();
            });
        })
        .child(joins)
        .child(cards)
        .into_any_element()
}

fn render_card(
    builder: &Entity<QueryBuilderState>,
    table: &BuilderTable,
    model: &QueryModel,
    pan: (f32, f32),
    pal: &NavicatPalette,
) -> AnyElement {
    let id = table.id;
    let hover = pal.hover_bg;
    let target = pal.object_row_selected;
    let rows = table.columns.iter().enumerate().map(|(ix, column)| {
        let at = ColumnRef { table: id, column: column.name.clone() };
        let row = u64::from(id) << 32 | ix as u64;
        let label = SharedString::from(format!("{}.{}", table.label(), column.name));
        let (shown, dropped) = (at.clone(), at.clone());
        let (show, join) = (builder.clone(), builder.clone());
        div()
            .id(("qb-column", row))
            .h(px(ROW_H))
            .px(px(6.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .hover(move |s| s.bg(hover.hsla()))
            .drag_over::<DraggedColumn>(move |s, _, _, _| s.bg(target.with_alpha(0.35).hsla()))
            .on_drag(DraggedColumn { column: at.clone(), label: label.clone() }, |drag, _, _, cx| {
                cx.new(|_| drag.clone())
            })
            .on_drop::<DraggedColumn>(move |drag, _, cx| {
                join.update(cx, |st, cx| {
                    st.model.add_join(drag.column.clone(), dropped.clone());
                    cx.notify();
                });
            })
            .child(
                Checkbox::new(("qb-show", row))
                    .checked(model.shows(&at))
                    .accessibility_label(format!("Show {label}"))
                    .on_change(move |on, window, cx| {
                        show.update(cx, |st, cx| st.set_shown(shown.clone(), on, window, cx));
                    }),
            )
            .when(column.is_primary_key, |d| d.child(NavIcon::new(NavIconKind::PrimaryKey).size(12.0)))
            .child(div().flex_1().min_w_0().child(Text::caption(column.name.clone()).truncate()))
            .child(
                div()
                    .max_w(px(80.0))
                    .child(Text::caption(column.data_type.to_lowercase()).tone(Tone::Tertiary).truncate()),
            )
    });
    let (grab, remove) = (builder.clone(), builder.clone());
    // The schema matters only where there is more than one.
    let foreign = model.tables.iter().any(|other| other.subquery.is_none() && other.schema != table.schema);
    let name = match table.subquery {
        Some(id) => BuiltQuery::query_name(id),
        None if foreign => format!("{}.{}", table.schema, table.name),
        None => table.name.clone(),
    };
    let title = match &table.alias {
        Some(alias) => format!("{alias} ({name})"),
        None => name,
    };
    div()
        .id(("qb-card", id as usize))
        .absolute()
        .left(px(pan.0 + table.x))
        .top(px(pan.1 + table.y))
        .w(px(CARD_W))
        .rounded(px(4.0))
        .overflow_hidden()
        .bg(pal.content_bg.hsla())
        .border_1()
        .border_color(pal.separator.hsla())
        // Keeps a press from the canvas and from a card below. The canvas still needs the moves and the
        // release over a card.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id(("qb-card-header", id as usize))
                .h(px(HEADER_H))
                .pl(px(8.0))
                .pr(px(2.0))
                .flex()
                .items_center()
                .cursor_grab()
                .bg(pal.toolbar_bg.hsla())
                .border_b_1()
                .border_color(pal.separator.hsla())
                .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                    let at = event.position;
                    grab.update(cx, |st, _| {
                        if let Some(table) = st.model.table(id) {
                            st.drag = Some(Drag::Table(id, at.x.as_f32() - table.x, at.y.as_f32() - table.y));
                        }
                    });
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Text::caption(title.clone()).weight(prism_ui::tokens::Weight::SEMIBOLD).truncate()),
                )
                .child(
                    IconButton::new(("qb-remove", id as usize), IconName::X, format!("Remove {title}"))
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, window, cx| {
                            remove.update(cx, |st, cx| st.change(window, cx, |model| model.remove_table(id)));
                        }),
                ),
        )
        .children(rows)
        .into_any_element()
}

/// A menu that sets something of one line of the criteria.
fn field_menu<L: Clone + Into<SharedString> + 'static, T: Clone + 'static>(
    name: &'static str,
    id: u32,
    label: String,
    choices: Vec<(L, T)>,
    builder: &Entity<QueryBuilderState>,
    set: fn(&mut Field, T),
) -> MenuButton {
    let builder = builder.clone();
    let button = SharedString::from(format!("{name}-{id}"));
    MenuButton::new((name, id as usize), Button::new(button, label).ghost().small(), move |mut menu, _, _| {
        for (label, choice) in choices.clone() {
            let builder = builder.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                builder.update(cx, |st, cx| st.change_field(id, cx, |field| set(field, choice.clone())));
            }));
        }
        menu
    })
}

fn render_criteria(builder: &Entity<QueryBuilderState>, cx: &mut App) -> AnyElement {
    let c = *cx.prism().colors();
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let st = builder.read(cx);
    let name = |column: &ColumnRef| {
        let table = st.model.table(column.table).map(BuilderTable::label).unwrap_or_default();
        format!("{table}.{}", column.column)
    };
    let cell = |width: f32| div().w(px(width)).flex_shrink_0();
    let line = || div().flex().flex_wrap().items_center().gap(px(4.0)).px(px(8.0)).py(px(4.0)).min_h(px(28.0));

    let joins = st.model.joins.iter().enumerate().map(|(ix, join)| {
        let (kinds, remove) = (builder.clone(), builder.clone());
        line()
            .child(Text::caption(name(&join.from)))
            .child(MenuButton::new(
                ("qb-join-kind", ix),
                Button::new(("qb-join-kind-btn", ix), join.kind.sql()).ghost().small(),
                move |mut menu, _, _| {
                    for kind in JoinKind::ALL {
                        let builder = kinds.clone();
                        menu = menu.item(PopupMenuItem::new(kind.sql()).on_click(move |_, _, cx| {
                            builder.update(cx, |st, cx| {
                                st.model.set_join_kind(ix, kind);
                                cx.notify();
                            });
                        }));
                    }
                    menu
                },
            ))
            .child(Text::caption(name(&join.to)))
            .child(
                IconButton::new(("qb-join-remove", ix), IconName::X, "Remove join")
                    .small()
                    .variant(ButtonVariant::Ghost)
                    .on_click(move |_, _, cx| {
                        remove.update(cx, |st, cx| {
                            st.model.joins.remove(ix);
                            cx.notify();
                        });
                    }),
            )
    });

    let usable = st.model.usable();
    let fields = st.model.fields.iter().filter_map(|field| {
        let id = field.id;
        let inputs = st.inputs.get(&id)?;
        let (show, up, copy, remove) = (builder.clone(), builder.clone(), builder.clone(), builder.clone());
        let functions = std::iter::once(("No function", None)).chain(AGGREGATES.map(|name| (name, Some(name))));
        let operators = FILTER_OPERATORS.iter().filter(|name| **name != "RAW SQL").map(|name| (*name, Some(*name)));
        let operators = std::iter::once(("No condition", None)).chain(operators).chain([("NOT IN", Some("NOT IN"))]);
        let sorts = vec![("Not sorted", None), ("Ascending", Some(false)), ("Descending", Some(true))];
        let sort = sorts.iter().find(|(_, way)| *way == field.descending).map_or("", |(label, _)| *label);
        let column = field.column.clone();
        Some(
            line()
                .child(
                    cell(22.0).child(
                        Checkbox::new(("qb-output", id as usize))
                            .checked(field.output)
                            .accessibility_label(format!("Show {}", name(&field.column)))
                            .on_change(move |on, _, cx| {
                                show.update(cx, |st, cx| st.change_field(id, cx, |field| field.output = on));
                            }),
                    ),
                )
                .child(cell(140.0).child(Text::caption(name(&field.column)).truncate()))
                .child(cell(90.0).child(control_sized(
                    Input::new(&inputs.alias).disabled(!field.output),
                    ControlSize::Small,
                    cx,
                )))
                .child(cell(104.0).child(field_menu(
                    "qb-function",
                    id,
                    field.aggregate.unwrap_or("No function").into(),
                    functions.collect(),
                    builder,
                    |field, function| field.aggregate = function,
                )))
                .child(cell(82.0).child(field_menu("qb-sort", id, sort.into(), sorts, builder, |field, way| {
                    field.descending = way;
                })))
                .child(cell(100.0).child(field_menu(
                    "qb-operator",
                    id,
                    field.operator.unwrap_or("No condition").into(),
                    operators.collect(),
                    builder,
                    |field, operator| field.operator = operator,
                )))
                .when(!usable.is_empty() || field.subquery.is_some(), |row| {
                    let subqueries = usable.iter().map(|id| (BuiltQuery::query_name(*id), Some(*id)));
                    let choices = std::iter::once(("Value".to_string(), None)).chain(subqueries).collect();
                    let label = field.subquery.map_or("Value".into(), BuiltQuery::query_name);
                    row.child(cell(92.0).child(field_menu(
                        "qb-compare-with",
                        id,
                        label,
                        choices,
                        builder,
                        |field, subquery| field.subquery = subquery,
                    )))
                })
                .child(
                    div().flex_1().min_w(px(90.0)).child(control_sized(
                        Input::new(&inputs.value)
                            .disabled(field.subquery.is_some() || !field.operator.is_some_and(needs_value)),
                        ControlSize::Small,
                        cx,
                    )),
                )
                .child(
                    IconButton::new(("qb-up", id as usize), IconName::ArrowUp, "Move up")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, _, cx| {
                            up.update(cx, |st, cx| {
                                st.model.move_up(id);
                                cx.notify();
                            });
                        }),
                )
                .child(
                    IconButton::new(("qb-again", id as usize), IconName::Plus, "Add a line for the same column")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, window, cx| {
                            copy.update(cx, |st, cx| {
                                st.change(window, cx, |model| _ = model.add_field(column.clone(), false));
                            });
                        }),
                )
                .child(
                    IconButton::new(("qb-drop", id as usize), IconName::Minus, "Remove line")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, window, cx| {
                            remove.update(cx, |st, cx| {
                                st.change(window, cx, |model| model.fields.retain(|field| field.id != id));
                            });
                        }),
                ),
        )
    });
    let fields: Vec<_> = fields.collect();
    let hint = fields.is_empty().then(|| {
        line().child(
            Text::caption("Tick columns to show, sort or compare them. Without any, all are shown.")
                .tone(Tone::Secondary),
        )
    });

    let (distinct, any) = (builder.clone(), builder.clone());
    div()
        .id("qb-criteria")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(
            line()
                .flex_shrink_0()
                .gap(px(12.0))
                .bg(pal.toolbar_bg.hsla())
                .border_b_1()
                .border_color(pal.separator.hsla())
                .child(Checkbox::new("qb-distinct").label("Different rows only").checked(st.model.distinct).on_change(
                    move |on, _, cx| {
                        distinct.update(cx, |st, cx| {
                            st.model.distinct = on;
                            cx.notify();
                        });
                    },
                ))
                .child(
                    SegmentedControl::new("qb-match")
                        .size(ControlSize::Small)
                        .options(["Match all conditions", "Match any"])
                        .selected(usize::from(st.model.match_any))
                        .on_select(move |ix, _, cx| {
                            any.update(cx, |st, cx| {
                                st.model.match_any = ix == 1;
                                cx.notify();
                            });
                        }),
                ),
        )
        .child(
            div()
                .id("qb-lines")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .py(px(4.0))
                .children(joins)
                .children(hint)
                .children(fields),
        )
        .into_any_element()
}

fn render_statement(query: &Entity<QueryTabState>, builder: &Entity<QueryBuilderState>, cx: &mut App) -> AnyElement {
    let c = *cx.prism().colors();
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let mono = cx.prism().mono_font();
    let size = cx.prism().tokens().typography.mono.size;
    let (sql, complete) = match builder.read(cx).model.sql() {
        Ok(sql) => (sql, true),
        Err(missing) => (missing, false),
    };
    let query = query.clone();
    let text = sql.clone();
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(
            div()
                .debug_selector(|| "qb-statement-bar".into())
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .px(px(8.0))
                .min_h(px(28.0))
                .bg(pal.toolbar_bg.hsla())
                .border_b_1()
                .border_color(pal.separator.hsla())
                .child(Text::caption("Statement").tone(Tone::Secondary))
                .child(Button::new("qb-insert", "Insert into Editor").primary().small().disabled(!complete).on_click(
                    move |_, window, cx| {
                        query.update(cx, |st, cx| {
                            st.editor.update(cx, |editor, cx| {
                                // A statement of its own, after what is there.
                                let written = editor.value();
                                let gap = match written.trim_end() {
                                    "" => "",
                                    before if before.ends_with(';') => "\n\n",
                                    _ => "\n;\n\n",
                                };
                                let end = written.len();
                                editor.set_selected_range(end..end, cx);
                                editor.insert(format!("{gap}{text}"), window, cx);
                            });
                            st.dirty = true;
                            st.builder_open = false;
                            cx.notify();
                        });
                    },
                )),
        )
        .child(div().id("qb-statement").flex_1().min_h_0().overflow_scroll().p(px(8.0)).child(if complete {
            audited_text(div().font_family(mono).text_size(px(size)).text_color(c.text.hsla()), sql).into_any_element()
        } else {
            Text::caption(sql).tone(Tone::Secondary).into_any_element()
        }))
        .into_any_element()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gpui_kit::{Modifiers, Pixels, Point, TestAppContext, VisualTestContext};
    use std::{cell::RefCell, rc::Rc};

    struct Screen(Entity<QueryTabState>);

    impl Render for Screen {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let builder = self.0.read(cx).builder.clone().expect("a builder");
            render_query_builder(&self.0, &builder, Rc::new(|_, _| ()), cx)
        }
    }

    pub(crate) fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
        let none = Modifiers::default();
        cx.simulate_mouse_move(from, None, none);
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        let middle = point((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        for at in [middle, to, to] {
            cx.simulate_mouse_move(at, MouseButton::Left, none);
            cx.run_until_parked();
        }
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        cx.run_until_parked();
    }

    /// Real mouse and key events in a rendered window.
    #[gpui_kit::test]
    fn a_query_is_built_with_the_mouse(cx: &mut TestAppContext) {
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let slot = Rc::new(RefCell::new(None));
        let made = slot.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let query = cx.new(|cx| {
                let mut tab =
                    QueryTabState::new("q", None, DatabaseType::Postgres, "shop", "public", "SELECT 1", window, cx);
                tab.builder =
                    Some(cx.new(|cx| QueryBuilderState::new(DatabaseType::Postgres, "public".into(), window, cx)));
                tab
            });
            *made.borrow_mut() = Some(query.clone());
            let screen = cx.new(|_| Screen(query));
            gpui_kit::component::Root::new(screen, window, cx)
        });
        cx.simulate_resize(gpui_kit::size(px(1200.0), px(800.0)));
        let query = slot.borrow().clone().expect("a query");
        let builder = cx.update(|_, cx| query.read(cx).builder.clone().expect("a builder"));
        let column = |name: &str| ColumnInfo { name: name.into(), data_type: "integer".into(), ..Default::default() };
        let catalog = |names: &[&str]| BuilderCatalog {
            schemas: vec!["public".into()],
            schema: "public".into(),
            columns: names.iter().map(|name| (name.to_string(), vec![column("id"), column("owner")])).collect(),
            keys: HashMap::new(),
            problems: Vec::new(),
        };
        cx.update(|_, cx| {
            builder.update(cx, |st, cx| {
                let (seq, _) = st.begin_loading(cx);
                st.loaded(seq, Ok(catalog(&["pets", "people"])), cx);
                st.add_table("pets", cx);
                st.add_table("people", cx);
            });
        });
        cx.run_until_parked();

        let origin = cx.debug_bounds("qb-canvas").expect("a canvas").origin;
        let at = |cx: &mut VisualTestContext, table: usize, x: f32, y: f32| {
            cx.update(|_, cx| {
                let st = builder.read(cx);
                let table = &st.model.tables[table];
                point(origin.x + px(st.pan.0 + table.x + x), origin.y + px(st.pan.1 + table.y + y))
            })
        };
        let row = |ix: f32| HEADER_H + (ix + 0.5) * ROW_H;

        // The second column of the first table onto the first column of the second.
        let (from, to) = (at(cx, 0, 60.0, row(1.0)), at(cx, 1, 60.0, row(0.0)));
        drag(cx, from, to);
        cx.update(|_, cx| {
            let st = builder.read(cx);
            assert_eq!(st.pan, (0.0, 0.0), "dragging a column leaves the canvas in place");
            assert_eq!(st.model.joins.len(), 1);
            assert_eq!((st.model.joins[0].from.column.as_str(), st.model.joins[0].to.column.as_str()), ("owner", "id"));
        });

        assert_eq!(join_sides(0.0, 300.0), (1.0, 0.0));
        assert_eq!(join_sides(300.0, 0.0), (0.0, 1.0));
        assert_eq!(join_sides(20.0, 30.0), (1.0, 1.0), "tables above each other");

        // The header moves its table, and the move ends with the button.
        let before = cx.update(|_, cx| builder.read(cx).model.tables[1].x);
        let from = at(cx, 1, 40.0, HEADER_H * 0.5);
        drag(cx, from, point(from.x + px(50.0), from.y + px(30.0)));
        cx.simulate_mouse_move(from, None, Modifiers::default());
        cx.update(|_, cx| {
            assert_eq!(builder.read(cx).model.tables[1].x, before + 50.0);
            assert_eq!(builder.read(cx).pan, (0.0, 0.0));
        });

        let tick = at(cx, 0, 13.0, row(0.0));
        cx.simulate_click(tick, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let st = builder.read(cx);
            assert_eq!(st.model.fields.len(), 1, "ticking a column shows it");
            let alias = st.inputs[&st.model.fields[0].id].alias.clone();
            alias.update(cx, |alias, cx| alias.focus(window, cx));
        });
        cx.simulate_input("pet");
        cx.run_until_parked();

        let built = cx.update(|_, cx| builder.read(cx).model.sql()).expect("a statement");
        assert!(built.contains("AS \"pet\""), "{built}");
        let bar = cx.debug_bounds("qb-statement-bar").expect("the bar");
        cx.simulate_click(point(bar.right() - px(40.0), bar.center().y), Modifiers::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = query.read(cx);
            let (text, cursor) = (tab.editor.read(cx).value(), tab.editor.read(cx).cursor());
            assert_eq!(text.as_ref(), format!("SELECT 1\n;\n\n{built}"));
            let run = crate::features::query::extract_statement_at_cursor(&text, cursor, DatabaseType::Postgres);
            assert_eq!(run.trim_end_matches(';').trim(), built.trim_end_matches(';'), "Run takes the new statement");
        });

        // Tables of a schema that was left must not be offered under the name of another.
        cx.update(|_, cx| {
            builder.update(cx, |st, cx| {
                let (seq, _) = st.begin_loading(cx);
                st.loaded(seq, Err("no permission".into()), cx);
                assert!(st.catalog.is_empty());
            });
        });
    }
}
