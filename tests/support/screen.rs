//! The whole app in a window that is not on any display, operated like a person does: with keys,
//! a mouse and what can be read on the screen.
//!
//! Events go through GPUI's own dispatch: hit testing, focus, key bindings and text input are the
//! real ones. The operating system is not involved, so its input methods, clipboard, menus and
//! dialogs are not tested here.
#![allow(dead_code)] // Two test programs use this file, each a part of it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, BackgroundExecutor, HeadlessAppContext, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    Pixels, PlatformInput, Point, Role, ScrollDelta, ScrollEvent, WindowBounds, WindowOptions, point,
};
use prism_ui::prelude::*;
use prism_visual::{Scene, TextFact};
use thoptera_desktop::assets::ThopteraAssets;
use thoptera_desktop::commands::register_keybindings;
use thoptera_desktop::platform::files::FileAnswers;
use thoptera_desktop::workspace::ThopteraWorkspace;

/// Longer than anything takes, on a computer of the CI too. Nothing waits this long unless it fails.
fn patience() -> Duration {
    Duration::from_secs(if std::env::var_os("CI").is_some() { 30 } else { 5 })
}

/// What is known about a run when it fails.
#[derive(Default)]
pub struct Trace {
    /// Everything that was done, in order.
    pub events: Vec<String>,
    pub expected: Option<String>,
    pub actual: Option<String>,
    /// The picture of a failure.
    pub picture: Option<PathBuf>,
    /// How long things took, in milliseconds, and how much memory was in use, in megabytes.
    pub measured: BTreeMap<String, Vec<f64>>,
}

thread_local! {
    pub static TRACE: RefCell<Trace> = RefCell::default();
}

pub fn note(event: impl Into<String>) {
    TRACE.with_borrow_mut(|trace| trace.events.push(event.into()));
}

pub fn measure(what: &str, value: f64) {
    TRACE.with_borrow_mut(|trace| trace.measured.entry(what.into()).or_default().push(value));
}

/// How long `act` takes until it is done and drawn.
pub fn timed<T>(what: &str, act: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let done = act();
    measure(&format!("{what}, ms"), start.elapsed().as_secs_f64() * 1000.);
    done
}

/// The memory of this process that is in use, as the system counts it.
/// Returns the megabytes, where the system can be asked.
pub fn measure_memory(what: &str) -> Option<f64> {
    cfg!(unix).then(|| {
        let process = std::process::id().to_string();
        let output = std::process::Command::new("ps").args(["-o", "rss=", "-p", &process]).output().expect("ps");
        let kilobytes: f64 = String::from_utf8_lossy(&output.stdout).trim().parse().expect("a number");
        measure(&format!("{what}, MB"), kilobytes / 1024.);
        kilobytes / 1024.
    })
}

/// `assert_eq!` that puts both sides into the report.
#[track_caller]
pub fn expect<T: PartialEq<U> + std::fmt::Debug, U: std::fmt::Debug>(what: &str, actual: T, expected: U) {
    if actual != expected {
        fail(what, &format!("{expected:?}"), &format!("{actual:?}"));
    }
}

#[track_caller]
pub fn fail(what: &str, expected: &str, actual: &str) -> ! {
    TRACE.with_borrow_mut(|trace| {
        trace.expected = Some(expected.into());
        trace.actual = Some(actual.into());
    });
    panic!("{what}\n  expected: {expected}\n  actual:   {actual}");
}

thread_local! {
    static APP: RefCell<Option<BackgroundExecutor>> = const { RefCell::new(None) };
}

