//! New versions of Thoptera in the window: a button in the status bar and one dialog. Work goes
//! on during a download, and nothing is installed before the user said so.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::text::TextView;
use gpui_kit::{Context, Entity, Global, Render, WeakEntity, Window, div, prelude::*, px};
use prism_ui::prelude::*;
use tokio::sync::watch;

use super::{DocumentTab, ThopteraWorkspace, in_own_window};
use crate::app::AppServices;
use crate::components::toast;
use crate::tasks::{DbRuntime, TaskKind, TaskStatus};
use crate::update::install::{Installation, Plan, Workplace, hand_over, stage};
use crate::update::{self, Offer, Source, Stopped};

const DOWNLOAD_PAGE: &str = "https://thoptera.coim.uk/downloads/";
/// Not among the first things that happen, which the user waits for.
const FIRST_CHECK: Duration = Duration::from_secs(20);
const CHECK_AGAIN: Duration = Duration::from_secs(24 * 60 * 60);
/// How long the helper may need to write down how it went.
const OUTCOME: Duration = Duration::from_secs(15);

/// Where the app updates itself from. `main` sets it, and tests set their own; without it the
/// app never asks a server.
pub struct Updater {
    pub source: Source,
    pub work: Workplace,
    pub installation: Result<Installation, String>,
    /// Kept as long as the app runs. The installation is not replaced before.
    pub in_use: Option<std::fs::File>,
    pub automatic: bool,
}

impl Global for Updater {}

impl Updater {
    /// Waits when this installation is being replaced right now.
    pub fn of_this_program() -> Result<Self, String> {
        let (work, installation) = update::this_installation()?;
        let in_use = work.enter().map_err(|e| e.to_string())?;
        Ok(Self { source: Source::default(), work, installation, in_use: Some(in_use), automatic: true })
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Checking,
    Newest,
    Offered(Offer),
    Downloading(Offer, Arc<AtomicU64>, watch::Sender<bool>),
    /// Verified and unpacked beside the installed version.
    Ready(Offer, Plan),
    Failed(Option<Offer>, String),
}

pub struct Updates {
    phase: Phase,
    workspace: WeakEntity<ThopteraWorkspace>,
}

impl Updates {
    pub fn new(workspace: WeakEntity<ThopteraWorkspace>) -> Self {
        Self { phase: Phase::Idle, workspace }
    }

    fn offer(&self) -> Option<&Offer> {
        match &self.phase {
            Phase::Offered(offer) | Phase::Downloading(offer, ..) | Phase::Ready(offer, _) => Some(offer),
            Phase::Failed(offer, _) => offer.as_ref(),
            _ => None,
        }
    }

    /// For the status bar. Failed checks are told only to those who asked.
    pub fn label(&self) -> Option<SharedString> {
        let version = &self.offer()?.manifest.version;
        Some(match &self.phase {
            Phase::Downloading(offer, done, _) => format!("Downloading {version}: {}%", percent(offer, done)).into(),
            Phase::Ready(..) => format!("Restart to update to {version}").into(),
            Phase::Failed(..) => format!("Update to {version} failed").into(),
            _ => format!("Thoptera {version} is available").into(),
        })
    }

    fn set(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.phase = phase;
        cx.notify();
        let _ = self.workspace.update(cx, |_, cx| cx.notify());
    }

