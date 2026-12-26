use dbx_core::models::connection::{ConnectionConfig, DatabaseType};
use dbx_core::scheduled_backup::{BackupSchedule, BackupSnapshot};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;

use crate::components::{NavIcon, NavIconKind, disabled_dim};
use crate::theme::NavicatPalette;

const FREQUENCIES: [(&str, &str); 3] = [("daily", "Daily"), ("weekly", "Weekly"), ("hourly", "Every Few Hours")];
const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

pub struct BackupWorkbenchState {
    pub connection_id: Option<String>,
    /// What is backed up and restored. Empty means every database of the server.
    pub database: String,
    /// Shown in the header, so that nobody restores into the wrong server.
    pub target: SharedString,
    pub read_only: bool,
    /// Why no backup can run at all.
    pub blocked: Option<String>,
    /// Whether the operating system runs backups while Thoptera is closed.
    pub background: bool,
    pub schedule_name_input: Entity<InputState>,
    pub dest_dir_input: Entity<InputState>,
    /// Index into `FREQUENCIES`.
    pub frequency: usize,
    /// Counted from Sunday.
    pub weekday: usize,
    pub time_input: Entity<InputState>,
    pub hours_input: Entity<InputState>,
    pub keep_input: Entity<InputState>,
    pub snapshot: Option<BackupSnapshot>,
    pub loading: bool,
    pub error: Option<String>,
}

impl BackupWorkbenchState {
    pub fn new(
        connection_id: Option<String>,
        default_dest: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let schedule_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Schedule name (e.g. Nightly Billing)"));
        let dest_dir_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Backup directory path");
            s.set_value(default_dest, window, cx);
            s
        });
        let mut input = |value: &'static str| cx.new(|cx| InputState::new(window, cx).default_value(value));
        Self {
            frequency: 0,
            weekday: 1,
            time_input: input("02:00"),
            hours_input: input("6"),
            keep_input: input("7"),
            connection_id,
            database: String::new(),
            target: SharedString::default(),
            read_only: false,
            blocked: None,
            background: false,
            schedule_name_input,
            dest_dir_input,
            snapshot: None,
            loading: false,
            error: None,
        }
    }

    /// Takes over when to run and how many backups to keep. DBX checks the time of day.
    pub fn apply_timing(&self, schedule: &mut BackupSchedule, cx: &App) -> Result<(), String> {
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        schedule.frequency = FREQUENCIES[self.frequency].0.into();
        schedule.weekday = self.weekday as u32;
        if schedule.frequency == "hourly" {
            schedule.interval_hours = read(&self.hours_input)
                .parse()
                .ok()
                .filter(|hours| (1..=168).contains(hours))
                .ok_or("Enter how many hours lie between two backups, from 1 to 168.")?;
        } else {
            schedule.time_of_day = read(&self.time_input);
        }
        schedule.retention_count = read(&self.keep_input)
            .parse()
            .ok()
            .filter(|keep| *keep > 0)
            .ok_or("Enter how many backups to keep, at least 1.")?;
        if schedule.name.trim().is_empty() {
            schedule.name = format!("{} {}", FREQUENCIES[self.frequency].1, self.target);
        }
        Ok(())
    }

    pub fn for_database(mut self, connection: &ConnectionConfig, database: String) -> Self {
        self.read_only = connection.read_only;
        self.target = match (connection.db_type == DatabaseType::Sqlite, database.is_empty()) {
            (true, _) => connection.name.clone(),
            (false, true) => format!("{} · all databases", connection.name),
            (false, false) => format!("{} · {database}", connection.name),
        }
        .into();
        self.database = database;
        self
    }
}

pub struct BackupCallbacks {
    pub on_refresh: crate::features::UiFn,
    pub on_backup_now: crate::features::UiFn,
    pub on_restore_now: crate::features::UiFn,
    pub on_save_schedule: crate::features::UiFn2<String, String>,
    pub on_set_background: crate::features::UiFn1<bool>,
    pub on_delete_schedule: crate::features::UiFn1<String>,
}

/// A time of the backup store, which writes RFC 3339 in UTC, on the clock of this computer.
fn local_time(stamp: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(stamp).map_or_else(
        |_| stamp.to_string(),
        |at| at.with_timezone(&chrono::Local).format("%a %e %b %Y, %H:%M").to_string(),
    )
}

fn timing_label(s: &BackupSchedule) -> String {
    match s.frequency.as_str() {
        "hourly" => format!("every {} h", s.interval_hours),
        "weekly" => {
            let day = WEEKDAYS.get(s.weekday as usize).copied().unwrap_or("?");
            format!("{day} at {} ({})", s.time_of_day, s.time_zone)
        }
        _ => format!("daily at {} ({})", s.time_of_day, s.time_zone),
    }
}

