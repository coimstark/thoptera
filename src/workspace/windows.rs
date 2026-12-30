use std::rc::Rc;

use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement as _,
    ParentElement as _, Render, Stateful, Styled as _, Subscription, WeakEntity, Window, div, size,
};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::app::{AppServices, completed, is_sealed};
use crate::commands::{
    CheckForUpdates, CloseTab, DismissModal, NewConnection, OpenAbout, OpenConnectionCenter, OpenPlugins, OpenSettings,
};
use crate::components::open_about;
use crate::components::toast;
use crate::features::connections::{
    ConnectionCenterCallbacks, ConnectionEditorState, render_connection_center, render_connection_editor,
};
use crate::features::plugins::render_plugins_view;
use crate::platform::secondary_window_options;
use crate::tasks::DbRuntime;

use super::ThopteraWorkspace;

fn bind_secondary_window_actions(
    root: Stateful<Div>,
    workspace: WeakEntity<ThopteraWorkspace>,
    body: AnyElement,
) -> AnyElement {
    let ws_settings = workspace.clone();
    let ws_conns = workspace.clone();
    let ws_new_conn = workspace.clone();
    let ws_plugins = workspace.clone();
    root.on_action(|_: &DismissModal, window, _| window.remove_window())
        .on_action(|_: &CloseTab, window, _| window.remove_window())
        .on_action(move |_: &OpenSettings, _, cx| {
            let _ = ws_settings.update(cx, |ws, cx| ws.open_settings_surface(cx));
        })
        .on_action(move |_: &OpenConnectionCenter, _, cx| {
            let _ = ws_conns.update(cx, |ws, cx| ws.open_connections_surface(cx));
        })
        .on_action(move |_: &NewConnection, _, cx| {
            let cfg = crate::app::default_connection_config(DatabaseType::Postgres, "New Connection");
            let _ = ws_new_conn.update(cx, |ws, cx| ws.open_connection_editor_window(cfg, true, cx));
        })
        .on_action(move |_: &OpenPlugins, window, cx| {
            let _ = ws_plugins.update(cx, |ws, cx| ws.open_plugins_surface(window, cx));
        })
        .on_action({
            let workspace = workspace.clone();
            move |_: &CheckForUpdates, window, cx| {
                run_in_main_window(&workspace, window, cx, |ws, window, cx| ws.check_for_updates(window, cx))
            }
        })
        .on_action(move |_: &OpenAbout, window, cx| {
            run_in_main_window(&workspace, window, cx, |_, window, cx| open_about(window, cx))
        })
        .child(body)
        .into_any_element()
}

#[derive(Default)]
pub struct SecondaryWindows {
    pub preferences: Option<AnyWindowHandle>,
    pub connections: Option<AnyWindowHandle>,
    pub connection_editor: Option<AnyWindowHandle>,
    pub plugins: Option<AnyWindowHandle>,
}

fn focus_if_open(slot: &mut Option<AnyWindowHandle>, cx: &mut App) -> bool {
    let Some(handle) = *slot else {
        return false;
    };
    if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
        true
    } else {
        *slot = None;
        false
    }
}

fn run_in_main_window(
    ws_weak: &WeakEntity<ThopteraWorkspace>,
    fallback_window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&mut ThopteraWorkspace, &mut Window, &mut Context<ThopteraWorkspace>) + 'static,
) {
    let Some(ws_ent) = ws_weak.upgrade() else {
        return;
    };
    let mut f_opt = Some(f);
    let main_opt = ws_ent.read(cx).main_window.filter(|h| *h != fallback_window.window_handle());
    if let Some(main_win) = main_opt {
        let res = main_win.update(cx, |_, main_w, cx| {
            if let Some(func) = f_opt.take() {
                ws_ent.update(cx, |ws, cx| func(ws, main_w, cx));
            }
        });
        if res.is_ok() || f_opt.is_none() {
            return;
        }
    }
    if let Some(func) = f_opt.take() {
        let _ = ws_weak.update(cx, |ws, cx| func(ws, fallback_window, cx));
    }
}

