//! The app itself, with its own icons, on a real SQLite file with invented rows.
//!
//! The other captures show prepared screens and load only PRISM's icons. These open the file
//! through the engine. They are the pictures of the README: copy them from
//! `target/prism-visual/shop` to `docs/images`.
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, HeadlessAppContext, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, WindowBounds, WindowOptions,
};
use prism_ui::prelude::*;
use prism_visual::Scene;
use thoptera_desktop::assets::ThopteraAssets;
use thoptera_desktop::commands::OpenAbout;
use thoptera_desktop::workspace::ThopteraWorkspace;

const SCHEMA: &str = include_str!("shop.sql");
const QUERY: &str = "select p.category, count(*) as lines, round(sum(i.quantity * p.price), 2) as total \
    from order_items i join products p on p.id = i.product_id group by p.category order by total desc";

pub struct Screen {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
}

impl Screen {
    fn open(database: &Path, table: Option<&str>, mode: ColorMode) -> Self {
        let (path, table) = (database.to_string_lossy().into_owned(), table.map(str::to_owned));
        Self::show(mode, move |window, cx| ThopteraWorkspace::open_sqlite_path(path, table, window, cx))
    }

    pub fn show(
        mode: ColorMode,
        workspace: impl FnOnce(&mut Window, &mut Context<ThopteraWorkspace>) -> ThopteraWorkspace + 'static,
    ) -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(ThopteraAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        // A scene's settings have solid surfaces: there is no desktop behind this window.
        let settings = Scene::new(VisualLanguage::Professional, mode).with(|s| s.density = Density::Compact).settings;
        cx.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            Prism::init(settings, cx);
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
        Self { cx, window }
    }

    pub fn frame(&mut self) -> Vec<prism_visual::TextFact> {
        // Dialogs and messages move and fade by the test's clock.
        self.cx.advance_clock(Duration::from_millis(20));
        self.cx.run_until_parked();
        prism_components::probe::take_text_facts();
        self.cx.update_window(self.window, |_, window, cx| window.render_frame(cx)).expect("draw");
        prism_components::probe::take_text_facts()
    }

    /// The database answers on its own threads, so this waits in real time.
    pub fn wait_for(&mut self, text: &str) -> Point<Pixels> {
        self.wait_for_at(text, |_| true)
    }

    /// The same text can be in several panes. `place` says which one is meant.
    pub fn wait_for_at(&mut self, text: &str, place: impl Fn(Point<Pixels>) -> bool) -> Point<Pixels> {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let facts = self.frame();
            if let Some(fact) = facts.iter().find(|fact| fact.text.as_ref() == text && place(fact.bounds.center())) {
                return fact.bounds.center();
            }
            if Instant::now() > end {
                let seen: Vec<_> = facts.iter().map(|fact| fact.text.to_string()).collect();
                panic!("{text:?} never appeared. Seen: {seen:?}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn wait_until_gone(&mut self, text: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.frame().iter().any(|fact| fact.text.as_ref() == text) {
            assert!(Instant::now() < end, "{text:?} is still shown");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn input(&mut self, input: PlatformInput) {
        self.cx.update_window(self.window, |_, window, cx| window.dispatch_event(input, cx)).expect("input");
    }

    /// Waits until the button stands still, as someone with a mouse does.
    pub fn click(&mut self, text: &str) {
        let mut position = self.wait_for(text);
        loop {
            for _ in 0..5 {
                self.frame();
            }
            let now = self.wait_for(text);
            if now == position {
                break;
            }
            position = now;
        }
        self.click_at(position);
    }

    pub fn double_click(&mut self, text: &str) {
        let position = self.wait_for(text);
        self.click_at(position);
        self.press_mouse(position, MouseButton::Left, 2);
    }

    pub fn click_at(&mut self, position: Point<Pixels>) {
        self.press_mouse(position, MouseButton::Left, 1);
    }

    pub fn press_mouse(&mut self, position: Point<Pixels>, button: MouseButton, click_count: usize) {
        let modifiers = Modifiers::default();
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

    pub fn type_text(&mut self, text: &str) {
        for character in text.chars() {
            let key =
                Keystroke { key: character.to_string(), key_char: Some(character.to_string()), ..Default::default() };
            self.cx.update_window(self.window, |_, window, cx| window.dispatch_keystroke(key, cx)).expect("type");
        }
        self.frame();
    }

    pub fn press(&mut self, key: &'static str) {
        let key = Keystroke::parse(key).expect("a key");
        self.cx.update_window(self.window, |_, window, cx| window.dispatch_keystroke(key, cx)).expect("press");
        self.frame();
    }

    pub fn run(&mut self, action: impl gpui_kit::Action) {
        self.cx.update_window(self.window, |_, window, cx| window.dispatch_action(Box::new(action), cx)).expect("run");
        self.frame();
    }

    /// The messages in the corner of the window.
    pub fn messages(&mut self) -> usize {
        self.frame();
        self.cx.update_window(self.window, |_, window, cx| window.notifications(cx).len()).expect("messages")
    }

    pub fn save(&mut self, name: &str) {
        // Icons are decoded in the background after the first frame that asks for them.
        for _ in 0..5 {
            self.frame();
            std::thread::sleep(Duration::from_millis(20));
        }
        let image = self.cx.capture_screenshot(self.window).expect("offscreen rendering");
        let folder = Path::new("target/prism-visual/shop");
        std::fs::create_dir_all(folder).expect("create the folder");
        image.save(folder.join(format!("{name}.png"))).expect("save the picture");
    }
}

pub fn capture(folder: &Path) {
    let database = folder.join("outdoor-shop.db");
    let runtime = thoptera_desktop::tasks::DbRuntime::new().expect("runtime");
    runtime.block_on(async {
        let shop = dbx_drivers::db::sqlite::connect_path_create_if_missing(&database.to_string_lossy()).await;
        dbx_drivers::db::sqlite::execute_query(&shop.expect("create the file"), SCHEMA).await.expect("fill the file");
    });

    for (mode, name) in [(ColorMode::Light, "light"), (ColorMode::Dark, "dark")] {
        let mut table = Screen::open(&database, Some("products"), mode);
        table.wait_for("Two-person tent");
        table.save(&format!("table-{name}"));

        table.run(OpenAbout);
        table.wait_for("Database engine: DBX 0.6.85");
        table.save(&format!("about-{name}"));
        table.click("Close");
        table.wait_until_gone("Database engine: DBX 0.6.85");

        table.click("Model");
        table.wait_for("4 tables · 1 view · 3 relationships");
        table.save(&format!("model-{name}"));

        table.click("New Query");
        table.press("cmd-a"); // A new query starts with an example.
        table.type_text(QUERY);
        table.press("escape"); // Closes the suggestions.
        table.click("Format");
        table.click("Run");
        table.wait_for("Result (7)");
        table.save(&format!("query-{name}"));
    }
}