pub fn render_backup_view(
    bk: &Entity<BackupWorkbenchState>,
    callbacks: BackupCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let st = bk.read(cx);
    let n_inp = st.schedule_name_input.clone();
    let d_inp = st.dest_dir_input.clone();
    let on_ref = callbacks.on_refresh.clone();
    let on_now = callbacks.on_backup_now.clone();
    let on_res = callbacks.on_restore_now.clone();
    let on_save = callbacks.on_save_schedule.clone();
    let can_restore = st.connection_id.is_some() && !st.read_only;

    let schedules = st.snapshot.as_ref().map(|s| s.schedules.clone()).unwrap_or_default();

    let mut sched_list = div().flex().flex_col().gap(px(space.xs));
    if schedules.is_empty() {
        sched_list = sched_list.child(Text::caption("No scheduled backups saved yet.").tone(Tone::Secondary));
    } else {
        for (ix, s) in schedules.into_iter().enumerate() {
            let sid = s.id.clone();
            let on_del = callbacks.on_delete_schedule.clone();
            sched_list = sched_list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(px(space.sm))
                    .rounded(px(tokens.geometry.radius_md))
                    .bg(c.surface.hsla())
                    .border_1()
                    .border_color(pal.separator.hsla())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(Text::new(s.name.clone()).role(TextRole::Subheadline))
                            .child(
                                Text::caption(format!(
                                    "{} · next {} · keeps {} · {}",
                                    timing_label(&s),
                                    local_time(&s.next_run_at),
                                    s.retention_count,
                                    s.config.destination_directory
                                ))
                                .truncate()
                                .tone(Tone::Secondary),
                            ),
                    )
                    .child(
                        IconButton::new(("bk-del", ix), IconName::Trash, "Delete schedule")
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .on_click(move |_, window, cx| on_del(sid.clone(), window, cx)),
                    ),
            );
        }
    }

    let runs = st.snapshot.as_ref().map(|s| s.runs.as_slice()).unwrap_or_default();
    let run_list = div()
        .flex()
        .flex_col()
        .gap(px(space.xs))
        .when(runs.is_empty(), |d| d.child(Text::caption("No backups have run yet.").tone(Tone::Secondary)))
        .children(runs.iter().take(20).map(|run| {
            let status = match run.status.as_str() {
                "success" => Status::Success,
                "failed" => Status::Danger,
                "cancelled" => Status::Neutral,
                _ => Status::Info,
            };
            let detail = run.error.clone().unwrap_or_else(|| run.destination_directory.clone());
            div()
                .flex()
                .items_center()
                .gap(px(space.sm))
                .child(Badge::new(run.status.clone()).status(status))
                .child(Text::caption(format!("{} · {} · {detail}", local_time(&run.started_at), run.connection_name)))
        }));

    div()
        .id("backup-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(
            div()
                .h(px(34.0))
                .px(px(12.0))
                .bg(pal.toolbar_bg.hsla())
                .border_b_1()
                .border_color(pal.separator.hsla())
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(NavIcon::new(NavIconKind::Backup).size(15.0))
                        .child(Text::headline("Backup & Restore"))
                        .child(Text::caption(st.target.clone()).tone(Tone::Secondary))
                        .when(st.read_only, |d| d.child(Badge::new("Read-only").status(Status::Warning))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(space.xs))
                        .child(
                            Button::new("bk-now-btn", "Backup Now…")
                                .primary()
                                .small()
                                .disabled(st.connection_id.is_none())
                                .on_click(move |_, window, cx| on_now(window, cx)),
                        )
                        .child(disabled_dim(
                            !can_restore,
                            Button::new("bk-res-btn", "Restore…")
                                .outline()
                                .small()
                                .disabled(!can_restore)
                                .on_click(move |_, window, cx| on_res(window, cx)),
                        ))
                        .child(
                            IconButton::new("bk-ref-btn", IconName::RefreshCw, "Reload backup store")
                                .small()
                                .variant(ButtonVariant::Ghost)
                                .on_click(move |_, window, cx| on_ref(window, cx)),
                        ),
                ),
        )
        .child(
            div()
                .id("backup-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    Section::new("New Backup Schedule")
                        .description(if st.background {
                            "Runs while you are logged in, also when Thoptera is closed."
                        } else {
                            "Runs while Thoptera is open. A backup that was missed runs at the next start."
                        })
                        .child(render_timing(bk, cx))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space.xs))
                                .child(div().w(px(220.0)).child(control_sized(
                                    Input::new(&st.schedule_name_input),
                                    ControlSize::Small,
                                    cx,
                                )))
                                .child(div().flex_1().child(control_sized(
                                    Input::new(&st.dest_dir_input),
                                    ControlSize::Small,
                                    cx,
                                )))
                                .child(
                                    Button::new("bk-save-sched", "Save Schedule")
                                        .primary()
                                        .small()
                                        .disabled(st.connection_id.is_none())
                                        .on_click(move |_, window, cx| {
                                            let n = n_inp.read(cx).value().to_string();
                                            let d = d_inp.read(cx).value().to_string();
                                            on_save(n, d, window, cx);
                                        }),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(space.sm))
                        .child(
                            Switch::new("bk-background")
                                .accessibility_label("Run backups when Thoptera is closed")
                                .checked(st.background)
                                .on_change({
                                    let on_set = callbacks.on_set_background.clone();
                                    move |on, window, cx| on_set(on, window, cx)
                                }),
                        )
                        .child(Text::caption(
                            "Run backups when Thoptera is closed (adds a login job for your account)",
                        )),
                )
                .child(Section::new("Scheduled Backups").child(sched_list))
                .child(Section::new("Recent Runs").child(run_list))
                .when_some(st.error.clone(), |d, err| d.child(Banner::new(Status::Danger, err)))
                .when_some(st.blocked.clone(), |d, why| {
                    d.child(Banner::new(Status::Danger, format!("Backups cannot run: {why}")))
                }),
        )
        .into_any_element()
}