pub struct PreferencesWindowView {
    workspace: WeakEntity<ThopteraWorkspace>,
    focus_handle: FocusHandle,
    _sub: Option<Subscription>,
}

impl PreferencesWindowView {
    pub fn new(workspace: WeakEntity<ThopteraWorkspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let _sub = workspace.upgrade().map(|ent| cx.observe(&ent, |_, _, cx| cx.notify()));
        Self { workspace, focus_handle, _sub }
    }
}

impl Focusable for PreferencesWindowView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PreferencesWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        prism_ui::sync_window(window, cx);
        let Some(ws_ent) = self.workspace.upgrade() else {
            return div().size_full().into_any_element();
        };
        let body = ws_ent.update(cx, |ws, cx| ws.render_settings_surface(cx));
        let root = div().id("thoptera-preferences-root").size_full().track_focus(&self.focus_handle);
        bind_secondary_window_actions(root, self.workspace.clone(), body)
    }
}

pub struct ConnectionManagerWindowView {
    workspace: WeakEntity<ThopteraWorkspace>,
    focus_handle: FocusHandle,
    _sub: Option<Subscription>,
}

impl ConnectionManagerWindowView {
    pub fn new(workspace: WeakEntity<ThopteraWorkspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let _sub = workspace.upgrade().map(|ent| cx.observe(&ent, |_, _, cx| cx.notify()));
        Self { workspace, focus_handle, _sub }
    }
}

impl Focusable for ConnectionManagerWindowView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ConnectionManagerWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        prism_ui::sync_window(window, cx);
        let Some(ws_ent) = self.workspace.upgrade() else {
            return div().size_full().into_any_element();
        };
        let ws_weak = self.workspace.clone();
        let cb = ConnectionCenterCallbacks {
            on_connect: Rc::new({
                let ws_weak = ws_weak.clone();
                move |cfg, window, cx| {
                    let main_opt = ws_weak.upgrade().and_then(|e| e.read(cx).main_window);
                    window.remove_window();
                    if let Some(main_win) = main_opt {
                        let _ = main_win.update(cx, |_, mw, cx| {
                            mw.activate_window();
                            let _ = ws_weak.update(cx, |ws, cx| ws.connect_and_open(cfg, mw, cx));
                        });
                    }
                }
            }),
            on_test: Rc::new({
                let ws_weak = ws_weak.clone();
                move |cfg, window, cx| {
                    let _ = ws_weak.update(cx, |ws, cx| ws.test_connection_cfg(cfg, window, cx));
                }
            }),
            on_save: Rc::new({
                let ws_weak = ws_weak.clone();
                move |cfg, window, cx| {
                    run_in_main_window(&ws_weak, window, cx, move |ws, mw, cx| ws.save_connection_cfg(cfg, mw, cx));
                }
            }),
            on_delete: Rc::new({
                let ws_weak = ws_weak.clone();
                move |id, window, cx| {
                    run_in_main_window(&ws_weak, window, cx, move |ws, mw, cx| ws.delete_connection_id(id, mw, cx));
                }
            }),
            on_toggle_favorite: Rc::new({
                let ws_weak = ws_weak.clone();
                move |id, _, cx| {
                    let _ = ws_weak.update(cx, |ws, cx| {
                        if !ws.favorites.remove(&id) {
                            ws.favorites.insert(id);
                        }
                        ws.persist_session(cx);
                        cx.notify();
                    });
                }
            }),
            on_duplicate: Rc::new({
                let ws_weak = ws_weak.clone();
                move |mut cfg, window, cx| {
                    cfg.id = Uuid::new_v4().to_string();
                    cfg.name = format!("{} Copy", cfg.name);
                    run_in_main_window(&ws_weak, window, cx, move |ws, mw, cx| ws.save_connection_cfg(cfg, mw, cx));
                }
            }),
            on_back_to_workspace: Rc::new(|window, _| window.remove_window()),
            on_open_plugins: Rc::new({
                let ws_weak = ws_weak.clone();
                move |_, cx| {
                    let _ = ws_weak.update(cx, |ws, cx| ws.open_plugins_window(cx));
                }
            }),
            on_open_settings: Rc::new({
                let ws_weak = ws_weak.clone();
                move |_, cx| {
                    let _ = ws_weak.update(cx, |ws, cx| ws.open_settings_window(cx));
                }
            }),
            on_open_editor: Some(Rc::new({
                let ws_weak = ws_weak.clone();
                move |cfg, is_new, _, cx| {
                    let _ = ws_weak.update(cx, |ws, cx| ws.open_connection_editor_window(cfg, is_new, cx));
                }
            })),
            has_workspace_tabs: true,
        };

        let (cc, connections, groups, connected_ids, favorites, recents) = {
            let ws = ws_ent.read(cx);
            (
                ws.connection_center.clone(),
                ws.connections.clone(),
                ws.groups.clone(),
                ws.connected_ids.clone(),
                ws.favorites.clone(),
                ws.recents.clone(),
            )
        };
        let body =
            render_connection_center(&cc, &connections, &groups, &connected_ids, &favorites, &recents, cb, window, cx);

        let root = div().id("thoptera-connection-manager-root").size_full().track_focus(&self.focus_handle);
        bind_secondary_window_actions(root, self.workspace.clone(), body)
    }
}

