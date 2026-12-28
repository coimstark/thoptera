use std::collections::{HashMap, HashSet};

use dbx_core::db::{ColumnInfo, ForeignKeyInfo};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Entity, InteractiveElement as _, MouseButton, ParentElement as _, PathBuilder,
    ScrollEvent, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, prelude::FluentBuilder as _,
    px,
};
use prism_ui::prelude::*;

use crate::app::DocsExportFormat;
use crate::components::toast;
use crate::components::{NavIcon, NavIconKind};
use crate::theme::NavicatPalette;

const CARD_BASE_W: f32 = 208.0;
const CARD_HEADER_H: f32 = 30.0;
const COL_ROW_H: f32 = 21.0;
const MAX_VISIBLE_COLS: usize = 10;

#[derive(Clone, Debug)]
pub struct ErEntityNode {
    pub table: String,
    pub columns: Vec<ColumnInfo>,
    pub fk_columns: HashSet<String>,
    pub x: f32,
    pub y: f32,
}

impl ErEntityNode {
    pub fn estimated_height(&self) -> f32 {
        let shown = self.columns.len().clamp(1, MAX_VISIBLE_COLS) as f32;
        let overflow_h = if self.columns.len() > MAX_VISIBLE_COLS { 18.0 } else { 0.0 };
        CARD_HEADER_H + 10.0 + shown * COL_ROW_H + overflow_h
    }

    pub fn column_local_center_y(&self, col_name: &str) -> f32 {
        if let Some(ix) = self.columns.iter().take(MAX_VISIBLE_COLS).position(|c| c.name == col_name) {
            CARD_HEADER_H + 5.0 + (ix as f32 + 0.5) * COL_ROW_H
        } else {
            CARD_HEADER_H * 0.5
        }
    }
}

#[derive(Clone, Debug)]
pub struct ErRelationEdge {
    pub from_table: String,
    pub from_col: String,
    pub to_table: String,
    pub to_col: String,
    pub name: String,
    pub nullable: bool,
}

pub struct ErDiagramState {
    pub connection_id: String,
    pub database: String,
    pub schema: String,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub loading: bool,
    pub nodes: Vec<ErEntityNode>,
    pub edges: Vec<ErRelationEdge>,
    /// The nodes that are views.
    pub views: HashSet<String>,
    pub selected_table: Option<String>,
    pub selected_edge: Option<usize>,
    pub dragging_node: Option<(usize, f32, f32)>,
    pub panning_origin: Option<(f32, f32)>,
    pub error: Option<String>,
}

impl ErDiagramState {
    pub fn new(connection_id: String, database: String, schema: String) -> Self {
        Self {
            connection_id,
            database,
            schema,
            zoom: 1.0,
            pan_x: 32.0,
            pan_y: 28.0,
            loading: true,
            nodes: Vec::new(),
            edges: Vec::new(),
            views: HashSet::new(),
            selected_table: None,
            selected_edge: None,
            dragging_node: None,
            panning_origin: None,
            error: None,
        }
    }

    pub fn summary(&self) -> String {
        let count = |n: usize, noun: &str| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
        let views = self.nodes.iter().filter(|node| self.views.contains(&node.table)).count();
        let mut parts = vec![count(self.nodes.len() - views, "table")];
        if views > 0 {
            parts.push(count(views, "view"));
        }
        parts.push(count(self.edges.len(), "relationship"));
        parts.join(" · ")
    }

