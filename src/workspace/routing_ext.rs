use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use dbx_ai_provider::agent_events::AgentEvent;
use dbx_ai_provider::ai::AiProvider;
use dbx_core::storage::McpGlobalPolicy;
use dbx_sql::sql_risk::{SqlRisk, classify_sql_risk_for_database, is_dangerous_sql_for_database};
use dbx_types::models::connection::DatabaseType;
use gpui_kit::{Context, Entity, Window, prelude::*};
use prism_ui::prelude::*;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::app::{
    AppServices, activate_plugin, default_ai_config, fetch_plugin_marketplace, list_active_plugin_sessions,
    list_installed_plugins, load_ai_config, load_mcp_policy, resolve_assistant_tool_approval, run_assistant_turn,
    save_ai_config, save_mcp_policy, stop_plugin, uninstall_plugin,
};
use crate::components::confirm_destructive_sql;
use crate::components::toast;
use crate::features::assistant::{
    AssistantCallbacks, AssistantChatMessage, AssistantState, PendingApprovalCard, render_assistant_view,
};
use crate::features::plugins::{PluginsCallbacks, PluginsWorkbenchState, render_plugins_view};
use crate::tasks::DbRuntime;

use super::{DocumentTab, RightDockMode, ThopteraWorkspace, WorkspaceSurface, succeeded};