pub struct ConnectionEditorWindowView {
    workspace: WeakEntity<ThopteraWorkspace>,
    editor: Entity<ConnectionEditorState>,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl ConnectionEditorWindowView {
    pub fn new(
        workspace: WeakEntity<ThopteraWorkspace>,
        cfg: &ConnectionConfig,
        is_new: bool,
        choose_type: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let editor = ConnectionEditorState::from_config(cfg, is_new, window, cx);
        if is_new && !choose_type {
            editor.update(cx, |ed, cx| ed.open_form(cfg.db_type, window, cx));
        }
        let mut _subs = vec![cx.observe(&editor, |_, _, cx| cx.notify())];
        if let Some(ws) = workspace.upgrade() {
            _subs.push(cx.observe(&ws, |_, _, cx| cx.notify()));
            ws.update(cx, |w, _| {
                w.standalone_editor = Some(editor.clone());
            });
        }
        Self { workspace, editor, focus_handle, _subs }
    }
}

impl Focusable for ConnectionEditorWindowView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ConnectionEditorWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        prism_ui::sync_window(window, cx);
        let Some(ws_ent) = self.workspace.upgrade() else {
            return div().size_full().into_any_element();
        };
        let ws_weak = self.workspace.clone();
        let cb = ConnectionCenterCallbacks {
            on_connect: Rc::new({
                let ws_weak = ws_weak.clone();
                move |cfg, window, cx| {
                    let main_opt = ws_weak.upgrade().and_then(|e| e.read(cx).main_window);
                    window.remove_window();
                    if let Some(main_win) = main_opt {
                        let _ = main_win.update(cx, |_, mw, cx| {
                            mw.activate_window();
                            let _ = ws_weak.update(cx, |ws, cx| ws.connect_and_open(cfg, mw, cx));
                        });
                    }
                }
            }),
            on_test: Rc::new({
                let ws_weak = ws_weak.clone();
                move |cfg, window, cx| {
                    let _ = ws_weak.update(cx, |ws, cx| ws.test_connection_cfg(cfg, window, cx));
                }
            }),
            on_save: Rc::new({
                let ws_weak = ws_weak.clone();
                move |cfg, window, cx| {
                    let id = cfg.id.clone();
                    run_in_main_window(&ws_weak, window, cx, move |ws, mw, cx| {
                        ws.connection_center.update(cx, |cc, cx| {
                            cc.selected_id = Some(id);
                            cx.notify();
                        });
                        ws.save_connection_cfg(cfg, mw, cx);
                    });
                }
            }),
            on_delete: Rc::new(|_, _, _| {}),
            on_toggle_favorite: Rc::new(|_, _, _| {}),
            on_duplicate: Rc::new(|_, _, _| {}),
            on_back_to_workspace: Rc::new(|window, _| window.remove_window()),
            on_open_plugins: Rc::new(|_, _| {}),
            on_open_settings: Rc::new(|_, _| {}),
            on_open_editor: None,
            has_workspace_tabs: true,
        };