    pub fn load_schema_graph(
        &mut self,
        tables_cols: HashMap<String, Vec<ColumnInfo>>,
        fks_by_table: HashMap<String, Vec<ForeignKeyInfo>>,
    ) {
        self.loading = false;
        self.error = None;

        let mut edges = Vec::new();
        let mut fk_cols_by_table: HashMap<String, HashSet<String>> = HashMap::new();
        for (from_table, fks) in &fks_by_table {
            let cols_for_table = tables_cols.get(from_table);
            for fk in fks {
                fk_cols_by_table.entry(from_table.clone()).or_default().insert(fk.column.clone());
                let nullable = cols_for_table
                    .and_then(|cols| cols.iter().find(|c| c.name == fk.column))
                    .is_some_and(|c| c.is_nullable);
                edges.push(ErRelationEdge {
                    from_table: from_table.clone(),
                    from_col: fk.column.clone(),
                    to_table: fk.ref_table.clone(),
                    to_col: fk.ref_column.clone(),
                    name: fk.name.clone(),
                    nullable,
                });
            }
        }
        edges.sort_by(|a, b| a.from_table.cmp(&b.from_table).then(a.from_col.cmp(&b.from_col)));

        let mut names: Vec<String> = tables_cols.keys().cloned().collect();
        names.sort();

        self.nodes = names
            .into_iter()
            .map(|name| ErEntityNode {
                fk_columns: fk_cols_by_table.remove(&name).unwrap_or_default(),
                columns: tables_cols.get(&name).cloned().unwrap_or_default(),
                table: name,
                x: 0.0,
                y: 0.0,
            })
            .collect();
        self.edges = edges;
        self.auto_layout();
        self.fit_to_view(748.0, 520.0);
    }