/// Asks somebody else, such as the database, until the answer is right. The app goes on meanwhile:
/// what it does there can take several steps, and each of them needs this thread.
#[track_caller]
pub fn wait_for_answer(question: &str, answer: &str, ask: impl Fn() -> String) {
    let end = Instant::now() + 2 * patience();
    loop {
        let now = ask();
        if now == answer {
            return;
        }
        if Instant::now() > end {
            fail(question, answer, &now);
        }
        if let Some(app) = APP.with_borrow(Clone::clone) {
            app.run_until_parked();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The key that belongs to the main shortcuts: Command on macOS, Control elsewhere.
pub const MAIN: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

pub struct Screen {
    cx: HeadlessAppContext,
    /// The window that has the keyboard, with the ones under it before it.
    windows: Vec<AnyWindowHandle>,
    /// Where a picture goes when the scenario fails.
    pictures: Option<PathBuf>,
}

type Open = Box<dyn FnOnce(&mut Window, &mut Context<ThopteraWorkspace>) -> ThopteraWorkspace>;

impl Screen {
    /// The app as it starts, with the profile of this process.
    pub fn start() -> Self {
        note("start the app");
        Self::show(ColorMode::Light, ThopteraWorkspace::new)
    }

    pub fn show(
        mode: ColorMode,
        workspace: impl FnOnce(&mut Window, &mut Context<ThopteraWorkspace>) -> ThopteraWorkspace + 'static,
    ) -> Self {
        Self::show_boxed(mode, Box::new(workspace))
    }

    fn show_boxed(mode: ColorMode, workspace: Open) -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(ThopteraAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        // A scene's settings have solid surfaces: there is no desktop behind this window.
        let settings = Scene::new(VisualLanguage::Professional, mode).with(|s| s.density = Density::Compact).settings;
        cx.allow_parking();
        APP.set(Some(cx.background_executor.clone()));
        cx.update(|cx| {
            gpui_kit::init(cx);
            Prism::init(settings, cx);
            register_keybindings(cx);
        });
        let opening = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds {
                    origin: Default::default(),
                    size: size(px(1440.), px(900.)),
                })),
                focus: false,
                show: false,
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| workspace(window, cx)))
        });
        cx.run_until_parked();
        let window = futures::executor::block_on(opening).expect("open the window").0;
        cx.simulate_window_scale_factor_change(window, 2.0);
        let pictures = std::env::var_os("THOPTERA_BEHAVIOR_REPORTS").map(PathBuf::from);
        Self { cx, windows: vec![window], pictures }
    }

    fn window(&self) -> AnyWindowHandle {
        *self.windows.last().expect("a window")
    }

    /// A system gives the keyboard to a window that opens, and back when it closes.
    fn follow_windows(&mut self) {
        let open = self.cx.update(|cx| cx.windows());
        self.windows.retain(|window| open.contains(window));
        for window in open {
            if !self.windows.contains(&window) {
                note("a window opens");
                self.cx.simulate_window_scale_factor_change(window, 2.0);
                self.windows.push(window);
            }
        }
    }

    /// Goes on in the first window, as a click on it does. The others stay open.
    pub fn back_to_the_main_window(&mut self) {
        note("go to the main window");
        self.windows.rotate_left(1);
        self.settle();
    }

    fn update<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.cx.update_window(self.window(), |_, window, cx| f(window, cx)).expect("the window is open")
    }

    /// Does something `times` times and demands that it does not leave something behind each time.
    /// What is on the screen now was made since, too, but that is there once. GPUI counts what is
    /// held only when it was built with `GPUI_LEAK_DETECTION=1`; otherwise the report says so.
    pub fn gives_back(&mut self, times: usize, act: impl FnOnce(&mut Self)) {
        self.settle();
        let before = self.cx.update(|cx| cx.leak_detector_snapshot());
        act(self);
        self.settle();
        let counted = option_env!("GPUI_LEAK_DETECTION").is_some_and(|value| !value.is_empty());
        measure("what is still held was counted (1) or not (0)", f64::from(u8::from(counted)));
        let held = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.cx.update(|cx| cx.assert_no_new_leaks(&before));
        }));
        let Err(told) = held else { return };
        let told = told.downcast_ref::<String>().expect("GPUI tells what is held");
        let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
        for line in told.lines().filter_map(|line| line.strip_prefix("Leaked handle for entity ")) {
            *kinds.entry(line.split(" (").next().unwrap_or(line)).or_default() += 1;
        }
        for (kind, count) in &kinds {
            measure(&format!("still held: {kind}"), *count as f64);
        }
        assert!(!kinds.is_empty() && kinds.values().all(|count| *count < times), "held after each time: {kinds:?}");
    }

    pub fn frame(&mut self) -> Vec<TextFact> {
        // Dialogs and messages move and fade by the test's clock.
        self.cx.advance_clock(Duration::from_millis(20));
        self.cx.run_until_parked();
        self.follow_windows();
        prism_components::probe::take_text_facts();
        self.update(|window, cx| {
            // A view that is drawn again from memory would not tell its texts.
            window.refresh();
            window.render_frame(cx);
        });
        prism_components::probe::take_text_facts()
    }

    /// Lets everything that waits for time or for a frame happen.
    pub fn settle(&mut self) {
        for _ in 0..5 {
            self.frame();
        }
    }

    // What can be seen.

    /// The database answers on its own threads, so this looks again until `ready` finds something.
    #[track_caller]
    pub fn until<T>(&mut self, what: &str, mut ready: impl FnMut(&mut Self) -> Option<T>) -> T {
        let end = Instant::now() + patience();
        loop {
            if let Some(found) = ready(self) {
                return found;
            }
            if Instant::now() > end {
                let seen = self.texts().join(" | ");
                fail(&format!("waited in vain: {what}"), what, &format!("on the screen: {seen}"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn texts(&mut self) -> Vec<String> {
        self.frame().iter().map(|fact| fact.text.to_string()).collect()
    }

    /// What is written in a part of the screen, line by line.
    pub fn texts_at(&mut self, place: impl Fn(Point<Pixels>) -> bool) -> Vec<String> {
        let mut facts: Vec<_> = self.frame().into_iter().filter(|fact| place(fact.bounds.center())).collect();
        facts.sort_by_key(|fact| (f32::from(fact.bounds.center().y) as i32, f32::from(fact.bounds.left()) as i32));
        facts.into_iter().map(|fact| fact.text.to_string()).collect()
    }

    pub fn count_at(&mut self, text: &str, place: impl Fn(Point<Pixels>) -> bool) -> usize {
        self.texts_at(place).iter().filter(|seen| *seen == text).count()
    }

    pub fn sees(&mut self, text: &str) -> bool {
        self.frame().iter().any(|fact| fact.text.as_ref() == text)
    }

    /// Whether the tab in front belongs to this connection. The strip at the bottom says it everywhere,
    /// the title only on macOS: elsewhere the system draws it, and a test window has no system.
    pub fn is_in(&mut self, connection: &str, database: &str) -> bool {
        let strip = self.texts_at(|at| at.y > px(870.));
        let title = format!("Thoptera — {connection} ({database})");
        strip.windows(2).any(|pair| pair[0] == connection && pair[1] == database)
            && (cfg!(not(target_os = "macos")) || self.sees(&title))
    }

    #[track_caller]
    pub fn wait_for(&mut self, text: &str) -> Point<Pixels> {
        self.wait_for_at(text, |_| true)
    }

    /// The same text can be in several panes. `place` says which one is meant.
    #[track_caller]
    pub fn wait_for_at(&mut self, text: &str, place: impl Fn(Point<Pixels>) -> bool) -> Point<Pixels> {
        self.until(&format!("the text {text:?}"), |screen| {
            let facts = screen.frame();
            facts.iter().find(|f| f.text.as_ref() == text && place(f.bounds.center())).map(|f| f.bounds.center())
        })
    }

    #[track_caller]
    pub fn wait_for_part(&mut self, part: &str) -> String {
        self.until(&format!("a text with {part:?}"), |screen| screen.texts().into_iter().find(|t| t.contains(part)))
    }

    #[track_caller]
    pub fn wait_until_gone(&mut self, text: &str) {
        self.until(&format!("{text:?} to go away"), |screen| (!screen.sees(text)).then_some(()));
        // What is left of a dialog that closes takes clicks for a moment longer.
        for _ in 0..3 {
            self.settle();
        }
    }

    /// What a screen reader can reach.
    pub fn elements(&mut self) -> Vec<ElementSnapshot> {
        self.frame();
        self.update(|window, _| window.elements())
    }

    #[track_caller]
    pub fn wait_for_control(&mut self, role: Role, label: &str) -> ElementSnapshot {
        self.until(&format!("the {role:?} {label:?}"), |screen| {
            let mut elements = screen.elements().into_iter();
            elements.find(|e| e.visible() && e.role() == Some(role) && e.label().unwrap_or_default() == label)
        })
    }

    /// The messages in the corner of the window.
    pub fn messages(&mut self) -> usize {
        self.frame();
        self.update(|window, cx| window.notifications(cx).len())
    }

    /// A message in the corner that has `part` in its title or text.
    #[track_caller]
    pub fn wait_for_message(&mut self, part: &str) -> String {
        self.until(&format!("a message with {part:?}"), |screen| {
            let messages = screen.elements().into_iter().filter(|e| e.role() == Some(Role::Alert));
            messages.filter_map(|e| e.label().map(str::to_owned)).find(|text| text.contains(part))
        })
    }

    /// The messages leave by themselves, by the test's clock.
    #[track_caller]
    pub fn wait_for_no_messages(&mut self) {
        self.until("the messages to leave", |screen| {
            screen.cx.advance_clock(Duration::from_secs(1));
            (screen.messages() == 0).then_some(())
        });
    }

    pub fn clipboard(&mut self) -> Option<String> {
        self.cx.update(|cx| cx.read_from_clipboard()).and_then(|item| item.text())
    }

    pub fn put_on_clipboard(&mut self, text: &str) {
        let item = gpui_kit::ClipboardItem::new_string(text.into());
        self.cx.update(|cx| cx.write_to_clipboard(item));
    }

    // What can be done.

    fn input(&mut self, input: PlatformInput) {
        self.update(|window, cx| window.dispatch_event(input, cx));
    }

    /// Where a text is once it stands still, as someone with a mouse waits for it. That takes at
    /// least a fifth of a second of the test's clock: until then a dialog that fades away can lie
    /// over what comes next, and nobody clicks faster.
    #[track_caller]
    pub fn still(&mut self, text: &str, place: impl Fn(Point<Pixels>) -> bool) -> Point<Pixels> {
        let mut position = self.wait_for_at(text, &place);
        self.settle();
        loop {
            self.settle();
            let now = self.wait_for_at(text, &place);
            if now == position {
                return now;
            }
            position = now;
        }
    }

    #[track_caller]
    pub fn click(&mut self, text: &str) {
        self.click_where(text, |_| true);
    }

    #[track_caller]
    pub fn click_where(&mut self, text: &str, place: impl Fn(Point<Pixels>) -> bool) {
        note(format!("click {text:?}"));
        let position = self.still(text, place);
        self.press_mouse(position, MouseButton::Left, 1);
    }

    #[track_caller]
    pub fn double_click(&mut self, text: &str) {
        note(format!("double-click {text:?}"));
        let position = self.still(text, |_| true);
        self.double_click_at(position);
    }

    pub fn double_click_at(&mut self, position: Point<Pixels>) {
        self.press_mouse(position, MouseButton::Left, 1);
        self.press_mouse(position, MouseButton::Left, 2);
    }

    #[track_caller]
    pub fn right_click(&mut self, text: &str) {
        note(format!("right-click {text:?}"));
        let position = self.still(text, |_| true);
        self.press_mouse(position, MouseButton::Right, 1);
    }

    /// Clicks something that has a name for screen readers but no text.
    #[track_caller]
    pub fn click_control(&mut self, role: Role, label: &str) {
        note(format!("click the {role:?} {label:?}"));
        self.settle();
        let position = self.wait_for_control(role, label).bounds().center();
        self.press_mouse(position, MouseButton::Left, 1);
    }

    /// Writes into the field beside a label, over what is there.
    #[track_caller]
    pub fn fill(&mut self, label: &str, value: &str) {
        let at = self.still(label, |_| true);
        let field = self.until(&format!("the field of {label:?}"), |screen| {
            let fields = screen.elements().into_iter().filter(|e| {
                let bounds = e.bounds();
                let text = matches!(e.role(), Some(Role::TextInput | Role::MultilineTextInput | Role::PasswordInput));
                text && e.visible() && bounds.top() < at.y && at.y < bounds.bottom() && bounds.right() > at.x
            });
            fields.min_by(|a, b| a.bounds().left().partial_cmp(&b.bounds().left()).expect("a number"))
        });
        note(format!("write {value:?} beside {label:?}"));
        self.press_mouse(field.bounds().center(), MouseButton::Left, 1);
        self.replace_text(value);
    }

    /// Chooses from an open menu.
    #[track_caller]
    pub fn choose(&mut self, item: &str) {
        note(format!("choose {item:?} from the menu"));
        self.settle();
        let position = self.wait_for_control(Role::MenuItem, item).bounds().center();
        self.press_mouse(position, MouseButton::Left, 1);
    }

    pub fn click_at(&mut self, position: Point<Pixels>) {
        note(format!("click at {position:?}"));
        self.press_mouse(position, MouseButton::Left, 1);
    }

    pub fn press_mouse(&mut self, position: Point<Pixels>, button: MouseButton, click_count: usize) {
        let modifiers = Modifiers::default();
        self.update(|window, cx| window.pointer_move(position, None, cx));
        self.input(PlatformInput::MouseDown(MouseDownEvent {
            button,
            position,
            modifiers,
            click_count,
            first_mouse: false,
        }));
        self.input(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count }));
        self.frame();
    }

    pub fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        note(format!("drag from {from:?} to {to:?}"));
        self.update(|window, cx| window.pointer_down(from, MouseButton::Left, cx));
        for step in 1..=4 {
            let at = from + (to - from) * (step as f32 / 4.);
            self.update(|window, cx| window.pointer_move(at, Some(MouseButton::Left), cx));
        }
        self.update(|window, cx| window.pointer_up(to, MouseButton::Left, cx));
        self.frame();
    }

    pub fn scroll(&mut self, position: Point<Pixels>, lines: f32) {
        note(format!("scroll {lines} lines"));
        self.update(|window, cx| window.pointer_move(position, None, cx));
        let delta = ScrollDelta::Lines(point(0., lines));
        self.input(PlatformInput::Scroll(ScrollEvent { position, delta, ..Default::default() }));
        self.frame();
    }

    pub fn resize(&mut self, width: f32, height: f32) {
        note(format!("resize the window to {width} x {height}"));
        self.update(|window, _| window.resize(size(px(width), px(height))));
        // The test's window tells its new size only when its display changes.
        for scale in [1.0, 2.0] {
            self.cx.simulate_window_scale_factor_change(self.window(), scale);
        }
        self.settle();
    }

    /// One key after the other, with a frame and the app's own work between them.
    pub fn type_text(&mut self, text: &str) {
        note(format!("type {text:?}"));
        for character in text.chars() {
            self.key(character);
            self.cx.run_until_parked();
        }
        self.frame();
    }

    /// Keys that come faster than the app's own work.
    pub fn type_fast(&mut self, text: &str) {
        note(format!("type fast {text:?}"));
        for character in text.chars() {
            self.key(character);
        }
        self.frame();
    }

    fn key(&mut self, character: char) {
        if character == '\n' {
            self.update(|window, cx| window.press("enter", cx));
        } else {
            self.update(|window, cx| gpui_kit::test::TestWindowExt::input(window, &character.to_string(), cx));
        }
    }

    /// A key or a shortcut. `main-` is Command on macOS and Control elsewhere.
    pub fn press(&mut self, key: &str) {
        note(format!("press {key}"));
        let key = key.replace("main-", &format!("{MAIN}-"));
        self.update(|window, cx| window.press(&key, cx));
        self.frame();
    }

    /// Replaces everything in the field that has the keyboard.
    pub fn replace_text(&mut self, text: &str) {
        self.press("main-a");
        if text.is_empty() {
            self.press("backspace");
        }
        self.type_text(text);
    }

    pub fn run(&mut self, action: impl gpui_kit::Action) {
        note(format!("choose {} in the menu bar", action.name()));
        self.update(|window, cx| window.dispatch_action(Box::new(action), cx));
        self.frame();
    }

    // Pictures.

    /// What the next dialog of the system for files answers. `None` closes it.
    pub fn answer_dialog(&mut self, answer: Option<&std::path::Path>) {
        note(format!("the file dialog will answer {answer:?}"));
        let answer = answer.map(PathBuf::from);
        self.cx.update(|cx| cx.default_global::<FileAnswers>().0.push_back(answer));
    }

    pub fn save(&mut self, file: &std::path::Path) -> bool {
        // Icons are decoded in the background after the first frame that asks for them.
        for _ in 0..5 {
            self.frame();
            std::thread::sleep(Duration::from_millis(20));
        }
        let Ok(image) = self.cx.capture_screenshot(self.window()) else { return false };
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("create the folder");
        image.save(file).expect("save the picture");
        true
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let Some(folder) = self.pictures.take() else { return };
        let file = folder.join("failure.png");
        // A second panic here would end the process without a report.
        let saved = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.save(&file)));
        if matches!(saved, Ok(true)) {
            TRACE.with_borrow_mut(|trace| trace.picture = Some(file));
        }
    }
}