        let connections = ws_ent.read(cx).connections.clone();
        let body = render_connection_editor(None, &self.editor, &connections, cb, window, cx);
        let root = div().id("thoptera-connection-editor-root").size_full().track_focus(&self.focus_handle);
        bind_secondary_window_actions(root, self.workspace.clone(), body)
    }
}

pub struct PluginsWindowView {
    workspace: WeakEntity<ThopteraWorkspace>,
    focus_handle: FocusHandle,
    _sub: Option<Subscription>,
}

impl PluginsWindowView {
    pub fn new(workspace: WeakEntity<ThopteraWorkspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let _sub = workspace.upgrade().map(|ent| {
            let sub = cx.observe(&ent, |_, _, cx| cx.notify());
            ent.update(cx, |ws, cx| {
                let pl = ws.plugins.clone();
                ws.refresh_installed_plugins(&pl, window, cx);
            });
            sub
        });
        Self { workspace, focus_handle, _sub }
    }
}

impl Focusable for PluginsWindowView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PluginsWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        prism_ui::sync_window(window, cx);
        let Some(ws_ent) = self.workspace.upgrade() else {
            return div().size_full().into_any_element();
        };
        let body = ws_ent.update(cx, |ws, cx| {
            let mut cb = ws.build_plugins_callbacks(&ws.plugins, cx);
            cb.on_close = Rc::new(|window, _| window.remove_window());
            render_plugins_view(&ws.plugins, cb, window, cx)
        });
        let root = div().id("thoptera-plugins-root").size_full().track_focus(&self.focus_handle);
        bind_secondary_window_actions(root, self.workspace.clone(), body)
    }
}