    /// `asked`: by the user, who then gets an answer in any case.
    fn check(&mut self, asked: bool, skipped: Option<String>, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Checking | Phase::Downloading(..) | Phase::Ready(..)) {
            return;
        }
        let Some(updater) = cx.try_global::<Updater>() else {
            if asked {
                self.set(Phase::Failed(None, "This copy of Thoptera does not update itself.".into()), cx);
            }
            return;
        };
        let (source, work, installation) = (updater.source.clone(), updater.work.clone(), updater.installation.clone());
        let task = cx.global::<DbRuntime>().handle().spawn(async move {
            let client = update::client()?;
            update::check(&client, &source, &work, &update::current_version(), installation).await
        });
        if asked {
            self.set(Phase::Checking, cx);
        }
        cx.spawn(async move |this, cx| {
            let answer = task.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| match answer {
                Ok(Some(offer)) if !asked && Some(offer.manifest.version.to_string()) == skipped => {}
                Ok(Some(offer)) => this.set(Phase::Offered(offer), cx),
                Ok(None) if asked => this.set(Phase::Newest, cx),
                Err(error) if asked => this.set(Phase::Failed(None, error), cx),
                Err(error) => tracing::info!("no answer about updates: {error}"),
                Ok(None) => {}
            });
        })
        .detach();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(offer) = self.offer().cloned() else { return };
        let Some((installation, artifact)) = offer.package.clone() else { return };
        let updater = cx.global::<Updater>();
        let (source, work) = (updater.source.clone(), updater.work.clone());
        let data_dir = cx.global::<AppServices>().data_dir.clone();
        let done = Arc::new(AtomicU64::new(0));
        let (stop, cancel) = watch::channel(false);
        let task = cx.global::<DbRuntime>().handle().spawn({
            let (offer, done) = (offer.clone(), done.clone());
            async move {
                let client = update::client().map_err(Stopped::Failed)?;
                let progress = |bytes| done.store(bytes, Ordering::Relaxed);
                let package = update::download(&client, &source, &work, &offer, cancel, progress).await?;
                let version = offer.manifest.version.clone();
                let plan = tokio::task::spawn_blocking(move || {
                    let staged = stage(&work, &installation, &package, &artifact, &version)?;
                    Ok(Plan { installation, version, staged, sha256: artifact.sha256, data_dir })
                });
                plan.await.map_err(|e| Stopped::Failed(e.to_string()))?.map_err(Stopped::Failed)
            }
        });
        self.set(Phase::Downloading(offer.clone(), done, stop), cx);
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or_else(|e| Err(Stopped::Failed(e.to_string())));
            let _ = this.update(cx, |this, cx| {
                this.set(
                    match result {
                        Ok(plan) => Phase::Ready(offer, plan),
                        Err(Stopped::Cancelled) => Phase::Offered(offer),
                        Err(Stopped::Failed(error)) => Phase::Failed(Some(offer), error),
                    },
                    cx,
                )
            });
        })
        .detach();
        // The bar moves by itself, also while the user works elsewhere.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let goes_on = this.update(cx, |this, cx| {
                    let running = matches!(this.phase, Phase::Downloading(..));
                    if running {
                        cx.notify();
                        let _ = this.workspace.update(cx, |_, cx| cx.notify());
                    }
                    running
                });
                if !goes_on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn cancel(&mut self) {
        if let Phase::Downloading(_, _, stop) = &self.phase {
            let _ = stop.send(true);
        }
    }
}

fn percent(offer: &Offer, done: &AtomicU64) -> u64 {
    let size = offer.package.as_ref().map_or(1, |(_, artifact)| artifact.size);
    done.load(Ordering::Relaxed) * 100 / size
}