/// When a new schedule runs and how many of its backups are kept.
fn render_timing(bk: &Entity<BackupWorkbenchState>, cx: &App) -> AnyElement {
    let st = bk.read(cx);
    let number =
        |input: &Entity<InputState>| div().w(px(64.0)).child(control_sized(Input::new(input), ControlSize::Small, cx));
    // Label and field stay together when the row wraps.
    let field = |text: &'static str, input: &Entity<InputState>| {
        let label = Text::caption(text).tone(Tone::Secondary);
        div().flex().items_center().gap(px(6.0)).child(label).child(number(input))
    };
    let choice = |id: &'static str, selected: usize, set: fn(&mut BackupWorkbenchState, usize)| {
        let bk = bk.clone();
        SegmentedControl::new(id).size(ControlSize::Small).selected(selected).on_select(move |ix, _, cx| {
            bk.update(cx, |st, cx| {
                set(st, ix);
                cx.notify();
            });
        })
    };
    let frequency = FREQUENCIES[st.frequency].0;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(cx.prism().tokens().spacing.sm))
        .child(choice("bk-frequency", st.frequency, |st, ix| st.frequency = ix).options(FREQUENCIES.map(|f| f.1)))
        .when(frequency == "weekly", |d| {
            d.child(choice("bk-weekday", st.weekday, |st, ix| st.weekday = ix).options(WEEKDAYS.map(|day| &day[..3])))
        })
        .map(|d| match frequency {
            "hourly" => d.child(field("Hours between backups:", &st.hours_input)),
            _ => d.child(field("Time:", &st.time_input)),
        })
        .child(field("Backups to keep:", &st.keep_input))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn a_schedule_takes_the_timing_of_the_form(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let mut schedule: BackupSchedule = serde_json::from_value(serde_json::json!({
            "id": "s", "name": "", "enabled": true, "connectionId": "c", "databases": [], "tableFilterMode": "all",
            "tablePatterns": [], "selectedTables": [], "destinationDirectory": "/tmp", "includeStructure": true,
            "includeData": true, "includeObjects": true, "dropTableIfExists": false, "outputCompression": "none",
            "frequency": "daily", "intervalHours": 24, "timeOfDay": "02:00", "weekday": 1, "retentionCount": 1,
            "createdAt": "", "updatedAt": "", "nextRunAt": ""
        }))
        .expect("schedule");
        cx.update(|window, cx| {
            let form = cx.new(|cx| BackupWorkbenchState::new(None, String::new(), window, cx));
            form.update(cx, |form, cx| {
                form.target = "shop".into();
                (form.frequency, form.weekday) = (1, 5);
                form.time_input.update(cx, |input, cx| input.set_value("23:15", window, cx));
                form.apply_timing(&mut schedule, cx).expect("weekly");
                assert_eq!(timing_label(&schedule), "Friday at 23:15 (UTC)");
                assert_eq!((schedule.name.as_str(), schedule.retention_count), ("Weekly shop", 7));

                form.frequency = 2;
                form.apply_timing(&mut schedule, cx).expect("hourly");
                assert_eq!(timing_label(&schedule), "every 6 h");
                form.hours_input.update(cx, |input, cx| input.set_value("0", window, cx));
                assert!(form.apply_timing(&mut schedule, cx).is_err_and(|e| e.contains("hours")));
            });
        });
    }
}