impl ThopteraWorkspace {
    pub fn open_settings_window(&mut self, cx: &mut Context<Self>) {
        if focus_if_open(&mut self.secondary_windows.preferences, cx) {
            return;
        }
        let ws_weak = cx.entity().downgrade();
        let options = secondary_window_options("Preferences", size(660., 490.), size(580., 420.), false, cx);
        let ws_slot = ws_weak.clone();
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.observe_window_appearance(|window, cx| Prism::sync_system(window, cx)).detach();
            Prism::sync_system(window, cx);
            let handle = window.window_handle();
            let _ = ws_slot.update(cx, |ws, _| {
                ws.secondary_windows.preferences = Some(handle);
            });
            let view = cx.new(|cx| PreferencesWindowView::new(ws_weak, window, cx));
            view.update(cx, |_, cx| {
                cx.observe_window_activation(window, |_, window, cx| Prism::sync_system(window, cx)).detach();
            });
            view
        })
        .detach_and_log_err(cx);
    }

    pub fn open_connections_window(&mut self, cx: &mut Context<Self>) {
        if focus_if_open(&mut self.secondary_windows.connections, cx) {
            return;
        }
        let ws_weak = cx.entity().downgrade();
        let options = secondary_window_options("Connection Manager", size(780., 520.), size(640., 440.), true, cx);
        let ws_slot = ws_weak.clone();
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.observe_window_appearance(|window, cx| Prism::sync_system(window, cx)).detach();
            Prism::sync_system(window, cx);
            let handle = window.window_handle();
            let _ = ws_slot.update(cx, |ws, _| {
                ws.secondary_windows.connections = Some(handle);
            });
            let view = cx.new(|cx| ConnectionManagerWindowView::new(ws_weak, window, cx));
            view.update(cx, |_, cx| {
                cx.observe_window_activation(window, |_, window, cx| Prism::sync_system(window, cx)).detach();
            });
            view
        })
        .detach_and_log_err(cx);
    }

    pub fn open_connection_editor_window(&mut self, cfg: ConnectionConfig, is_new: bool, cx: &mut Context<Self>) {
        self.show_connection_editor(cfg, is_new, is_new, cx);
    }

    /// The form of an engine that was already chosen, without asking for it again.
    pub fn open_new_connection_form(&mut self, db_type: DatabaseType, cx: &mut Context<Self>) {
        self.show_connection_editor(crate::app::default_connection_config(db_type, ""), true, false, cx);
    }

    fn show_connection_editor(
        &mut self,
        cfg: ConnectionConfig,
        is_new: bool,
        choose_type: bool,
        cx: &mut Context<Self>,
    ) {
        // The form edits the saved secrets too, so it opens once they have been read.
        if is_sealed(&cfg)
            && let Ok(state) = cx.global::<AppServices>().app_state()
        {
            let fut = cx
                .global::<DbRuntime>()
                .run(CancellationToken::new(), move |_| async move { completed(&state, cfg).await });
            cx.spawn(async move |this, cx| {
                let result = fut.await;
                let _ = this.update(cx, |ws, cx| match result {
                    Ok(cfg) => ws.show_connection_editor(cfg, is_new, choose_type, cx),
                    Err(error) => {
                        // The main window is not this entity's to borrow while it updates itself.
                        let main = ws.main_window;
                        cx.defer(move |cx| {
                            let _ = main.map(|main| {
                                main.update(cx, |_, window, cx| {
                                    toast(
                                        window,
                                        cx,
                                        Status::Danger,
                                        "The connection was not opened",
                                        Some(error.into()),
                                    );
                                })
                            });
                        });
                    }
                });
            })
            .detach();
            return;
        }
        if let Some(old_handle) = self.secondary_windows.connection_editor.take() {
            let _ = old_handle.update(cx, |_, window, _| window.remove_window());
        }
        let title =
            if is_new { "New Connection".to_string() } else { format!("Connection Properties — {}", cfg.name) };
        let ws_weak = cx.entity().downgrade();
        let options = secondary_window_options(&title, size(900., 700.), size(640., 480.), false, cx);
        let ws_slot = ws_weak.clone();
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.observe_window_appearance(|window, cx| Prism::sync_system(window, cx)).detach();
            Prism::sync_system(window, cx);
            let handle = window.window_handle();
            let _ = ws_slot.update(cx, |ws, _| {
                ws.secondary_windows.connection_editor = Some(handle);
            });
            let view = cx.new(|cx| ConnectionEditorWindowView::new(ws_weak, &cfg, is_new, choose_type, window, cx));
            view.update(cx, |_, cx| {
                cx.observe_window_activation(window, |_, window, cx| Prism::sync_system(window, cx)).detach();
            });
            view
        })
        .detach_and_log_err(cx);
    }

    pub fn open_plugins_window(&mut self, cx: &mut Context<Self>) {
        if focus_if_open(&mut self.secondary_windows.plugins, cx) {
            return;
        }
        let ws_weak = cx.entity().downgrade();
        let options = secondary_window_options("Plugins & Extensions", size(720., 500.), size(620., 420.), true, cx);
        let ws_slot = ws_weak.clone();
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.observe_window_appearance(|window, cx| Prism::sync_system(window, cx)).detach();
            Prism::sync_system(window, cx);
            let handle = window.window_handle();
            let _ = ws_slot.update(cx, |ws, _| {
                ws.secondary_windows.plugins = Some(handle);
            });
            let view = cx.new(|cx| PluginsWindowView::new(ws_weak, window, cx));
            view.update(cx, |_, cx| {
                cx.observe_window_activation(window, |_, window, cx| Prism::sync_system(window, cx)).detach();
            });
            view
        })
        .detach_and_log_err(cx);
    }
}
