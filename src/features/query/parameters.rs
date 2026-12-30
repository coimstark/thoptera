//! The form for the parameters of a query. It appears as soon as the text has one, and the text can
//! be hidden, so that a saved query is a form for somebody who does not read SQL.

use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{Context, Entity, Render, Window, div, prelude::*, px};
use prism_ui::prelude::*;

use crate::app::parameters::{Parameter, ParameterType, QueryParameters, ValueSet, describe, value_of};
use crate::components::{DialogField, field_dialog, toast};
use crate::theme::NavicatPalette;

struct Field {
    parameter: Parameter,
    input: Entity<InputState>,
    /// Send `NULL` instead of what is in the field.
    null: bool,
}

pub struct ParameterForm {
    db_type: DatabaseType,
    fields: Vec<Field>,
    /// Described parameters the text does not have at the moment: they come back when it has them again.
    away: Vec<Parameter>,
    sets: Vec<ValueSet>,
    chosen_set: Option<usize>,
    /// The text of the query is hidden.
    pub alone: bool,
}

impl ParameterForm {
    pub fn new(db_type: DatabaseType) -> Self {
        Self { db_type, fields: Vec::new(), away: Vec::new(), sets: Vec::new(), chosen_set: None, alone: false }
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// Follows the text: new parameters get a field, and what was entered for the others stays.
    pub fn follow(&mut self, sql: &str, window: &mut Window, cx: &mut Context<Self>) {
        let known: Vec<_> = self.fields.iter().map(|field| &field.parameter).chain(&self.away).cloned().collect();
        let wanted = describe(sql, self.db_type, &known);
        if wanted.iter().map(|p| &p.name).eq(self.fields.iter().map(|field| &field.parameter.name)) {
            return;
        }
        self.arrange(wanted, window, cx);
    }

    fn arrange(&mut self, wanted: Vec<Parameter>, window: &mut Window, cx: &mut Context<Self>) {
        let mut before = std::mem::take(&mut self.fields);
        for parameter in wanted {
            self.away.retain(|away| away.name != parameter.name);
            let field = match before.iter().position(|field| field.parameter.name == parameter.name) {
                Some(at) => Field { parameter, ..before.remove(at) },
                None => {
                    let value = parameter.default.clone().unwrap_or_default();
                    let example = parameter.kind.example();
                    let input = cx.new(|cx| InputState::new(window, cx).placeholder(example).default_value(value));
                    Field { parameter, input, null: false }
                }
            };
            self.fields.push(field);
        }
        self.away.extend(before.into_iter().map(|field| field.parameter));
        cx.notify();
    }

    /// Takes what was kept with the query.
    pub fn restore(&mut self, kept: QueryParameters, window: &mut Window, cx: &mut Context<Self>) {
        self.sets = kept.sets;
        let here: Vec<_> = self.fields.iter().map(|field| field.parameter.name.clone()).collect();
        let (known, away): (Vec<_>, Vec<_>) = kept.parameters.into_iter().partition(|p| here.contains(&p.name));
        self.away = away;
        for field in &mut self.fields {
            let Some(parameter) = known.iter().find(|p| p.name == field.parameter.name) else { continue };
            field.parameter = parameter.clone();
            let (value, example) = (parameter.default.clone().unwrap_or_default(), parameter.kind.example());
            field.input.update(cx, |input, cx| {
                input.set_placeholder(example, window, cx);
                if input.value().is_empty() {
                    input.set_value(value, window, cx);
                }
            });
        }
        cx.notify();
    }

    /// What is worth keeping. Entered values belong to it only as a named set.
    pub fn kept(&self) -> QueryParameters {
        let here = self.fields.iter().map(|field| field.parameter.clone());
        QueryParameters { parameters: here.chain(self.away.iter().cloned()).collect(), sets: self.sets.clone() }
    }

    fn entered(&self, cx: &gpui_kit::App) -> Vec<(String, Option<String>)> {
        let value = |field: &Field| (!field.null).then(|| field.input.read(cx).value().to_string());
        self.fields.iter().map(|field| (field.parameter.name.clone(), value(field))).collect()
    }

    /// The checked values, or what is wrong with the first that cannot be sent.
    pub fn values(&self, cx: &gpui_kit::App) -> Result<Vec<(String, dbx_drivers::bound::BoundValue)>, String> {
        let entered = self.entered(cx).into_iter().zip(&self.fields);
        entered.map(|((name, value), field)| Ok((name, value_of(&field.parameter, value.as_deref())?))).collect()
    }

    /// Goes to the first field that needs a value.
    pub fn focus_problem(&self, window: &mut Window, cx: &mut Context<Self>) {
        let wrong = self.entered(cx).into_iter().zip(&self.fields);
        let wrong = wrong.into_iter().find(|((_, value), field)| value_of(&field.parameter, value.as_deref()).is_err());
        if let Some((_, field)) = wrong {
            field.input.clone().update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn choose_set(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = self.sets.get(ix).cloned() else { return };
        for field in &mut self.fields {
            let Some((_, value)) = set.values.iter().find(|(name, _)| *name == field.parameter.name) else { continue };
            field.null = value.is_none();
            let value = value.clone().unwrap_or_default();
            field.input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.chosen_set = Some(ix);
        cx.notify();
    }

    fn save_set(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let name = self.chosen_set.and_then(|ix| self.sets.get(ix)).map(|set| set.name.clone()).unwrap_or_default();
        let message = "The values that are entered now can be used again under this name.";
        let field = DialogField::new("Name", name);
        field_dialog(window, cx, "Save Values", message, vec![field], "Save", move |values, _, cx| {
            let name = values[0].trim().to_string();
            if name.is_empty() {
                return Err("Enter a name.".into());
            }
            let _ = this.update(cx, |form, cx| {
                let set = ValueSet { values: form.entered(cx), name };
                let at = form.sets.iter().position(|known| known.name == set.name);
                match at {
                    Some(at) => form.sets[at] = set,
                    None => form.sets.push(set),
                }
                form.chosen_set = at.or(Some(form.sets.len() - 1));
                cx.notify();
            });
            Ok(())
        });
    }

    fn describe_field(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parameter) = self.fields.get(ix).map(|field| field.parameter.clone()) else { return };
        let this = cx.entity().downgrade();
        let fields = vec![
            DialogField::new("Description", parameter.description.clone()).placeholder("What it is for"),
            DialogField::new("Default", parameter.default.clone().unwrap_or_default())
                .placeholder(parameter.kind.example()),
        ];
        let title = format!("Parameter {}", parameter.name);
        field_dialog(window, cx, title, "Shown beside the field.", fields, "Keep", move |values, window, cx| {
            let default = Some(values[1].clone()).filter(|value| !value.is_empty());
            if default.is_some() {
                value_of(&parameter, default.as_deref())?;
            }
            let description = values[0].trim().to_string();
            let _ = this.update(cx, |form, cx| {
                let Some(field) = form.fields.get_mut(ix) else { return };
                field.parameter.description = description;
                if field.input.read(cx).value().is_empty() {
                    let value = default.clone().unwrap_or_default();
                    field.input.update(cx, |input, cx| input.set_value(value, window, cx));
                }
                field.parameter.default = default;
                cx.notify();
            });
            Ok(())
        });
    }
}

impl Render for ParameterForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.prism().colors();
        let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
        let this = cx.entity().downgrade();
        let alone = self.alone;
        let rows = self.fields.iter().enumerate().map(|(ix, field)| {
            let parameter = &field.parameter;
            let label = if parameter.name.bytes().all(|b| b.is_ascii_digit()) {
                format!("Value {}", parameter.name)
            } else {
                parameter.name.replace('_', " ")
            };
            let types = ParameterType::ALL;
            let selected = types.iter().position(|(kind, _)| *kind == parameter.kind).unwrap_or(0);
            let (on_type, on_null, on_needed) = (this.clone(), this.clone(), this.clone());
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(130.0)).flex_shrink_0().child(Text::caption(label).truncate()))
                .child(div().w(px(220.0)).flex_shrink_0().child(control_sized(
                    Input::new(&field.input).disabled(field.null),
                    ControlSize::Small,
                    cx,
                )))
                .when(!alone, |d| {
                    d.child(
                        Picker::new(("parameter-type", ix), "Type")
                            .size(ControlSize::Small)
                            .value_only()
                            .options(types.iter().map(|(_, label)| *label))
                            .selected(selected)
                            .on_select(move |chosen, window, cx| {
                                let _ = on_type.update(cx, |form, cx| {
                                    let Some(field) = form.fields.get_mut(ix) else { return };
                                    field.parameter.kind = types[chosen].0;
                                    let example = types[chosen].0.example();
                                    field.input.update(cx, |input, cx| input.set_placeholder(example, window, cx));
                                    cx.notify();
                                });
                            }),
                    )
                })
                .when(!parameter.required, |d| {
                    d.child(super::super::tools::switch(
                        ("parameter-null", ix),
                        "NULL",
                        field.null,
                        move |on, _, cx| {
                            let _ = on_null.update(cx, |form, cx| {
                                if let Some(field) = form.fields.get_mut(ix) {
                                    field.null = on;
                                }
                                cx.notify();
                            });
                        },
                    ))
                })
                .when(!alone, |d| {
                    d.child(super::super::tools::switch(
                        ("parameter-required", ix),
                        "Required",
                        parameter.required,
                        move |on, _, cx| {
                            let _ = on_needed.update(cx, |form, cx| {
                                if let Some(field) = form.fields.get_mut(ix) {
                                    field.parameter.required = on;
                                    field.null &= !on;
                                }
                                cx.notify();
                            });
                        },
                    ))
                    .child(
                        IconButton::new(("parameter-describe", ix), IconName::Pencil, "Describe this parameter")
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(move |form, _, window, cx| form.describe_field(ix, window, cx))),
                    )
                })
                .child(
                    div()
                        .min_w_0()
                        .child(Text::caption(parameter.description.clone()).tone(Tone::Secondary).truncate()),
                )
        });
        let sets = self.sets.iter().map(|set| set.name.clone()).collect::<Vec<_>>();
        div()
            .id("query-parameters")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .max_h(px(230.0))
            .overflow_y_scrollbar()
            .gap(px(5.0))
            .p(px(8.0))
            .bg(pal.toolbar_bg.hsla())
            .border_t_1()
            .border_color(pal.separator.hsla())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Text::caption("Parameters").tone(Tone::Secondary))
                    .when(!sets.is_empty(), |d| {
                        d.child(
                            Picker::new("parameter-sets", "Saved values")
                                .size(ControlSize::Small)
                                .options(sets)
                                .selected(self.chosen_set.unwrap_or(usize::MAX))
                                .on_select({
                                    let this = this.clone();
                                    move |ix, window, cx| {
                                        let _ = this.update(cx, |form, cx| form.choose_set(ix, window, cx));
                                    }
                                }),
                        )
                    })
                    .child(
                        Button::new("parameter-save", "Save Values…")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|form, _, window, cx| form.save_set(window, cx))),
                    )
                    .child(
                        Button::new("parameter-alone", if alone { "Show SQL" } else { "Hide SQL" })
                            .ghost()
                            .small()
                            .on_click(cx.listener(|form, _, _, cx| {
                                form.alone = !form.alone;
                                cx.notify();
                            })),
                    ),
            )
            .children(rows)
    }
}

/// Says why the values cannot be sent, and goes there.
pub fn report(form: &Entity<ParameterForm>, problem: String, window: &mut Window, cx: &mut gpui_kit::App) {
    toast(window, cx, Status::Warning, "A value is missing or wrong", Some(problem.into()));
    form.update(cx, |form, cx| form.focus_problem(window, cx));
}