impl ThopteraWorkspace {
    pub fn load_mcp_policy_on_boot(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            return;
        };
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| load_mcp_policy(state));
        cx.spawn_in(window, async move |this, cx| {
            if let Some(pol_state) = succeeded(fut.await, "The AI access policy could not be loaded", cx) {
                let _ = this.update(cx, |ws, cx| {
                    ws.mcp_policy = pol_state.policy();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn load_assistant_saved_config(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            return;
        };
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| load_ai_config(state));
        let asst_c = self.assistant.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Some(Some(saved_cfg)) = succeeded(fut.await, "The AI settings could not be loaded", cx) {
                let _ = cx.update(|window, cx| {
                    asst_c.update(cx, |s, cx| {
                        s.provider_idx = crate::features::assistant::ASSISTANT_PROVIDERS
                            .iter()
                            .position(|(p, _)| std::mem::discriminant(p) == std::mem::discriminant(&saved_cfg.provider))
                            .unwrap_or(0);
                        s.endpoint_input.update(cx, |i, cx| i.set_value(saved_cfg.endpoint.clone(), window, cx));
                        s.model_input.update(cx, |i, cx| i.set_value(saved_cfg.model.clone(), window, cx));
                        s.api_key_input.update(cx, |i, cx| i.set_value(saved_cfg.api_key.clone(), window, cx));
                        s.config_expanded =
                            saved_cfg.api_key.is_empty() && !matches!(saved_cfg.provider, AiProvider::Ollama);
                        s.config = saved_cfg;
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    pub fn save_mcp_policy_action(&mut self, policy: McpGlobalPolicy, window: &mut Window, cx: &mut Context<Self>) {
        self.mcp_policy = policy.clone();
        self.safety_prefs.confirm_high_risk_sql = policy.prompt_high_risk_sql;
        self.persist_session(cx);
        cx.notify();
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            return;
        };
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| save_mcp_policy(state, policy));
        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            let _ = cx.update(|window, cx| match res {
                Ok(()) => toast(window, cx, Status::Success, "Safety policy saved", None),
                Err(err) => toast(window, cx, Status::Danger, "Safety policy error", Some(err.into())),
            });
        })
        .detach();
    }

    pub fn open_assistant_surface(&mut self, cx: &mut Context<Self>) {
        self.sync_assistant_context(cx);
        self.active_surface = WorkspaceSurface::Workspace;
        self.right_dock = RightDockMode::Assistant;
        cx.notify();
    }

    pub fn open_assistant_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| matches!(t, DocumentTab::Assistant(_))) {
            self.active_tab = ix;
            self.active_surface = WorkspaceSurface::Workspace;
            self.objects_tab_active = false;
            cx.notify();
            return;
        }
        let conn = self.active_document_connection(cx).cloned();
        let cid = conn.as_ref().map(|c| c.id.clone()).unwrap_or_default();
        let db_type = conn.as_ref().map(|c| c.db_type);
        let db = self.active_document_database(cx).unwrap_or_default();
        let cfg = self.assistant.read(cx).snapshot_config(cx);
        let cfg = if cfg.model.is_empty() { default_ai_config(AiProvider::Openai) } else { cfg };
        let asst = cx.new(|cx| {
            let mut st = AssistantState::new(cid, db, db_type, cfg, window, cx);
            if let Some(c) = conn {
                st.connection_label = c.name;
            }
            st
        });
        self.tabs.push(DocumentTab::Assistant(asst));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        cx.notify();
    }

    pub fn render_assistant_panel(
        &self,
        asst: &Entity<AssistantState>,
        docked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let a_save = asst.clone();
        let a_send = asst.clone();
        let a_cancel = asst.clone();
        let a_res = asst.clone();
        let a_ins = asst.clone();
        let a_run = asst.clone();
        let a_dock = asst.clone();
        let cb = AssistantCallbacks {
            docked,
            on_save_config: Rc::new(move |cfg, window, cx| {
                a_save.update(cx, |s, cx| {
                    s.config = cfg.clone();
                    cx.notify();
                });
                let Ok(state) = cx.global::<AppServices>().app_state() else {
                    return;
                };
                let rt = cx.global::<DbRuntime>();
                let fut = rt.run(CancellationToken::new(), move |_| save_ai_config(state, cfg));
                window
                    .spawn(cx, async move |cx| {
                        let res = fut.await;
                        let _ = cx.update(|window, cx| match res {
                            Ok(()) => toast(window, cx, Status::Success, "AI config saved (encrypted)", None),
                            Err(err) => toast(window, cx, Status::Danger, "AI config save failed", Some(err.into())),
                        });
                    })
                    .detach();
            }),
            on_send: Rc::new(move |prompt, window, cx| {
                let Ok(state) = cx.global::<AppServices>().app_state() else {
                    a_send.update(cx, |s, cx| {
                        s.error = Some("AI Assistant requires an active database runtime.".into());
                        cx.notify();
                    });
                    return;
                };
                let cfg = a_send.read(cx).snapshot_config(cx);
                let (cid, db, db_type_opt, sid, history) = {
                    let st = a_send.read(cx);
                    let mut hist = st.ai_history();
                    if let Ok(m) = serde_json::from_value(serde_json::json!({
                        "role": "user",
                        "content": prompt.clone(),
                    })) {
                        hist.push(m);
                    }
                    (st.connection_id.clone(), st.database.clone(), st.db_type, st.session_id.clone(), hist)
                };
                let Some(db_type) = db_type_opt else {
                    a_send.update(cx, |s, cx| {
                        s.error = Some("Connect to a database before asking the assistant.".into());
                        cx.notify();
                    });
                    return;
                };
                let notify = Arc::new(Notify::new());
                let notify_loop = notify.clone();
                a_send.update(cx, |s, cx| {
                    s.messages.push(AssistantChatMessage {
                        role: "user".into(),
                        content: prompt,
                        tools_used: Vec::new(),
                    });
                    s.streaming = true;
                    s.streaming_buffer.clear();
                    s.active_tools.clear();
                    s.cancel_notify = Some(notify);
                    s.error = None;
                    cx.notify();
                });

                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<AgentEvent>();
                let rt = cx.global::<DbRuntime>();
                let handle = rt.handle();
                let a_ev = a_send.clone();

                let loop_join = handle.spawn(async move {
                    run_assistant_turn(
                        state,
                        cfg,
                        cid,
                        db,
                        None,
                        db_type,
                        history,
                        sid,
                        move |ev| {
                            let _ = tx.send(ev);
                        },
                        notify_loop,
                    )
                    .await
                });

                window
                    .spawn(cx, async move |cx| {
                        let mut tools_used = Vec::new();
                        while let Some(ev) = rx.recv().await {
                            let a_up = a_ev.clone();
                            let mut finished_ev = false;
                            match ev {
                                AgentEvent::TextDelta { delta } => {
                                    a_up.update(cx, |s, cx| {
                                        s.streaming_buffer.push_str(&delta);
                                        cx.notify();
                                    });
                                }
                                AgentEvent::ToolCallStart { tool_name, .. } => {
                                    if !tools_used.contains(&tool_name) {
                                        tools_used.push(tool_name.clone());
                                    }
                                    a_up.update(cx, |s, cx| {
                                        if !s.active_tools.contains(&tool_name) {
                                            s.active_tools.push(tool_name);
                                            cx.notify();
                                        }
                                    });
                                }
                                AgentEvent::ToolApprovalRequired {
                                    approval_id,
                                    plugin_name,
                                    plugin_tool,
                                    connection_name,
                                    args,
                                    ..
                                } => {
                                    let pretty = serde_json::to_string_pretty(&args).unwrap_or_default();
                                    a_up.update(cx, |s, cx| {
                                        s.pending_approval = Some(PendingApprovalCard {
                                            approval_id,
                                            plugin_name,
                                            plugin_tool,
                                            connection_name,
                                            args_pretty: pretty,
                                        });
                                        cx.notify();
                                    });
                                }
                                AgentEvent::ToolApprovalResolved { .. } => {
                                    a_up.update(cx, |s, cx| {
                                        s.pending_approval = None;
                                        cx.notify();
                                    });
                                }
                                AgentEvent::Error { message } => {
                                    a_up.update(cx, |s, cx| {
                                        s.error = Some(message);
                                        cx.notify();
                                    });
                                }
                                AgentEvent::AgentEnd { .. } => {
                                    finished_ev = true;
                                }
                                _ => {}
                            }
                            if finished_ev {
                                break;
                            }
                        }

                        let outcome = loop_join.await;
                        a_ev.update(cx, |s, cx| {
                            s.streaming = false;
                            s.cancel_notify = None;
                            s.active_tools.clear();
                            match outcome {
                                Ok(Ok(final_text)) => {
                                    let body = if final_text.is_empty() {
                                        std::mem::take(&mut s.streaming_buffer)
                                    } else {
                                        s.streaming_buffer.clear();
                                        final_text
                                    };
                                    if !body.is_empty() {
                                        s.messages.push(AssistantChatMessage {
                                            role: "assistant".into(),
                                            content: body,
                                            tools_used,
                                        });
                                    }
                                }
                                Ok(Err(err)) => {
                                    s.streaming_buffer.clear();
                                    s.error = Some(err);
                                }
                                Err(err) => {
                                    s.streaming_buffer.clear();
                                    s.error = Some(err.to_string());
                                }
                            }
                            cx.notify();
                        });
                    })
                    .detach();
            }),
            on_cancel: Rc::new(move |_, cx| {
                a_cancel.update(cx, |s, cx| {
                    if let Some(notify) = s.cancel_notify.take() {
                        notify.notify_waiters();
                    }
                    s.streaming = false;
                    s.active_tools.clear();
                    cx.notify();
                });
            }),
            on_insert_sql: Rc::new({
                let this = this.clone();
                move |sql, window, cx| {
                    let st = a_ins.read(cx);
                    let (cid, db) = (st.connection_id.clone(), st.database.clone());
                    let _ = this.update(cx, |ws, cx| {
                        if cid.is_empty() {
                            ws.open_new_query_tab(Some(sql), window, cx);
                        } else {
                            ws.open_new_query_tab_for_connection(cid, db, Some(sql), window, cx);
                        }
                    });
                }
            }),
            on_run_sql: Rc::new({
                let this = this.clone();
                move |sql, window, cx| {
                    let st = a_run.read(cx);
                    let (cid, db, db_type_opt) = (st.connection_id.clone(), st.database.clone(), st.db_type);
                    let _ = this.update(cx, |ws, cx| {
                        let conn = ws.connections.iter().find(|c| c.id == cid).cloned();
                        let Some(db_type) = db_type_opt.or_else(|| conn.as_ref().map(|c| c.db_type)) else {
                            toast(window, cx, Status::Warning, "No active connection", None);
                            return;
                        };
                        let read_only = conn.as_ref().is_some_and(|c| c.read_only);
                        let is_prod = conn.as_ref().is_some_and(|c| c.is_production);
                        let risk = classify_sql_risk_for_database(&sql, db_type).unwrap_or(SqlRisk::Write);
                        let dangerous = is_dangerous_sql_for_database(&sql, db_type);
                        if read_only && risk != SqlRisk::ReadOnly {
                            toast(
                                window,
                                cx,
                                Status::Warning,
                                "Read-only connection",
                                Some("Assistant cannot run write SQL on a read-only connection.".into()),
                            );
                            return;
                        }
                        let q = if cid.is_empty() {
                            ws.open_new_query_tab(Some(sql.clone()), window, cx)
                        } else {
                            ws.open_new_query_tab_for_connection(cid, db, Some(sql.clone()), window, cx)
                        };
                        if let Some(q_ent) = q {
                            if dangerous || ws.safety_prefs.requires_confirmation(is_prod, risk != SqlRisk::ReadOnly) {
                                confirm_destructive_sql(
                                    window,
                                    cx,
                                    "Review SQL before execution",
                                    format!("Run generated SQL ({risk}) on {}:\n\n{sql}", db_type.as_str()),
                                    "Execute",
                                    {
                                        let this_in = this.clone();
                                        move |window, cx| {
                                            let _ = this_in.update(cx, |ws, cx| {
                                                ws.execute_query_entity(q_ent.clone(), sql.clone(), window, cx);
                                            });
                                        }
                                    },
                                );
                            } else {
                                ws.execute_query_entity(q_ent, sql, window, cx);
                            }
                        }
                    });
                }
            }),
            on_resolve_approval: Rc::new(move |approval_id, approved, _, cx| {
                let sid = a_res.read(cx).session_id.clone();
                let _ = resolve_assistant_tool_approval(&sid, &approval_id, approved);
                a_res.update(cx, |s, cx| {
                    s.pending_approval = None;
                    cx.notify();
                });
            }),
            on_toggle_dock: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let snap = docked.then(|| {
                        let st = a_dock.read(cx);
                        AssistantTabSnapshot {
                            cid: st.connection_id.clone(),
                            db: st.database.clone(),
                            db_type: st.db_type,
                            cfg: st.config.clone(),
                            msgs: st.messages.clone(),
                            convs: st.conversations.clone(),
                            active_conv: st.active_conv_ix,
                            label: st.connection_label.clone(),
                        }
                    });
                    let _ = this.update(cx, |ws, cx| {
                        if let Some(s) = snap {
                            let tab_asst = s.into_entity(window, cx);
                            ws.tabs.push(DocumentTab::Assistant(tab_asst));
                            ws.active_tab = ws.tabs.len() - 1;
                            ws.objects_tab_active = false;
                            ws.right_dock = RightDockMode::Closed;
                        } else {
                            ws.right_dock = RightDockMode::Assistant;
                            ws.sync_assistant_context(cx);
                        }
                        cx.notify();
                    });
                }
            }),
        };
        render_assistant_view(asst, cb, window, cx)
    }

    pub fn open_plugins_surface(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_plugins_window(cx);
    }

    pub fn refresh_installed_plugins(
        &self,
        pl: &Entity<PluginsWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            return;
        };
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| async move {
            let installed = list_installed_plugins(&state)?;
            let active = list_active_plugin_sessions(state).await;
            let active_ids: HashSet<String> = active.into_iter().map(|s| s.plugin_id).collect();
            Ok::<_, String>((installed, active_ids))
        });
        let pl_c = pl.clone();
        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            pl_c.update(cx, |s, cx| {
                match res {
                    Ok((installed, active_ids)) => {
                        s.installed = installed;
                        s.active_ids = active_ids;
                        s.error = None;
                    }
                    Err(err) => s.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn build_plugins_callbacks(
        &self,
        pl: &Entity<PluginsWorkbenchState>,
        cx: &mut Context<Self>,
    ) -> PluginsCallbacks {
        let this = cx.entity().downgrade();
        let pl_inst = pl.clone();
        let pl_mkt = pl.clone();
        let pl_act = pl.clone();
        let pl_stop = pl.clone();
        let pl_un = pl.clone();
        PluginsCallbacks {
            on_refresh_installed: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.refresh_installed_plugins(&pl_inst, window, cx));
                }
            }),
            on_refresh_marketplace: Rc::new(move |window, cx| {
                let data_dir = cx.global::<AppServices>().data_dir.clone();
                let rt = cx.global::<DbRuntime>();
                let fut = rt.run(CancellationToken::new(), move |_| fetch_plugin_marketplace(data_dir));
                let pl_u = pl_mkt.clone();
                window
                    .spawn(cx, async move |cx| {
                        let res = fut.await;
                        pl_u.update(cx, |s, cx| {
                            match res {
                                Ok(cats) => {
                                    s.catalogs = cats;
                                    s.error = None;
                                }
                                Err(err) => s.error = Some(err),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
            }),
            on_activate: Rc::new({
                let this = this.clone();
                move |id, window, cx| {
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    let rt = cx.global::<DbRuntime>();
                    let fut = rt.run(CancellationToken::new(), move |_| activate_plugin(state, id));
                    let this_c = this.clone();
                    let pl_u = pl_act.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let res = fut.await;
                            let _ = cx.update(|window, cx| match res {
                                Ok(()) => {
                                    toast(window, cx, Status::Success, "Plugin extension started", None);
                                    let _ = this_c.update(cx, |ws, cx| ws.refresh_installed_plugins(&pl_u, window, cx));
                                }
                                Err(err) => toast(window, cx, Status::Danger, "Plugin start failed", Some(err.into())),
                            });
                        })
                        .detach();
                }
            }),
            on_stop: Rc::new({
                let this = this.clone();
                move |id, window, cx| {
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    let rt = cx.global::<DbRuntime>();
                    let fut = rt.run(CancellationToken::new(), move |_| stop_plugin(state, id));
                    let this_c = this.clone();
                    let pl_u = pl_stop.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let res = fut.await;
                            let _ = cx.update(|window, cx| match res {
                                Ok(()) => {
                                    toast(window, cx, Status::Info, "Plugin extension stopped", None);
                                    let _ = this_c.update(cx, |ws, cx| ws.refresh_installed_plugins(&pl_u, window, cx));
                                }
                                Err(err) => toast(window, cx, Status::Danger, "Stop failed", Some(err.into())),
                            });
                        })
                        .detach();
                }
            }),
            on_uninstall: Rc::new({
                let this = this.clone();
                move |id, window, cx| {
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    let rt = cx.global::<DbRuntime>();
                    let fut = rt.run(CancellationToken::new(), move |_| uninstall_plugin(state, id));
                    let this_c = this.clone();
                    let pl_u = pl_un.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let res = fut.await;
                            let _ = cx.update(|window, cx| match res {
                                Ok(()) => {
                                    toast(window, cx, Status::Success, "Plugin uninstalled", None);
                                    let _ = this_c.update(cx, |ws, cx| ws.refresh_installed_plugins(&pl_u, window, cx));
                                }
                                Err(err) => toast(window, cx, Status::Danger, "Uninstall failed", Some(err.into())),
                            });
                        })
                        .detach();
                }
            }),
            on_close: Rc::new({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| ws.dismiss_modal_surface(cx));
                }
            }),
        }
    }

    pub fn render_plugins_view_panel(
        &self,
        pl: &Entity<PluginsWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let cb = self.build_plugins_callbacks(pl, cx);
        render_plugins_view(pl, cb, window, cx)
    }
}

struct AssistantTabSnapshot {
    cid: String,
    db: String,
    db_type: Option<DatabaseType>,
    cfg: dbx_ai_provider::ai::AiConfig,
    msgs: Vec<AssistantChatMessage>,
    convs: Vec<crate::features::assistant::AssistantConversation>,
    active_conv: usize,
    label: String,
}

impl AssistantTabSnapshot {
    fn into_entity(self, window: &mut Window, cx: &mut gpui_kit::App) -> Entity<AssistantState> {
        cx.new(|cx| {
            let mut st = AssistantState::new(self.cid, self.db, self.db_type, self.cfg, window, cx);
            st.connection_label = self.label;
            st.messages = self.msgs;
            st.conversations = self.convs;
            st.active_conv_ix = self.active_conv;
            st
        })
    }
}