impl Render for Updates {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let close = |label: &'static str| {
            Button::new("update-close", label).ghost().on_click(|_, window, cx| window.close_dialog(cx))
        };
        let act = |id: &'static str, label: &'static str, run: fn(&mut Self, &mut Context<Self>)| {
            let this = this.clone();
            Button::new(id, label).on_click(move |_, _, cx| this.update(cx, run))
        };
        let page = || Button::new("update-page", "Open Download Page").on_click(|_, _, cx| cx.open_url(DOWNLOAD_PAGE));
        let current = update::current_version();
        let quiet = |text: String| Text::caption(text).tone(Tone::Secondary);

        let mut body = div().flex().flex_col().gap(px(10.0)).w_full();
        let mut buttons: Vec<Button> = Vec::new();
        if let Some(offer) = self.offer() {
            body = body
                .child(Text::title(format!("Thoptera {} is available", offer.manifest.version)))
                .child(quiet(format!(
                    "You have {current}. Published on {}.",
                    offer.manifest.issued.format("%-d %B %Y")
                )))
                .child(
                    div()
                        .id("update-notes")
                        .max_h(px(260.0))
                        .overflow_y_scroll()
                        .p(px(10.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(cx.prism().colors().separator.hsla())
                        .text_size(px(12.0))
                        .child(TextView::markdown("update-notes-text", offer.manifest.notes.clone()).selectable(true)),
                );
        }
        match &self.phase {
            Phase::Idle | Phase::Checking => {
                body = body
                    .child(Text::new("Asking for the newest version…"))
                    .child(Progress::new("update-checking").loading(true).accessibility_label("Checking for updates"));
                buttons.push(close("Close"));
            }
            Phase::Newest => {
                body = body.child(Text::new(format!("Thoptera {current} is the newest version.")));
                buttons.push(close("Close"));
            }
            Phase::Offered(offer) => {
                buttons.push(
                    act("update-skip", "Skip This Version", |this, cx| {
                        let Some(version) = this.offer().map(|offer| offer.manifest.version.to_string()) else {
                            return;
                        };
                        this.set(Phase::Idle, cx);
                        let _ = this.workspace.update(cx, |ws, cx| {
                            ws.update_prefs.skipped = Some(version);
                            ws.persist_session(cx);
                        });
                        cx.defer(close_in_front);
                    })
                    .ghost(),
                );
                buttons.push(close("Later"));
                match &offer.why {
                    Some(why) => {
                        body = body.child(Banner::new(Status::Info, why.clone()));
                        buttons.push(page().primary());
                    }
                    None => buttons.push(act("update-download", "Download", Self::download).primary()),
                }
            }
            Phase::Downloading(offer, done, _) => {
                let size = offer.package.as_ref().map_or(0, |(_, artifact)| artifact.size);
                let bytes = done.load(Ordering::Relaxed);
                let text = if bytes < size {
                    format!("{} of {} MB. You can go on working.", bytes / 1_000_000, size / 1_000_000)
                } else {
                    "Checking the package…".to_string()
                };
                body = body
                    .child(
                        Progress::new("update-progress")
                            .value(percent(offer, done) as f32)
                            .accessibility_label("Download of the update"),
                    )
                    .child(quiet(text));
                buttons.push(act("update-cancel", "Cancel Download", |this, _| this.cancel()).ghost());
                buttons.push(close("Continue in Background"));
            }
            Phase::Ready(..) => {
                body = body.child(quiet(
                    "The package is verified. Thoptera closes, is replaced and opens again with your tabs.".into(),
                ));
                buttons.push(close("Later"));
                let workspace = self.workspace.clone();
                buttons.push(Button::new("update-restart", "Restart to Update").primary().on_click(
                    move |_, window, cx| {
                        window.close_dialog(cx);
                        let _ = workspace.update(cx, |ws, cx| ws.restart_to_update(window, cx));
                    },
                ));
            }
            Phase::Failed(offer, error) => {
                body = body.child(Banner::new(Status::Danger, error.clone()));
                buttons.push(close("Close"));
                buttons.push(page());
                buttons.push(match offer {
                    Some(_) => act("update-again", "Try Again", Self::download).primary(),
                    None => act("update-again", "Try Again", |this, cx| this.check(true, None, cx)).primary(),
                });
            }
        }
        body.child(div().flex().justify_end().gap(px(8.0)).children(buttons))
    }
}

/// Closes the dialog from a place that has no window at hand.
fn close_in_front(cx: &mut gpui_kit::App) {
    if let Some(window) = cx.active_window() {
        let _ = window.update(cx, |_, window, cx| window.close_dialog(cx));
    }
}

