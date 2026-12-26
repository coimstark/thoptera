use dbx_core::db::vector_driver::CollectionInfo;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;

use crate::components::{NavIcon, NavIconKind};
use crate::theme::NavicatPalette;

pub struct VectorWorkbenchState {
    pub connection_id: String,
    pub database: String,
    pub collections: Vec<CollectionInfo>,
    pub selected: Option<CollectionInfo>,
    pub loading: bool,
    pub error: Option<String>,
}

impl VectorWorkbenchState {
    pub fn new(connection_id: String, database: String) -> Self {
        Self { connection_id, database, collections: Vec::new(), selected: None, loading: true, error: None }
    }
}

pub struct VectorWorkbenchCallbacks {
    pub on_refresh: crate::features::UiFn,
    pub on_select_collection: crate::features::UiFn1<String>,
}

pub fn render_vector_workbench(
    vec_st: &Entity<VectorWorkbenchState>,
    callbacks: VectorWorkbenchCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let st = vec_st.read(cx);
    let on_refresh = callbacks.on_refresh.clone();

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
                .child(NavIcon::new(NavIconKind::VectorIndex).size(15.0))
                .child(Text::headline("Vector Collections"))
                .child(Badge::new(st.collections.len().to_string()).status(Status::Neutral)),
        )
        .child(
            IconButton::new("vec-refresh", IconName::RefreshCw, "Reload vector collections")
                .small()
                .variant(ButtonVariant::Ghost)
                .on_click(move |_, window, cx| on_refresh(window, cx)),
        );

    let mut list = div()
        .id("vec-coll-list")
        .w(px(260.0))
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
    for (ix, col) in st.collections.iter().enumerate() {
        let active = st.selected.as_ref().is_some_and(|s| s.name == col.name);
        let cname = col.name.clone();
        let on_sel = callbacks.on_select_collection.clone();
        list = list.child(
            div()
                .id(("vec-row", ix))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .px(px(space.sm))
                .py(px(space.xs))
                .rounded(px(tokens.geometry.radius_sm))
                .bg(if active { c.selected } else { Rgba::TRANSPARENT }.hsla())
                .hover(move |s| s.bg(c.hover_layer.hsla()))
                .on_click(move |_, window, cx| on_sel(cname.clone(), window, cx))
                .child(Text::new(col.name.clone()).role(TextRole::Subheadline).truncate())
                .when_some(col.dimension, |d, dim| d.child(Badge::new(format!("{dim}d")).status(Status::Info))),
        );
    }

    let detail: AnyElement = match &st.selected {
        Some(col) => {
            let mut props = PropertyList::new().label_width(140.0);
            props = props.row("Collection", col.name.clone());
            props = props.row("Identifier", col.id.clone());
            if let Some(dim) = col.dimension {
                props = props.row("Dimensions", dim.to_string());
            }
            if let Some(kind) = &col.kind {
                props = props.row("Index Kind", kind.clone());
            }
            if let Some(bucket) = &col.bucket_name {
                props = props.row("Bucket", bucket.clone());
            }
            if !col.aliases.is_empty() {
                props = props.row("Aliases", col.aliases.join(", "));
            }
            div()
                .id("vec-detail-scroll")
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scrollbar()
                .p(px(space.lg))
                .flex()
                .flex_col()
                .gap(px(space.lg))
                .child(
                    div()
                        .flex()
                        .gap(px(space.md))
                        .child(
                            div().flex_1().child(
                                Stat::new(
                                    "vec-stat-dim",
                                    "Dimensions",
                                    col.dimension.map(|d| d.to_string()).unwrap_or_else(|| "—".into()),
                                )
                                .icon(IconName::Sparkles),
                            ),
                        )
                        .child(
                            div().flex_1().child(
                                Stat::new(
                                    "vec-stat-kind",
                                    "Collection Kind",
                                    col.kind.clone().unwrap_or_else(|| "Vector".into()),
                                )
                                .icon(IconName::Layers),
                            ),
                        )
                        .child(
                            div().flex_1().child(
                                Stat::new("vec-stat-alias", "Aliases", col.aliases.len().to_string())
                                    .icon(IconName::GitBranch),
                            ),
                        ),
                )
                .child(Section::new("Collection Metadata").child(props))
                .into_any_element()
        }
        None => div()
            .flex_1()
            .child(
                EmptyState::new(IconName::Layers, "Vector Index Explorer")
                    .message("Select a collection to inspect dimensions, metrics, and metadata."),
            )
            .into_any_element(),
    };

    div()
        .id("vector-workbench-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(c.background.hsla())
        .child(header)
        .when_some(st.error.clone(), |d, err| d.child(div().p(px(space.xs)).child(Banner::new(Status::Danger, err))))
        .child(div().flex_1().min_h_0().flex().child(list).child(detail))
        .into_any_element()
}