    /// Arranges parent (referenced) tables on the left and child (referencing) tables
    /// toward the right by foreign-key topological depth without overlap.
    pub fn auto_layout(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        let table_set: HashSet<&str> = self.nodes.iter().map(|n| n.table.as_str()).collect();
        let mut depths: HashMap<String, usize> = self.nodes.iter().map(|n| (n.table.clone(), 0)).collect();
        for _ in 0..self.nodes.len() {
            let mut changed = false;
            for e in &self.edges {
                if e.from_table == e.to_table || !table_set.contains(e.to_table.as_str()) {
                    continue;
                }
                let parent_d = depths.get(&e.to_table).copied().unwrap_or(0);
                let cur_d = depths.get(&e.from_table).copied().unwrap_or(0);
                if cur_d <= parent_d {
                    depths.insert(e.from_table.clone(), (parent_d + 1).min(4));
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let mut layers: HashMap<usize, Vec<usize>> = HashMap::new();
        for (ix, n) in self.nodes.iter().enumerate() {
            let d = depths.get(&n.table).copied().unwrap_or(0);
            layers.entry(d).or_default().push(ix);
        }

        let gap_x = 40.0f32;
        let gap_y = 84.0f32;
        let mut sorted_layers: Vec<usize> = layers.keys().copied().collect();
        sorted_layers.sort();

        for (col_ix, layer_key) in sorted_layers.into_iter().enumerate() {
            let indices = &layers[&layer_key];
            let mut cursor_y = 0.0f32;
            let x = col_ix as f32 * (CARD_BASE_W + gap_x);
            for &node_ix in indices {
                let h = self.nodes[node_ix].estimated_height();
                self.nodes[node_ix].x = x;
                self.nodes[node_ix].y = cursor_y;
                cursor_y += h + gap_y;
            }
        }
    }

    pub fn fit_to_view(&mut self, viewport_w: f32, viewport_h: f32) {
        if self.nodes.is_empty() {
            self.zoom = 1.0;
            self.pan_x = 32.0;
            self.pan_y = 28.0;
            return;
        }
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for n in &self.nodes {
            min_x = min_x.min(n.x);
            min_y = min_y.min(n.y);
            max_x = max_x.max(n.x + CARD_BASE_W);
            max_y = max_y.max(n.y + n.estimated_height());
        }
        let world_w = (max_x - min_x).max(200.0);
        let world_h = (max_y - min_y).max(160.0);
        let pad = 64.0;
        let zx = (viewport_w - pad) / world_w;
        let zy = (viewport_h - pad) / world_h;
        self.zoom = zx.min(zy).clamp(0.65, 1.15);
        self.pan_x = (viewport_w / self.zoom - world_w) * 0.5 - min_x;
        self.pan_y = ((viewport_h / self.zoom - world_h) * 0.5 - min_y).max(20.0 - min_y);
    }

    pub fn to_mermaid(&self) -> String {
        let mut out = String::from("erDiagram\n");
        for node in &self.nodes {
            out.push_str(&format!("  {} {{\n", node.table));
            for col in &node.columns {
                let ty = col.data_type.replace(' ', "_");
                let key = match (col.is_primary_key, node.fk_columns.contains(&col.name)) {
                    (true, true) => " PK,FK",
                    (true, false) => " PK",
                    (false, true) => " FK",
                    (false, false) => "",
                };
                out.push_str(&format!("    {ty} {}{key}\n", col.name));
            }
            out.push_str("  }\n");
        }
        for edge in &self.edges {
            let rel = if edge.nullable { "||--o{" } else { "||--|{" };
            out.push_str(&format!("  {} {rel} {} : \"{}\"\n", edge.to_table, edge.from_table, edge.from_col));
        }
        out
    }
}

pub struct ErDiagramCallbacks {
    pub on_refresh: crate::features::UiFn,
    pub on_open_table: crate::features::UiFn1<String>,
    pub on_export_docs: crate::features::UiFn1<DocsExportFormat>,
}

pub fn render_er_diagram_view(
    er: &Entity<ErDiagramState>,
    callbacks: ErDiagramCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let mono = cx.prism().mono_font();
    let ty_mono = tokens.typography.mono;
    let st = er.read(cx);
    let zoom = st.zoom;
    let pan_x = st.pan_x;
    let pan_y = st.pan_y;
    let selected_table = st.selected_table.clone();

    let on_refresh = callbacks.on_refresh.clone();
    let on_export_docs = callbacks.on_export_docs.clone();

    let connected_tables: HashSet<String> = if let Some(sel) = &selected_table {
        let mut set = HashSet::new();
        set.insert(sel.clone());
        for e in &st.edges {
            if &e.from_table == sel || &e.to_table == sel {
                set.insert(e.from_table.clone());
                set.insert(e.to_table.clone());
            }
        }
        set
    } else {
        HashSet::new()
    };

    let export_menu = MenuButton::new(
        "er-export-menu",
        Button::new("er-export-btn", "Export").outline().small().icon(IconName::Share),
        {
            let er_cp = er.clone();
            let on_exp = on_export_docs.clone();
            move |menu, _, _| {
                let er_cp = er_cp.clone();
                let exp1 = on_exp.clone();
                let exp2 = on_exp.clone();
                let exp3 = on_exp.clone();
                menu.item(PopupMenuItem::new("Copy Mermaid ER").on_click(move |_, window, cx| {
                    let m = er_cp.read(cx).to_mermaid();
                    cx.write_to_clipboard(ClipboardItem::new_string(m));
                    toast(window, cx, Status::Info, "Copied Mermaid ER diagram", None);
                }))
                .separator()
                .item(
                    PopupMenuItem::new("Export HTML Documentation…")
                        .on_click(move |_, window, cx| exp1(DocsExportFormat::Html, window, cx)),
                )
                .item(
                    PopupMenuItem::new("Export DBML Schema…")
                        .on_click(move |_, window, cx| exp2(DocsExportFormat::Dbml, window, cx)),
                )
                .item(
                    PopupMenuItem::new("Export Markdown Docs…")
                        .on_click(move |_, window, cx| exp3(DocsExportFormat::Markdown, window, cx)),
                )
            }
        },
    );

    let bottom_bar = div()
        .id("er-bottom-toolbar")
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .h(px(30.0))
        .px(px(10.0))
        .bg(pal.toolbar_bg.hsla())
        .border_t_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(NavIcon::new(NavIconKind::Model).size(14.0))
                .child(audited_text(div().text_size(px(11.0)).text_color(c.text_secondary.hsla()), st.summary()))
                .when_some(selected_table.clone(), |d, tbl| {
                    d.child(
                        div().px(px(6.0)).py(px(1.5)).rounded(px(3.0)).bg(pal.object_row_selected.hsla()).child(
                            audited_text(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(pal.object_row_selected_fg.hsla()),
                                tbl,
                            ),
                        ),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(Button::new("er-auto-layout", "Auto Layout").ghost().small().on_click({
                    let er = er.clone();
                    move |_, _, cx| {
                        er.update(cx, |s, cx| {
                            s.auto_layout();
                            s.fit_to_view(960.0, 620.0);
                            cx.notify();
                        });
                    }
                }))
                .child(div().w(px(1.0)).h(px(14.0)).bg(pal.separator.hsla()))
                .child(Button::new("er-zoom-out", "−").ghost().small().on_click({
                    let er = er.clone();
                    move |_, _, cx| {
                        er.update(cx, |s, cx| {
                            s.zoom = (s.zoom - 0.12).max(0.45);
                            cx.notify();
                        });
                    }
                }))
                .child(audited_text(
                    div().w(px(38.0)).flex().justify_center().text_size(px(11.0)).text_color(c.text.hsla()),
                    format!("{}%", (zoom * 100.0).round() as i32),
                ))
                .child(Button::new("er-zoom-in", "+").ghost().small().on_click({
                    let er = er.clone();
                    move |_, _, cx| {
                        er.update(cx, |s, cx| {
                            s.zoom = (s.zoom + 0.12).min(1.8);
                            cx.notify();
                        });
                    }
                }))
                .child(Button::new("er-zoom-fit", "Fit").ghost().small().on_click({
                    let er = er.clone();
                    move |_, _, cx| {
                        er.update(cx, |s, cx| {
                            s.fit_to_view(960.0, 620.0);
                            cx.notify();
                        });
                    }
                }))
                .child(export_menu)
                .child(
                    div()
                        .id("er-refresh")
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(24.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(pal.hover_bg.hsla()))
                        .on_click(move |_, window, cx| on_refresh(window, cx))
                        .child(NavIcon::new(NavIconKind::Refresh).size(13.0)),
                ),
        );

    let nodes = st.nodes.clone();
    let edges = st.edges.clone();
    let accent = pal.model_card_header;
    let line_muted = if cx.prism().is_dark() { Rgba::hex(0x738496) } else { Rgba::hex(0x4E6178) };
    let grid_line = pal.separator;
    let sel_table_paint = selected_table.clone();

    let edge_layer = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // Paint crisp architectural grid lines matching Navicat ER Diagram / Model workspace
            let pitch = (22.0 * zoom).clamp(12.0, 44.0);
            let ox = (pan_x * zoom).rem_euclid(pitch);
            let oy = (pan_y * zoom).rem_euclid(pitch);
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let mut gx = ox;
            while gx < w {
                window.paint_quad(gpui_kit::fill(
                    gpui_kit::Bounds::new(
                        point(bounds.origin.x + px(gx), bounds.origin.y),
                        gpui_kit::size(px(1.0), px(h)),
                    ),
                    grid_line.with_alpha(0.5).hsla(),
                ));
                gx += pitch;
            }
            let mut gy = oy;
            while gy < h {
                window.paint_quad(gpui_kit::fill(
                    gpui_kit::Bounds::new(
                        point(bounds.origin.x, bounds.origin.y + px(gy)),
                        gpui_kit::size(px(w), px(1.0)),
                    ),
                    grid_line.with_alpha(0.5).hsla(),
                ));
                gy += pitch;
            }

            let node_map: HashMap<&str, &ErEntityNode> = nodes.iter().map(|n| (n.table.as_str(), n)).collect();
            for e in &edges {
                let (Some(from_node), Some(to_node)) =
                    (node_map.get(e.from_table.as_str()), node_map.get(e.to_table.as_str()))
                else {
                    continue;
                };

                let from_center_x = from_node.x + CARD_BASE_W * 0.5;
                let to_center_x = to_node.x + CARD_BASE_W * 0.5;
                let (from_exit_x, from_dir, to_exit_x, to_dir) = if from_center_x >= to_center_x {
                    (from_node.x, -1.0f32, to_node.x + CARD_BASE_W, 1.0f32)
                } else {
                    (from_node.x + CARD_BASE_W, 1.0f32, to_node.x, -1.0f32)
                };

                let fy = from_node.column_local_center_y(&e.from_col);
                let ty = to_node.column_local_center_y(&e.to_col);

                let start_x = bounds.origin.x + px((pan_x + from_exit_x) * zoom);
                let start_y = bounds.origin.y + px((pan_y + from_node.y) * zoom + fy);
                let end_x = bounds.origin.x + px((pan_x + to_exit_x) * zoom);
                let end_y = bounds.origin.y + px((pan_y + to_node.y) * zoom + ty);

                let offset = ((from_exit_x - to_exit_x).abs() * 0.45 * zoom).clamp(32.0 * zoom, 120.0 * zoom);
                let start = point(start_x, start_y);
                let end = point(end_x, end_y);
                let c1 = point(start_x + px(from_dir * offset), start_y);
                let c2 = point(end_x + px(to_dir * offset), end_y);

                let is_highlighted =
                    sel_table_paint.as_deref().is_some_and(|sel| sel == e.from_table || sel == e.to_table);
                let stroke_color = if is_highlighted {
                    accent.hsla()
                } else if sel_table_paint.is_some() {
                    line_muted.with_alpha(0.45).hsla()
                } else {
                    line_muted.hsla()
                };
                let stroke_w = if is_highlighted { 2.2 } else { 1.4 };

                let mut pb = PathBuilder::stroke(px(stroke_w));
                pb.move_to(start);
                pb.cubic_bezier_to(end, c1, c2);
                if let Ok(path) = pb.build() {
                    window.paint_path(path, stroke_color);
                }

                // Draw Crow's Foot markers at both ends:
                // 1) "||" (one-and-only-one) on referenced PK target (`end`, direction `to_dir`)
                let tick_x = end_x + px(to_dir * 7.0 * zoom);
                let tick_h = px(5.0 * zoom);
                let mut pk_bar = PathBuilder::stroke(px(stroke_w));
                pk_bar.move_to(point(tick_x, end_y - tick_h));
                pk_bar.line_to(point(tick_x, end_y + tick_h));
                let tick_x2 = end_x + px(to_dir * 11.0 * zoom);
                pk_bar.move_to(point(tick_x2, end_y - tick_h));
                pk_bar.line_to(point(tick_x2, end_y + tick_h));
                if let Ok(p) = pk_bar.build() {
                    window.paint_path(p, stroke_color);
                }

                // 2) Crow's foot "—<" (many) on FK source (`start`, direction `from_dir`)
                let fork_base = start_x + px(from_dir * 10.0 * zoom);
                let mut fk_foot = PathBuilder::stroke(px(stroke_w));
                fk_foot.move_to(point(fork_base, start_y));
                fk_foot.line_to(point(start_x, start_y - px(5.0 * zoom)));
                fk_foot.move_to(point(fork_base, start_y));
                fk_foot.line_to(point(start_x, start_y + px(5.0 * zoom)));
                if e.nullable {
                    let ox = fork_base + px(from_dir * 5.0 * zoom);
                    fk_foot.move_to(point(ox, start_y - px(3.0 * zoom)));
                    fk_foot.line_to(point(ox + px(3.0 * zoom), start_y));
                    fk_foot.line_to(point(ox, start_y + px(3.0 * zoom)));
                    fk_foot.line_to(point(ox - px(3.0 * zoom), start_y));
                    fk_foot.line_to(point(ox, start_y - px(3.0 * zoom)));
                }
                if let Ok(p) = fk_foot.build() {
                    window.paint_path(p, stroke_color);
                }
            }
        },
    )
    .size_full();

    let mut cards = div().relative().size_full();
    for (ix, node) in st.nodes.iter().enumerate() {
        let left = (pan_x + node.x) * zoom;
        let top = (pan_y + node.y) * zoom;
        let card_w = CARD_BASE_W * zoom;
        let tbl_name = node.table.clone();
        let tbl_select = node.table.clone();
        let on_open = callbacks.on_open_table.clone();
        let is_selected = selected_table.as_deref() == Some(node.table.as_str());
        let is_neighbor = connected_tables.contains(&node.table);
        let card_border = if is_selected {
            pal.object_row_selected
        } else if is_neighbor {
            pal.model_card_header
        } else {
            pal.separator
        };

        let mut cols_el = div().flex().flex_col().gap(px(1.0)).px(px(space.xs)).py(px(4.0));
        for col in node.columns.iter().take(MAX_VISIBLE_COLS) {
            let is_fk = node.fk_columns.contains(&col.name);
            let key_icon: Option<AnyElement> = match (col.is_primary_key, is_fk) {
                (true, _) => Some(NavIcon::new(NavIconKind::PrimaryKey).size(12.0).into_any_element()),
                (false, true) => Some(NavIcon::new(NavIconKind::ForeignKey).size(12.0).into_any_element()),
                (false, false) => None,
            };
            cols_el = cols_el.child(
                div()
                    .h(px(COL_ROW_H))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(space.xs))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .min_w_0()
                            .child(
                                div()
                                    .w(px(14.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when_some(key_icon, |d, ic| d.child(ic)),
                            )
                            .child(
                                Text::new(col.name.clone())
                                    .role(TextRole::Caption)
                                    .weight(if col.is_primary_key {
                                        prism_ui::tokens::Weight::SEMIBOLD
                                    } else {
                                        prism_ui::tokens::Weight::REGULAR
                                    })
                                    .truncate(),
                            )
                            .when(!col.is_nullable && !col.is_primary_key, |d| {
                                d.child(audited_text(
                                    div()
                                        .text_size(px(9.0))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(c.text_tertiary.hsla()),
                                    "NN",
                                ))
                            }),
                    )
                    .child(audited_text(
                        div()
                            .flex_shrink_0()
                            .font_family(mono.clone())
                            .text_size(px((ty_mono.size - 1.5).max(10.0)))
                            .text_color(c.text_secondary.hsla()),
                        col.data_type.to_ascii_lowercase(),
                    )),
            );
        }
        if node.columns.len() > MAX_VISIBLE_COLS {
            cols_el = cols_el
                .child(Text::caption(format!("+{} more", node.columns.len() - MAX_VISIBLE_COLS)).tone(Tone::Tertiary));
        }

        let er_drag = er.clone();
        let er_click = er.clone();

        cards = cards.child(
            div()
                .id(("er-card", ix))
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(card_w))
                .rounded(px(4.0))
                .bg(pal.content_bg.hsla())
                .border_1()
                .border_color(card_border.hsla())
                .overflow_hidden()
                .child(
                    div()
                        .id(("er-card-hdr", ix))
                        .cursor_grab()
                        .h(px(CARD_HEADER_H))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(space.xs))
                        .px(px(8.0))
                        .rounded_t(px(3.0))
                        .bg(if is_selected { pal.object_row_selected } else { pal.model_card_header }.hsla())
                        .border_b_1()
                        .border_color(pal.model_card_header.hsla())
                        .on_mouse_down(MouseButton::Left, move |ev, _, cx| {
                            cx.stop_propagation();
                            er_drag.update(cx, |s, cx| {
                                s.selected_table = Some(tbl_select.clone());
                                if let Some(n) = s.nodes.get(ix) {
                                    let mx = ev.position.x.as_f32() / s.zoom - n.x;
                                    let my = ev.position.y.as_f32() / s.zoom - n.y;
                                    s.dragging_node = Some((ix, mx, my));
                                }
                                cx.notify();
                            });
                        })
                        .on_click(move |ev, window, cx| {
                            cx.stop_propagation();
                            if ev.click_count() == 2 {
                                on_open(tbl_name.clone(), window, cx);
                            } else {
                                er_click.update(cx, |s, cx| {
                                    s.dragging_node = None;
                                    cx.notify();
                                });
                            }
                        })
                        .child(div().w(px(16.0)))
                        .child(
                            div().flex_1().min_w_0().flex().justify_center().child(audited_text(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(Rgba::WHITE.hsla()),
                                node.table.clone(),
                            )),
                        )
                        .child(audited_text(
                            div().w(px(16.0)).flex().justify_end().text_size(px(10.0)).text_color(Rgba::WHITE.hsla()),
                            node.columns.len().to_string(),
                        )),
                )
                .child(cols_el),
        );
    }

    let er_pan_down = er.clone();
    let er_move = er.clone();
    let er_up = er.clone();
    let er_wheel = er.clone();

    let canvas_area: AnyElement = if st.nodes.is_empty() && !st.loading {
        div()
            .flex_1()
            .child(
                EmptyState::new(IconName::GitBranch, "No entities in diagram")
                    .message("Connect to a relational database and open ER Diagram from a database or schema."),
            )
            .into_any_element()
    } else {
        div()
            .id("er-canvas-area")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(pal.content_bg.hsla())
            .on_mouse_down(MouseButton::Left, move |ev, _, cx| {
                er_pan_down.update(cx, |s, cx| {
                    s.selected_table = None;
                    s.panning_origin = Some((ev.position.x.as_f32(), ev.position.y.as_f32()));
                    cx.notify();
                });
            })
            .on_mouse_move(move |ev, _, cx| {
                er_move.update(cx, |s, cx| {
                    if let Some((ix, ox, oy)) = s.dragging_node {
                        let nx = ev.position.x.as_f32() / s.zoom - ox;
                        let ny = ev.position.y.as_f32() / s.zoom - oy;
                        if let Some(n) = s.nodes.get_mut(ix) {
                            n.x = nx;
                            n.y = ny;
                            cx.notify();
                        }
                    } else if let Some((px0, py0)) = s.panning_origin {
                        let dx = (ev.position.x.as_f32() - px0) / s.zoom;
                        let dy = (ev.position.y.as_f32() - py0) / s.zoom;
                        s.pan_x += dx;
                        s.pan_y += dy;
                        s.panning_origin = Some((ev.position.x.as_f32(), ev.position.y.as_f32()));
                        cx.notify();
                    }
                });
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                er_up.update(cx, |s, _| {
                    s.dragging_node = None;
                    s.panning_origin = None;
                });
            })
            .on_scroll(move |ev: &ScrollEvent, _, cx| {
                let dy = ev.delta.pixel_delta(px(20.0)).y.as_f32();
                if dy.abs() > 0.5 {
                    er_wheel.update(cx, |s, cx| {
                        let step = if dy > 0.0 { 0.06 } else { -0.06 };
                        s.zoom = (s.zoom + step).clamp(0.4, 2.0);
                        cx.notify();
                    });
                }
            })
            .child(edge_layer)
            .child(div().absolute().inset_0().child(cards))
            .into_any_element()
    };

    div()
        .id("er-diagram-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .when_some(st.error.clone(), |d, err| d.child(div().p(px(space.xs)).child(Banner::new(Status::Danger, err))))
        .child(canvas_area)
        .child(bottom_bar)
        .into_any_element()
}