impl ThopteraWorkspace {
    /// Looks once a day, and says how the last update went.
    pub(super) fn start_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(updater) = cx.try_global::<Updater>() else { return };
        let (work, automatic) = (updater.work.clone(), updater.automatic);
        work.say_started(&update::current_version());
        cx.spawn_in(window, async move |this, cx| {
            let mut waited = Duration::ZERO;
            while waited < OUTCOME {
                if let Some(outcome) = work.take_outcome() {
                    let _ = in_own_window(&this, cx, |_, window, cx| match outcome.failed {
                        None => {
                            let title = format!("Thoptera was updated to {}", outcome.version);
                            toast(window, cx, Status::Success, title, None);
                        }
                        Some(why) => {
                            let title = format!("The update to {} was not installed", outcome.version);
                            toast(window, cx, Status::Danger, title, Some(why.into()));
                        }
                    });
                    break;
                }
                let step = Duration::from_millis(500);
                cx.background_executor().timer(step).await;
                waited += step;
            }
        })
        .detach();
        if !automatic {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                let alive = this.update(cx, |ws, cx| {
                    if ws.update_prefs.automatic {
                        let skipped = ws.update_prefs.skipped.clone();
                        ws.updates.update(cx, |updates, cx| updates.check(false, skipped, cx));
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(CHECK_AGAIN).await;
            }
        })
        .detach();
    }

    /// *Check for Updates…* A known one is shown as it is.
    pub(super) fn check_for_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.updates.update(cx, |updates, cx| {
            if updates.offer().is_none() {
                updates.check(true, None, cx);
            }
        });
        self.open_updates(window, cx);
    }

    pub(super) fn open_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let updates: Entity<Updates> = self.updates.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            dialog
                .title("Software Update")
                .w(px(520.0))
                .bg(cx.prism().colors().overlay.hsla())
                .rounded(px(cx.prism().tokens().geometry.dialog_radius))
                .close_button(false)
                .child(updates.clone())
        });
    }

    /// Everything that ends when the app closes. The texts of queries are kept.
    pub(super) fn losses(&self, cx: &gpui_kit::App) -> Vec<String> {
        let tabs = self.tabs.iter().filter_map(|tab| Self::pending_work(tab, cx));
        let transfers = self.tabs.iter().filter_map(|tab| match tab {
            DocumentTab::Transfer(transfer) => transfer.read(cx).running.then(|| "Transfer: still running".to_string()),
            _ => None,
        });
        let tasks = self.tracker.tasks().iter().filter(|task| {
            task.status == TaskStatus::Running
                && matches!(task.kind, TaskKind::Transfer | TaskKind::Export | TaskKind::Backup)
        });
        tabs.chain(transfers).chain(tasks.map(|task| format!("{}: still running", task.title))).collect()
    }

    /// Asks about work that would be lost, saves the session and lets the helper take over.
    fn restart_to_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let losses = self.losses(cx);
        if losses.is_empty() {
            return self.leave_for_update(window, cx);
        }
        let this = cx.entity().downgrade();
        let title = "Restart and lose uncommitted work?";
        confirm(window, cx, title, losses.join("\n"), "Restart to Update", true, move |window, cx| {
            let _ = this.update(cx, |ws, cx| ws.leave_for_update(window, cx));
        });
    }

    fn leave_for_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Ready(offer, plan) = &self.updates.read(cx).phase else { return };
        let (offer, plan) = (offer.clone(), plan.clone());
        let Some(work) = cx.try_global::<Updater>().map(|updater| updater.work.clone()) else { return };
        let saved = self.save_session_snapshot(self.session_snapshot(cx), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(saved) = saved {
                saved.await;
            }
            let _ = in_own_window(&this, cx, |ws, window, cx| match hand_over(&work, &plan) {
                Ok(()) => cx.quit(),
                Err(error) => {
                    ws.updates.update(cx, |updates, cx| updates.set(Phase::Failed(Some(offer), error), cx));
                    ws.open_updates(window, cx);
                }
            });
        })
        .detach();
    }
}
