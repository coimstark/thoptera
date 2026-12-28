use std::rc::Rc;

use dbx_core::production_safety::mongo_pipeline_targets_production_database;
use dbx_drivers::db::redis_driver::RedisCommandResult;
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::component::input::InputState;
use gpui_kit::{App, Context, Entity, Window, prelude::*};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;

use crate::app::{
    AppServices, DocumentQuery, aggregation_write_stage, consul_delete_key, consul_get_key, consul_list_keys,
    consul_put_key, doc_find as app_doc_find, doc_insert, doc_list_collections, mongo_aggregate, mongo_create_index,
    mongo_delete, mongo_drop_index, mongo_replace, mongo_stats_and_indexes, mq_cluster_and_topics, redis_create_key,
    redis_delete_key, redis_exec, redis_get, redis_hash_del, redis_hash_set, redis_json_set, redis_key_name,
    redis_key_of_name, redis_list_dbs, redis_list_push, redis_list_remove, redis_rename_key, redis_scan, redis_set_add,
    redis_set_remove, redis_set_string, redis_set_ttl, redis_slowlog, redis_stream_add, redis_unchanged, redis_zadd,
    redis_zrem, vector_collection_detail, vector_list_collections,
};
use crate::components::confirm_destructive_sql;
use crate::components::toast;
use crate::features::explorer::{DATABASES, ExplorerFamily};
use crate::features::messaging::{MessagingCallbacks, MessagingWorkbenchState, render_messaging_workbench};
use crate::features::nosql::{
    AggregationKind, CollectionCommand, DocumentCommand, DocumentPage, DocumentWorkbenchCallbacks,
    DocumentWorkbenchState, KvAdminCallbacks, KvAdminState, RedisWorkbenchCallbacks, RedisWorkbenchState,
    VectorWorkbenchCallbacks, VectorWorkbenchState, render_document_workbench, render_kv_admin_workbench,
    render_redis_workbench, render_vector_workbench,
};
use crate::tasks::DbRuntime;

use super::{DocumentTab, ThopteraWorkspace, WorkspaceSurface, succeeded};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityWorkbench {
    Sql,
    Redis,
    Document,
    Vector,
    KvAdmin,
    Messaging,
}

pub fn workbench_kind_for_db(db_type: DatabaseType) -> CapabilityWorkbench {
    match db_type.as_str() {
        "redis" | "valkey" | "keydb" | "dragonfly" => CapabilityWorkbench::Redis,
        "mongodb" | "elasticsearch" | "opensearch" | "couchdb" | "cassandra" | "dynamodb" => {
            CapabilityWorkbench::Document
        }
        "milvus" | "qdrant" | "weaviate" | "chromadb" | "chroma" | "pinecone" => CapabilityWorkbench::Vector,
        "consul" | "etcd" | "zookeeper" | "nacos" => CapabilityWorkbench::KvAdmin,
        "mq" | "mqtt" | "kafka" | "pulsar" | "rabbitmq" | "nats" | "rocketmq" | "activemq" => {
            CapabilityWorkbench::Messaging
        }
        _ => CapabilityWorkbench::Sql,
    }
}

impl ThopteraWorkspace {
    pub fn open_default_tab_for_connection(
        &mut self,
        cfg: &ConnectionConfig,
        default_db: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_surface = WorkspaceSurface::Workspace;
        match workbench_kind_for_db(cfg.db_type) {
            CapabilityWorkbench::Redis => self.open_redis_tab(cfg, window, cx),
            CapabilityWorkbench::Document => self.open_document_tab(cfg, default_db.to_string(), window, cx),
            CapabilityWorkbench::Vector => self.open_vector_tab(cfg, default_db.to_string(), window, cx),
            CapabilityWorkbench::KvAdmin => self.open_kv_tab(cfg, window, cx),
            CapabilityWorkbench::Messaging => self.open_messaging_tab(cfg, window, cx),
            CapabilityWorkbench::Sql => {
                self.fetch_schemas_for_connection(cfg.id.clone(), default_db.to_string(), window, cx);
                self.object_category = crate::components::ToolbarCategory::Table;
                self.objects_tab_active = true;
                cx.notify();
            }
        }
    }

    /// Opens an entry of the tree in the workbench of its connection, which is opened if there is none.
    pub(super) fn open_non_relational(
        &mut self,
        family: ExplorerFamily,
        group: &str,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = self.active_document_connection(cx).cloned() else { return };
        let is_it = |tab: &DocumentTab| match tab {
            DocumentTab::Redis(redis) => family == ExplorerFamily::Redis && redis.read(cx).connection_id == cfg.id,
            DocumentTab::Document(doc) => family == ExplorerFamily::Document && doc.read(cx).connection_id == cfg.id,
            _ => false,
        };
        let front = self.tabs.get(self.active_tab).filter(|tab| is_it(tab)).map(|_| self.active_tab);
        match front.or_else(|| self.tabs.iter().position(is_it)) {
            Some(ix) => {
                self.active_tab = ix;
                self.objects_tab_active = false;
                self.active_surface = WorkspaceSurface::Workspace;
                self.focus_document(window, cx);
            }
            None if matches!(family, ExplorerFamily::Redis | ExplorerFamily::Document) => {
                let database = self.active_database.clone().unwrap_or_default();
                self.open_default_tab_for_connection(&cfg, &database, window, cx);
            }
            None => return,
        }
        cx.notify();
        match self.tabs.get(self.active_tab).cloned() {
            Some(DocumentTab::Redis(redis)) => {
                let (mut db, mut pattern) = (redis.read(cx).selected_db, redis.read(cx).pattern.clone());
                match name.strip_prefix("db").and_then(|number| number.parse().ok()) {
                    Some(number) if group == KEYSPACES => db = number,
                    _ => pattern = if name.ends_with(":*") { name } else { "*".into() },
                }
                redis.read(cx).pattern_input.clone().update(cx, |s, cx| s.set_value(pattern.clone(), window, cx));
                self.reload_redis_tab(&redis, db, pattern, window, cx);
            }
            Some(DocumentTab::Document(doc)) if group == DATABASES => {
                if doc.read(cx).editing {
                    still_edited(window, cx);
                } else if doc.read(cx).database != name {
                    doc.update(cx, |doc, cx| doc.show_database(name.clone(), window, cx));
                    self.active_database = Some(name);
                    self.reload_document_collections(&doc, window, cx);
                    self.sync_assistant_context(cx);
                }
            }
            Some(DocumentTab::Document(doc)) => {
                let st = doc.read(cx);
                let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
                let query =
                    DocumentQuery { collection: name, filter: text(&st.filter_input), sort: text(&st.sort_input) };
                Self::load_documents(&doc, DocumentPage::First(query), window, cx);
            }
            _ => {}
        }
    }

    /// Reads again what the workbenches of a connection list, and with it the tree.
    pub(super) fn reload_workbench(&mut self, connection_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        for tab in self.tabs.clone() {
            match tab {
                DocumentTab::Redis(redis) if redis.read(cx).connection_id == connection_id => {
                    let (db, pattern) = (redis.read(cx).selected_db, redis.read(cx).pattern.clone());
                    self.reload_redis_tab(&redis, db, pattern, window, cx);
                }
                DocumentTab::Document(doc) if doc.read(cx).connection_id == connection_id => {
                    self.reload_document_collections(&doc, window, cx);
                }
                DocumentTab::Vector(vector) if vector.read(cx).connection_id == connection_id => {
                    self.reload_vector_collections(&vector, window, cx);
                }
                _ => {}
            }
        }
    }

    pub fn open_redis_tab(&mut self, cfg: &ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) {
        let rd = cx.new(|cx| RedisWorkbenchState::new(cfg.id.clone(), cfg.read_only, window, cx));
        self.reload_redis_tab(&rd, 0, "*".into(), window, cx);
        self.tabs.push(DocumentTab::Redis(rd));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        self.sync_assistant_context(cx);
        cx.notify();
    }

    pub fn reload_redis_tab(
        &self,
        rd: &Entity<RedisWorkbenchState>,
        db: u32,
        pattern: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if rd.read(cx).selected_db != db
            && let Some(loss) = unsaved_value(rd, cx)
        {
            let (this, rd) = (cx.entity().downgrade(), rd.clone());
            confirm(window, cx, LOSE_VALUE, loss, "Discard and Open", true, move |window, cx| {
                rd.update(cx, |s, cx| s.set_selected_value(None, window, cx));
                let _ = this.update(cx, |ws, cx| ws.reload_redis_tab(&rd, db, pattern.clone(), window, cx));
            });
            return;
        }
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let conn_id = rd.read(cx).connection_id.clone();
        rd.update(cx, |s, cx| {
            // The key that was open belongs to the other database.
            if s.selected_db != db {
                s.set_selected_value(None, window, cx);
            }
            s.selected_db = db;
            s.pattern = pattern.clone();
            s.loading = true;
            s.error = None;
            cx.notify();
        });
        let exp_opt = self.explorers_by_conn.get(&conn_id).cloned();
        let rt = cx.global::<DbRuntime>();
        let cid_rt = conn_id.clone();
        let fut = rt.run(CancellationToken::new(), move |_| async move {
            let dbs = redis_list_dbs(state.clone(), cid_rt.clone()).await.unwrap_or_default();
            let scan = redis_scan(state, cid_rt, db, 0, pattern, 200).await?;
            Ok::<_, String>((dbs, scan))
        });
        let rd_c = rd.clone();
        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            rd_c.update(cx, |s, cx| {
                s.loading = false;
                match res {
                    Ok((dbs, scan)) => {
                        if let Some(exp) = &exp_opt {
                            let db_entries: Vec<(String, String)> = dbs
                                .iter()
                                .map(|d| {
                                    (format!("db{}", d.db), d.keys.map(|k| format!("{k} keys")).unwrap_or_default())
                                })
                                .collect();
                            let prefix_entries = collect_redis_prefixes(&scan.keys);
                            let mut groups = vec![(KEYSPACES.to_string(), db_entries)];
                            if !prefix_entries.is_empty() {
                                groups.push(("Key Prefixes".to_string(), prefix_entries));
                            }
                            exp.update(cx, |e, cx| e.set_non_relational_groups(groups, cx));
                        }
                        s.databases = dbs;
                        s.cursor = scan.cursor;
                        s.keys = scan.keys;
                    }
                    Err(err) => s.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn check_redis_write_allowed(&self, conn_id: &str, window: &mut Window, cx: &mut App) -> Option<ConnectionConfig> {
        let conn = self.connections.iter().find(|c| c.id == conn_id).cloned()?;
        if conn.read_only {
            toast(
                window,
                cx,
                Status::Warning,
                "Read-only policy active",
                Some("Mutations are blocked on this connection.".into()),
            );
            return None;
        }
        Some(conn)
    }

    fn run_guarded_redis_mutation<F>(
        &self,
        rd: &Entity<RedisWorkbenchState>,
        action_label: String,
        window: &mut Window,
        cx: &mut App,
        op: F,
    ) where
        F: Fn(&mut Window, &mut App) + 'static,
    {
        let cid = rd.read(cx).connection_id.clone();
        let Some(conn) = self.check_redis_write_allowed(&cid, window, cx) else {
            return;
        };
        if self.safety_prefs.requires_confirmation(conn.is_production, true) {
            confirm_destructive_sql(
                window,
                cx,
                "Production Redis Guard",
                format!("{action_label} on {}?", conn.name),
                "Confirm",
                op,
            );
        } else {
            op(window, cx);
        }
    }

    #[allow(clippy::too_many_lines)]
    pub fn render_redis_tab(
        &self,
        rd: &Entity<RedisWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let cb = RedisWorkbenchCallbacks {
            on_select_db: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, window, cx| {
                    let pat = rd.read(cx).pattern.clone();
                    let _ = this.update(cx, |ws, cx| ws.reload_redis_tab(&rd, db, pat, window, cx));
                }
            }),
            on_scan: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, pat, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.reload_redis_tab(&rd, db, pat, window, cx));
                }
            }),
            on_select_key: Rc::new({
                let rd = rd.clone();
                move |db, key, window, cx| {
                    let open = {
                        let (rd, key) = (rd.clone(), key.clone());
                        move |window: &mut Window, cx: &mut App| open_redis_key(&rd, db, key.clone(), window, cx)
                    };
                    match unsaved_value(&rd, cx) {
                        Some(loss) => confirm(window, cx, LOSE_VALUE, loss, "Discard and Open", true, open),
                        None => open(window, cx),
                    }
                }
            }),
            on_save_string: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, val, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        let rd_c = rd.clone();
                        let this_c = this.clone();
                        let read = rd.read(cx).selected_value.clone();
                        ws.run_guarded_redis_mutation(
                            &rd,
                            format!("Update string '{}'", redis_key_name(&key)),
                            window,
                            cx,
                            move |window, cx| {
                                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                                let conn_id = rd_c.read(cx).connection_id.clone();
                                let pat = rd_c.read(cx).pattern.clone();
                                let (saved, text) = (key.clone(), val.clone());
                                let key_s = key.clone();
                                let val_s = val.clone();
                                let read = read.clone();
                                let rt = cx.global::<DbRuntime>();
                                let fut = rt.run(CancellationToken::new(), move |_| async move {
                                    redis_unchanged(state.clone(), conn_id.clone(), db, key_s.clone(), read).await?;
                                    redis_set_string(state.clone(), conn_id.clone(), db, key_s.clone(), val_s, None)
                                        .await?;
                                    Ok::<_, String>(redis_get(state, conn_id, db, key_s).await.ok())
                                });
                                let this_in = this_c.clone();
                                let rd_in = rd_c.clone();
                                window
                                    .spawn(cx, async move |cx| {
                                        let res = fut.await;
                                        let _ = cx.update(|window, cx| match res {
                                            Ok(value) => {
                                                rd_in.update(cx, |s, cx| match value {
                                                    _ if !s.shows(db, &saved) => {}
                                                    Some(value) => s.keep_saved_value(value, text, cx),
                                                    // Saved, and gone since or not readable.
                                                    None => s.set_selected_value(None, window, cx),
                                                });
                                                toast(window, cx, Status::Success, "Redis key saved", None);
                                                let _ = this_in.update(cx, |ws, cx| {
                                                    ws.reload_redis_tab(&rd_in, db, pat, window, cx)
                                                });
                                            }
                                            Err(err) => {
                                                toast(window, cx, Status::Danger, "Redis SET failed", Some(err.into()))
                                            }
                                        });
                                    })
                                    .detach();
                            },
                        );
                    });
                }
            }),
            on_save_json: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, val, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        let rd_c = rd.clone();
                        let this_c = this.clone();
                        let read = rd.read(cx).selected_value.clone();
                        ws.run_guarded_redis_mutation(
                            &rd,
                            format!("Update JSON '{}'", redis_key_name(&key)),
                            window,
                            cx,
                            move |window, cx| {
                                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                                let conn_id = rd_c.read(cx).connection_id.clone();
                                let pat = rd_c.read(cx).pattern.clone();
                                let (saved, text) = (key.clone(), val.clone());
                                let key_s = key.clone();
                                let val_s = val.clone();
                                let read = read.clone();
                                let rt = cx.global::<DbRuntime>();
                                let fut = rt.run(CancellationToken::new(), move |_| async move {
                                    redis_unchanged(state.clone(), conn_id.clone(), db, key_s.clone(), read).await?;
                                    redis_json_set(state.clone(), conn_id.clone(), db, key_s.clone(), val_s, None)
                                        .await?;
                                    Ok::<_, String>(redis_get(state, conn_id, db, key_s).await.ok())
                                });
                                let this_in = this_c.clone();
                                let rd_in = rd_c.clone();
                                window
                                    .spawn(cx, async move |cx| {
                                        let res = fut.await;
                                        let _ = cx.update(|window, cx| match res {
                                            Ok(value) => {
                                                rd_in.update(cx, |s, cx| match value {
                                                    _ if !s.shows(db, &saved) => {}
                                                    Some(value) => s.keep_saved_value(value, text, cx),
                                                    // Saved, and gone since or not readable.
                                                    None => s.set_selected_value(None, window, cx),
                                                });
                                                toast(window, cx, Status::Success, "Redis JSON updated", None);
                                                let _ = this_in.update(cx, |ws, cx| {
                                                    ws.reload_redis_tab(&rd_in, db, pat, window, cx)
                                                });
                                            }
                                            Err(err) => {
                                                toast(window, cx, Status::Danger, "JSON.SET failed", Some(err.into()))
                                            }
                                        });
                                    })
                                    .detach();
                            },
                        );
                    });
                }
            }),
            on_set_ttl: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, ttl, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        let rd_c = rd.clone();
                        ws.run_guarded_redis_mutation(
                            &rd,
                            format!("Update TTL for '{}'", redis_key_name(&key)),
                            window,
                            cx,
                            move |window, cx| {
                                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                                let conn_id = rd_c.read(cx).connection_id.clone();
                                let key_c = key.clone();
                                let key_ref = key.clone();
                                let rt = cx.global::<DbRuntime>();
                                let fut = rt.run(CancellationToken::new(), move |_| {
                                    redis_set_ttl(state, conn_id, db, key_c, ttl)
                                });
                                let rd_u = rd_c.clone();
                                window
                                    .spawn(cx, async move |cx| {
                                        let res = fut.await;
                                        let _ = cx.update(|window, cx| match res {
                                            Ok(()) => {
                                                rd_u.update(cx, |s, cx| {
                                                    let open = s.selected_value.as_mut();
                                                    if let Some(v) = open.filter(|v| v.key_raw == key_ref) {
                                                        v.ttl = ttl;
                                                    }
                                                    if let Some(k) = s.keys.iter_mut().find(|k| k.key_raw == key_ref) {
                                                        k.ttl = ttl;
                                                    }
                                                    cx.notify();
                                                });
                                                toast(window, cx, Status::Success, "TTL updated", None);
                                            }
                                            Err(err) => {
                                                toast(window, cx, Status::Danger, "TTL failed", Some(err.into()))
                                            }
                                        });
                                    })
                                    .detach();
                            },
                        );
                    });
                }
            }),
            on_rename_key: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, new_key, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        let rd_c = rd.clone();
                        let this_c = this.clone();
                        ws.run_guarded_redis_mutation(
                            &rd,
                            format!("Rename '{}' -> '{new_key}'", redis_key_name(&key)),
                            window,
                            cx,
                            move |window, cx| {
                                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                                let conn_id = rd_c.read(cx).connection_id.clone();
                                let pat = rd_c.read(cx).pattern.clone();
                                let k1 = key.clone();
                                let old = key.clone();
                                let k2 = new_key.clone();
                                let rt = cx.global::<DbRuntime>();
                                let fut = rt.run(CancellationToken::new(), move |_| async move {
                                    redis_rename_key(state.clone(), conn_id.clone(), db, k1, k2.clone()).await?;
                                    // What is open is the key under its new name, not one that is gone.
                                    Ok::<_, String>(redis_get(state, conn_id, db, redis_key_of_name(&k2)).await.ok())
                                });
                                let this_in = this_c.clone();
                                let rd_in = rd_c.clone();
                                window
                                    .spawn(cx, async move |cx| {
                                        let res = fut.await;
                                        let _ = cx.update(|window, cx| match res {
                                            Ok(value) => {
                                                rd_in.update(cx, |s, cx| {
                                                    if s.shows(db, &old) {
                                                        s.set_selected_value(value, window, cx);
                                                    }
                                                });
                                                toast(window, cx, Status::Success, "Key renamed", None);
                                                let _ = this_in.update(cx, |ws, cx| {
                                                    ws.reload_redis_tab(&rd_in, db, pat, window, cx)
                                                });
                                            }
                                            Err(err) => {
                                                toast(window, cx, Status::Danger, "RENAME failed", Some(err.into()))
                                            }
                                        });
                                    })
                                    .detach();
                            },
                        );
                    });
                }
            }),
            on_delete_key: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        let rd_c = rd.clone();
                        let this_c = this.clone();
                        ws.run_guarded_redis_mutation(
                            &rd,
                            format!("Delete key '{}'", redis_key_name(&key)),
                            window,
                            cx,
                            move |window, cx| {
                                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                                let conn_id = rd_c.read(cx).connection_id.clone();
                                let pat = rd_c.read(cx).pattern.clone();
                                let key_s = key.clone();
                                let gone = key.clone();
                                let rt = cx.global::<DbRuntime>();
                                let fut = rt.run(CancellationToken::new(), move |_| {
                                    redis_delete_key(state, conn_id, db, key_s)
                                });
                                let this_in = this_c.clone();
                                let rd_in = rd_c.clone();
                                window
                                    .spawn(cx, async move |cx| {
                                        let res = fut.await;
                                        let _ = cx.update(|window, cx| match res {
                                            Ok(()) => {
                                                toast(window, cx, Status::Success, "Redis key deleted", None);
                                                rd_in.update(cx, |s, cx| {
                                                    if s.shows(db, &gone) {
                                                        s.set_selected_value(None, window, cx);
                                                    }
                                                });
                                                let _ = this_in.update(cx, |ws, cx| {
                                                    ws.reload_redis_tab(&rd_in, db, pat, window, cx)
                                                });
                                            }
                                            Err(err) => {
                                                toast(window, cx, Status::Danger, "Redis DEL failed", Some(err.into()))
                                            }
                                        });
                                    })
                                    .detach();
                            },
                        );
                    });
                }
            }),
            on_create_key: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, name, val, window, cx| {
                    let key = redis_key_of_name(&name);
                    let _ = this.update(cx, |ws, cx| {
                        let rd_c = rd.clone();
                        let this_c = this.clone();
                        ws.run_guarded_redis_mutation(
                            &rd,
                            format!("Create key '{name}'"),
                            window,
                            cx,
                            move |window, cx| {
                                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                                let conn_id = rd_c.read(cx).connection_id.clone();
                                let pat = rd_c.read(cx).pattern.clone();
                                let key_s = key.clone();
                                let val_s = val.clone();
                                let rt = cx.global::<DbRuntime>();
                                let fut = rt.run(CancellationToken::new(), move |_| async move {
                                    redis_create_key(state.clone(), conn_id.clone(), db, key_s.clone(), val_s).await?;
                                    Ok::<_, String>(redis_get(state, conn_id, db, key_s).await.ok())
                                });
                                let this_in = this_c.clone();
                                let rd_in = rd_c.clone();
                                window
                                    .spawn(cx, async move |cx| {
                                        let res = fut.await;
                                        let _ = cx.update(|window, cx| match res {
                                            Ok(value) => {
                                                rd_in.update(cx, |s, cx| s.set_selected_value(value, window, cx));
                                                toast(window, cx, Status::Success, "Key created", None);
                                                let _ = this_in.update(cx, |ws, cx| {
                                                    ws.reload_redis_tab(&rd_in, db, pat, window, cx)
                                                });
                                            }
                                            Err(err) => toast(
                                                window,
                                                cx,
                                                Status::Danger,
                                                "The key was not created",
                                                Some(err.into()),
                                            ),
                                        });
                                    })
                                    .detach();
                            },
                        );
                    });
                }
            }),
            on_hash_set: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, (field, val), window, cx| {
                    let cid = rd.read(cx).connection_id.clone();
                    let _ = this.update(cx, |ws, cx| {
                        if ws.check_redis_write_allowed(&cid, window, cx).is_none() {
                            return;
                        }
                        redis_reload_after_mutation(
                            &rd,
                            db,
                            key.clone(),
                            move |state, cid| {
                                Box::pin(redis_hash_set(state, cid, db, key.clone(), field.clone(), val.clone(), None))
                            },
                            window,
                            cx,
                        );
                    });
                }
            }),
            on_hash_del: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, field, window, cx| {
                    let cid = rd.read(cx).connection_id.clone();
                    let _ = this.update(cx, |ws, cx| {
                        if ws.check_redis_write_allowed(&cid, window, cx).is_none() {
                            return;
                        }
                        redis_reload_after_mutation(
                            &rd,
                            db,
                            key.clone(),
                            move |state, cid| Box::pin(redis_hash_del(state, cid, db, key.clone(), field.clone())),
                            window,
                            cx,
                        );
                    });
                }
            }),
            on_list_push: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, (val, side), window, cx| {
                    let cid = rd.read(cx).connection_id.clone();
                    let _ = this.update(cx, |ws, cx| {
                        if ws.check_redis_write_allowed(&cid, window, cx).is_none() {
                            return;
                        }
                        redis_reload_after_mutation(
                            &rd,
                            db,
                            key.clone(),
                            move |state, cid| {
                                Box::pin(redis_list_push(state, cid, db, key.clone(), val.clone(), None, side))
                            },
                            window,
                            cx,
                        );
                    });
                }
            }),
            on_list_remove: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, ix, window, cx| {
                    let cid = rd.read(cx).connection_id.clone();
                    let _ = this.update(cx, |ws, cx| {
                        if ws.check_redis_write_allowed(&cid, window, cx).is_none() {
                            return;
                        }
                        redis_reload_after_mutation(
                            &rd,
                            db,
                            key.clone(),
                            move |state, cid| Box::pin(redis_list_remove(state, cid, db, key.clone(), ix)),
                            window,
                            cx,
                        );
                    });
                }
            }),
            on_set_add: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, member, window, cx| {
                    let cid = rd.read(cx).connection_id.clone();
                    let _ = this.update(cx, |ws, cx| {
                        if ws.check_redis_write_allowed(&cid, window, cx).is_none() {
                            return;
                        }
                        redis_reload_after_mutation(
                            &rd,
                            db,
                            key.clone(),
                            move |state, cid| {
                                Box::pin(redis_set_add(state, cid, db, key.clone(), member.clone(), None))
                            },
                            window,
                            cx,
                        );
                    });
                }
            }),
            on_set_remove: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, member, window, cx| {
                    let cid = rd.read(cx).connection_id.clone();
                    let _ = this.update(cx, |ws, cx| {
                        if ws.check_redis_write_allowed(&cid, window, cx).is_none() {
                            return;
                        }
                        redis_reload_after_mutation(
                            &rd,
                            db,
                            key.clone(),
                            move |state, cid| Box::pin(redis_set_remove(state, cid, db, key.clone(), member.clone())),
                            window,
                            cx,
                        );
                    });
                }
            }),
            on_zadd: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, (score, member), window, cx| {
                    let cid = rd.read(cx).connection_id.clone();
                    let _ = this.update(cx, |ws, cx| {
                        if ws.check_redis_write_allowed(&cid, window, cx).is_none() {
                            return;
                        }
                        redis_reload_after_mutation(
                            &rd,
                            db,
                            key.clone(),
                            move |state, cid| {
                                Box::pin(redis_zadd(state, cid, db, key.clone(), member.clone(), score, None))
                            },
                            window,
                            cx,
                        );
                    });
                }
            }),
            on_zrem: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, member, window, cx| {
                    let cid = rd.read(cx).connection_id.clone();
                    let _ = this.update(cx, |ws, cx| {
                        if ws.check_redis_write_allowed(&cid, window, cx).is_none() {
                            return;
                        }
                        redis_reload_after_mutation(
                            &rd,
                            db,
                            key.clone(),
                            move |state, cid| Box::pin(redis_zrem(state, cid, db, key.clone(), member.clone())),
                            window,
                            cx,
                        );
                    });
                }
            }),
            on_stream_add: Rc::new({
                let this = this.clone();
                let rd = rd.clone();
                move |db, key, fields, window, cx| {
                    let cid = rd.read(cx).connection_id.clone();
                    let _ = this.update(cx, |ws, cx| {
                        if ws.check_redis_write_allowed(&cid, window, cx).is_none() {
                            return;
                        }
                        redis_reload_after_mutation(
                            &rd,
                            db,
                            key.clone(),
                            move |state, cid| {
                                Box::pin(redis_stream_add(
                                    state,
                                    cid,
                                    db,
                                    key.clone(),
                                    "*".into(),
                                    fields.clone(),
                                    None,
                                ))
                            },
                            window,
                            cx,
                        );
                    });
                }
            }),
            on_exec_cli: Rc::new({
                let rd = rd.clone();
                move |db, cmd, window, cx| {
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    let conn_id = rd.read(cx).connection_id.clone();
                    let cmd_c = cmd.clone();
                    let rt = cx.global::<DbRuntime>();
                    let fut = rt.run(CancellationToken::new(), move |_| redis_exec(state, conn_id, db, cmd_c));
                    let rd_u = rd.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let res = fut.await;
                            rd_u.update(cx, |s, cx| {
                                match res {
                                    Ok(out) => {
                                        let txt = format_redis_cmd_result(&out);
                                        s.cli_output.push(format!("> {cmd}\n{txt}"));
                                    }
                                    Err(err) => s.cli_output.push(format!("> {cmd}\nERR: {err}")),
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                }
            }),
            on_load_slowlog: Rc::new({
                let rd = rd.clone();
                move |window, cx| {
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    let conn_id = rd.read(cx).connection_id.clone();
                    let rt = cx.global::<DbRuntime>();
                    let fut = rt.run(CancellationToken::new(), move |_| redis_slowlog(state, conn_id, 50));
                    let rd_u = rd.clone();
                    window
                        .spawn(cx, async move |cx| {
                            if let Some(entries) = succeeded(fut.await, "The slow log could not be loaded", cx) {
                                rd_u.update(cx, |s, cx| {
                                    s.slowlog = entries;
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                }
            }),
        };
        render_redis_workbench(rd, cb, window, cx)
    }

    pub fn open_document_tab(
        &mut self,
        cfg: &ConnectionConfig,
        database: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc =
            cx.new(|cx| DocumentWorkbenchState::new(cfg.id.clone(), cfg.db_type, database, cfg.read_only, window, cx));
        self.reload_document_collections(&doc, window, cx);
        self.tabs.push(DocumentTab::Document(doc));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        self.sync_assistant_context(cx);
        cx.notify();
    }

    pub fn reload_document_collections(
        &self,
        doc: &Entity<DocumentWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let st = doc.read(cx);
        let (cid, db) = (st.connection_id.clone(), st.database.clone());
        let exp_opt = self.explorers_by_conn.get(&cid).cloned();
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| doc_list_collections(state, cid, db));
        let (doc_c, database) = (doc.clone(), st.database.clone());
        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            doc_c.update(cx, |s, cx| {
                if s.database != database {
                    return; // Somebody turned to another one meanwhile.
                }
                match res {
                    Ok(cols) => {
                        if let Some(exp) = &exp_opt {
                            let entries: Vec<(String, String)> =
                                cols.iter().map(|c| (c.name.clone(), String::new())).collect();
                            exp.update(cx, |e, cx| {
                                let databases = e.databases.iter().map(|db| (db.name.clone(), String::new()));
                                let databases = (DATABASES.into(), databases.collect());
                                e.set_non_relational_groups(vec![databases, ("Collections".into(), entries)], cx);
                            });
                        }
                        s.collections = cols;
                    }
                    Err(err) => s.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_documents(doc: &Entity<DocumentWorkbenchState>, page: DocumentPage, window: &mut Window, cx: &mut App) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let started = doc.update(cx, |s, cx| {
            cx.notify();
            s.begin_load(page).map(|load| (load, s.connection_id.clone(), s.database.clone()))
        });
        let Some(((query, skip, cursor, request), cid, db)) = started else {
            if doc.read(cx).editing {
                still_edited(window, cx);
            }
            return;
        };
        let fut = cx
            .global::<DbRuntime>()
            .run(CancellationToken::new(), move |_| app_doc_find(state, cid, db, query, skip, cursor));
        let doc = doc.clone();
        window
            .spawn(cx, async move |cx| {
                let res = fut.await;
                let _ = cx.update(|window, cx| {
                    doc.update(cx, |s, cx| match res {
                        _ if s.request != request => {}
                        Ok(result) => s.set_documents_result(result, window, cx),
                        Err(error) => {
                            s.loading = false;
                            s.error = Some(error);
                            cx.notify();
                        }
                    });
                });
            })
            .detach();
    }

    fn run_document_command(
        doc: &Entity<DocumentWorkbenchState>,
        command: DocumentCommand,
        window: &mut Window,
        cx: &mut App,
    ) {
        let st = doc.read(cx);
        if st.loading {
            return;
        }
        let (Some(original), Some(query)) = (st.canonical().cloned(), st.query.clone()) else { return };
        let (cid, db, coll) = (st.connection_id.clone(), st.database.clone(), query.collection);
        let edited = st.doc_editor.read(cx).value().to_string();
        let id = original.get("_id").cloned().unwrap_or_default();
        let summary = format!("Delete the document {id}? This cannot be undone.");
        let target = doc.clone();
        let run = move |window: &mut Window, cx: &mut App| {
            let Ok(state) = cx.global::<AppServices>().app_state() else { return };
            let (cid, db, coll) = (cid.clone(), db.clone(), coll.clone());
            let (original, edited, id) = (original.clone(), edited.clone(), id.clone());
            let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| async move {
                match command {
                    DocumentCommand::Save => mongo_replace(state, cid, db, coll, original, edited).await,
                    DocumentCommand::Delete => mongo_delete(state, cid, db, coll, id).await,
                }
            });
            let doc = target.clone();
            doc.update(cx, |s, cx| {
                s.loading = true;
                cx.notify();
            });
            window
                .spawn(cx, async move |cx| {
                    let res = fut.await;
                    let _ = cx.update(|window, cx| {
                        // A refused save keeps the text, so that nothing typed is lost.
                        doc.update(cx, |s, cx| {
                            s.loading = false;
                            s.editing &= res.is_err();
                            cx.notify();
                        });
                        match res {
                            Ok(()) => {
                                let done = match command {
                                    DocumentCommand::Save => "Document saved",
                                    DocumentCommand::Delete => "Document deleted",
                                };
                                toast(window, cx, Status::Success, done, None);
                                Self::load_documents(&doc, DocumentPage::Reload, window, cx);
                            }
                            Err(error) => {
                                toast(window, cx, Status::Danger, "The document was not changed", Some(error.into()));
                            }
                        }
                    });
                })
                .detach();
        };
        match command {
            DocumentCommand::Save => run(window, cx),
            DocumentCommand::Delete => {
                confirm_destructive_sql(window, cx, "Delete Document", summary, "Delete", run);
            }
        }
    }

    /// Reads the statistics and indexes of a collection.
    fn load_document_meta(doc: &Entity<DocumentWorkbenchState>, coll: String, window: &mut Window, cx: &mut App) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let (cid, db) = doc.update(cx, |s, cx| {
            s.begin_meta(coll.clone(), cx);
            (s.connection_id.clone(), s.database.clone())
        });
        let of = coll.clone();
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| mongo_stats_and_indexes(state, cid, db, coll));
        let doc = doc.clone();
        window
            .spawn(cx, async move |cx| {
                let Some((stats, indexes, problem)) = succeeded(fut.await, "The collection could not be read", cx)
                else {
                    return;
                };
                doc.update(cx, |s, cx| {
                    // Another collection may have been chosen in the meantime.
                    if s.meta_of.as_ref() == Some(&of) {
                        (s.stats, s.indexes, s.error) = (Some(stats), indexes, problem);
                        cx.notify();
                    }
                });
            })
            .detach();
    }

    fn run_collection_command(
        &self,
        doc: &Entity<DocumentWorkbenchState>,
        command: CollectionCommand,
        window: &mut Window,
        cx: &mut App,
    ) {
        match command {
            CollectionCommand::Aggregate => self.aggregate(doc, false, window, cx),
            CollectionCommand::Explain => self.aggregate(doc, true, window, cx),
            CollectionCommand::StopAggregation => {
                if let Some(running) = &doc.read(cx).aggregation.running {
                    running.cancel();
                }
            }
            CollectionCommand::CreateIndex => {
                let draft = doc.read(cx).index_form.draft(cx);
                Self::change_index(
                    doc,
                    "The index was not created",
                    window,
                    cx,
                    move |state, cid, db, coll| async move {
                        mongo_create_index(state, cid, db, coll, draft).await.map(|name| format!("Created {name}"))
                    },
                );
            }
            CollectionCommand::DropIndex(name) => {
                let doc = doc.clone();
                let of = doc.read(cx).meta_of.clone().unwrap_or_default();
                let summary = format!("Delete the index \"{name}\" of {of}? Queries that use it become slower.");
                confirm_destructive_sql(window, cx, "Delete Index", summary, "Delete", move |window, cx| {
                    // The confirmation named this collection.
                    if doc.read(cx).meta_of.as_ref() != Some(&of) {
                        return;
                    }
                    let name = name.clone();
                    Self::change_index(
                        &doc,
                        "The index was not deleted",
                        window,
                        cx,
                        move |state, cid, db, coll| async move {
                            let done = format!("Deleted {name}");
                            mongo_drop_index(state, cid, db, coll, name).await.map(|()| done)
                        },
                    );
                });
            }
        }
    }

    /// Runs `change` on the collection whose indexes are shown, and reads them again.
    fn change_index<F, Fut>(
        doc: &Entity<DocumentWorkbenchState>,
        failed: &'static str,
        window: &mut Window,
        cx: &mut App,
        change: F,
    ) where
        F: FnOnce(std::sync::Arc<dbx_core::connection::AppState>, String, String, String) -> Fut + Send + 'static,
        Fut: Future<Output = Result<String, String>> + Send + 'static,
    {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let started = doc.update(cx, |s, cx| {
            let coll = s.meta_of.clone().filter(|_| !s.loading)?;
            s.loading = true;
            cx.notify();
            Some((s.connection_id.clone(), s.database.clone(), coll))
        });
        let Some((cid, db, coll)) = started else { return };
        let of = coll.clone();
        let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| change(state, cid, db, coll));
        let doc = doc.clone();
        window
            .spawn(cx, async move |cx| {
                let res = fut.await;
                let _ = cx.update(|window, cx| {
                    let shown = doc.update(cx, |s, cx| {
                        s.loading = false;
                        cx.notify();
                        s.meta_of.as_ref() == Some(&of)
                    });
                    match res {
                        Ok(done) => toast(window, cx, Status::Success, done, None),
                        Err(error) => toast(window, cx, Status::Danger, failed, Some(error.into())),
                    }
                    if shown {
                        Self::load_document_meta(&doc, of, window, cx);
                    }
                });
            })
            .detach();
    }

    /// Runs the pipeline that was typed, or asks for its plan. One that writes is confirmed first.
    fn aggregate(&self, doc: &Entity<DocumentWorkbenchState>, explain: bool, window: &mut Window, cx: &mut App) {
        let st = doc.read(cx);
        let Some(coll) = st.selected_collection.clone() else { return };
        let (cid, db) = (st.connection_id.clone(), st.database.clone());
        let pipeline = st.aggregation.pipeline.read(cx).value().to_string();
        let options = st.aggregation.options.read(cx).value().to_string();
        let stage = match aggregation_write_stage(&pipeline) {
            Ok(stage) => stage.filter(|_| !explain),
            Err(error) => {
                return doc.update(cx, |s, cx| {
                    s.error = Some(error);
                    cx.notify();
                });
            }
        };
        let kind = match stage {
            _ if explain => AggregationKind::Plan,
            Some(_) => AggregationKind::Write,
            None => AggregationKind::Read,
        };
        let production = self
            .connections
            .iter()
            .find(|config| config.id == cid)
            .is_some_and(|config| mongo_pipeline_targets_production_database(config, &db, &pipeline));
        let summary = stage.map(|stage| {
            let place = if production { " This is a production database." } else { "" };
            let what =
                if stage == "$out" { "replaces the whole target collection" } else { "changes the target collection" };
            format!("The stage {stage} {what}.{place}\n\n{pipeline}")
        });
        let doc = doc.clone();
        let run = move |window: &mut Window, cx: &mut App| {
            let Ok(state) = cx.global::<AppServices>().app_state() else { return };
            let Some(cancel) = doc.update(cx, |s, cx| s.begin_aggregation(window, cx)) else { return };
            let (cid, db, of) = (cid.clone(), db.clone(), coll.clone());
            let (pipeline, options) = (pipeline.clone(), options.clone());
            let fut = cx
                .global::<DbRuntime>()
                .run(cancel, move |_| mongo_aggregate(state, cid, db, of, pipeline, options, explain));
            let (doc, coll) = (doc.clone(), coll.clone());
            window
                .spawn(cx, async move |cx| {
                    let res = fut.await;
                    let _ = cx.update(|window, cx| {
                        doc.update(cx, |s, cx| s.end_aggregation(&coll, kind, res, window, cx));
                    });
                })
                .detach();
        };
        match summary {
            Some(summary) => confirm_destructive_sql(window, cx, "Run and Write", summary, "Run", run),
            None => run(window, cx),
        }
    }

    pub fn render_document_workbench_tab(
        &self,
        doc: &Entity<DocumentWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let doc_ref = doc.clone();
        let doc_f = doc.clone();
        let doc_cmd = doc.clone();
        let doc_ins = doc.clone();
        let doc_meta = doc.clone();
        let (ws, doc_coll) = (this.clone(), doc.clone());
        let cb = DocumentWorkbenchCallbacks {
            on_refresh: Rc::new(move |window, cx| {
                let _ = this.update(cx, |ws, cx| ws.reload_document_collections(&doc_ref, window, cx));
            }),
            on_load: Rc::new(move |page, window, cx| Self::load_documents(&doc_f, page, window, cx)),
            on_document: Rc::new(move |command, window, cx| Self::run_document_command(&doc_cmd, command, window, cx)),
            on_insert: Rc::new(move |coll, json_doc, window, cx| {
                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                let st = doc_ins.read(cx);
                if st.read_only {
                    toast(window, cx, Status::Warning, "Read-only connection", None);
                    return;
                }
                let (cid, db) = (st.connection_id.clone(), st.database.clone());
                let shown = st.query.as_ref().is_some_and(|query| query.collection == coll);
                let doc = doc_ins.clone();
                let rt = cx.global::<DbRuntime>();
                let fut = rt.run(CancellationToken::new(), move |_| doc_insert(state, cid, db, coll, json_doc));
                window
                    .spawn(cx, async move |cx| {
                        let res = fut.await;
                        let _ = cx.update(|window, cx| match res {
                            Ok(id) => {
                                toast(window, cx, Status::Success, "Document inserted", Some(id.into()));
                                if shown {
                                    Self::load_documents(&doc, DocumentPage::Reload, window, cx);
                                }
                            }
                            Err(err) => toast(window, cx, Status::Danger, "Insert failed", Some(err.into())),
                        });
                    })
                    .detach();
            }),
            on_load_meta: Rc::new(move |coll, window, cx| Self::load_document_meta(&doc_meta, coll, window, cx)),
            on_collection: Rc::new(move |command, window, cx| {
                let _ = ws.update(cx, |ws, cx| ws.run_collection_command(&doc_coll, command, window, cx));
            }),
        };
        render_document_workbench(doc, cb, window, cx)
    }

    pub fn open_vector_tab(
        &mut self,
        cfg: &ConnectionConfig,
        database: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vec_st = cx.new(|_| VectorWorkbenchState::new(cfg.id.clone(), database));
        self.reload_vector_collections(&vec_st, window, cx);
        self.tabs.push(DocumentTab::Vector(vec_st));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        self.sync_assistant_context(cx);
        cx.notify();
    }

    pub fn reload_vector_collections(
        &self,
        vec_st: &Entity<VectorWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let st = vec_st.read(cx);
        let (cid, db) = (st.connection_id.clone(), st.database.clone());
        let exp_opt = self.explorers_by_conn.get(&cid).cloned();
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| vector_list_collections(state, cid, db));
        let vec_c = vec_st.clone();
        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            vec_c.update(cx, |s, cx| {
                s.loading = false;
                match res {
                    Ok(cols) => {
                        if let Some(exp) = &exp_opt {
                            let entries: Vec<(String, String)> = cols
                                .iter()
                                .map(|c| (c.name.clone(), c.dimension.map(|d| format!("{d}d")).unwrap_or_default()))
                                .collect();
                            exp.update(cx, |e, cx| {
                                e.set_non_relational_groups(vec![("Vector Indexes".into(), entries)], cx);
                            });
                        }
                        s.selected = cols.first().cloned();
                        s.collections = cols;
                    }
                    Err(err) => s.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_vector_tab(
        &self,
        vec_st: &Entity<VectorWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let v_ref = vec_st.clone();
        let v_sel = vec_st.clone();
        let cb = VectorWorkbenchCallbacks {
            on_refresh: Rc::new(move |window, cx| {
                let _ = this.update(cx, |ws, cx| ws.reload_vector_collections(&v_ref, window, cx));
            }),
            on_select_collection: Rc::new(move |name, window, cx| {
                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                let st = v_sel.read(cx);
                let (cid, db) = (st.connection_id.clone(), st.database.clone());
                let rt = cx.global::<DbRuntime>();
                let fut = rt.run(CancellationToken::new(), move |_| vector_collection_detail(state, cid, db, name));
                let v_u = v_sel.clone();
                window
                    .spawn(cx, async move |cx| {
                        if let Some(detail) = succeeded(fut.await, "The collection could not be read", cx) {
                            v_u.update(cx, |s, cx| {
                                s.selected = Some(detail);
                                cx.notify();
                            });
                        }
                    })
                    .detach();
            }),
        };
        render_vector_workbench(vec_st, cb, window, cx)
    }

    pub fn open_kv_tab(&mut self, cfg: &ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) {
        let kv = cx.new(|cx| KvAdminState::new(cfg.id.clone(), cfg.read_only, window, cx));
        self.reload_kv_keys(&kv, String::new(), window, cx);
        self.tabs.push(DocumentTab::KvAdmin(kv));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        self.sync_assistant_context(cx);
        cx.notify();
    }

    pub fn reload_kv_keys(
        &self,
        kv: &Entity<KvAdminState>,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let cid = kv.read(cx).connection_id.clone();
        let exp_opt = self.explorers_by_conn.get(&cid).cloned();
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| consul_list_keys(state, cid, prefix));
        let kv_c = kv.clone();
        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            kv_c.update(cx, |s, cx| {
                s.loading = false;
                match res {
                    Ok(keys) => {
                        if let Some(exp) = &exp_opt {
                            let entries: Vec<(String, String)> =
                                keys.iter().take(60).map(|k| (k.clone(), String::new())).collect();
                            exp.update(cx, |e, cx| e.set_non_relational_groups(vec![("Keys".into(), entries)], cx));
                        }
                        s.keys = keys;
                    }
                    Err(err) => s.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_kv_tab(
        &self,
        kv: &Entity<KvAdminState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let kv_list = kv.clone();
        let kv_get = kv.clone();
        let kv_put = kv.clone();
        let kv_del = kv.clone();
        let cb = KvAdminCallbacks {
            on_list: Rc::new({
                let this = this.clone();
                move |prefix, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.reload_kv_keys(&kv_list, prefix, window, cx));
                }
            }),
            on_get: Rc::new(move |key, window, cx| {
                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                let cid = kv_get.read(cx).connection_id.clone();
                let key_c = key.clone();
                let rt = cx.global::<DbRuntime>();
                let fut = rt.run(CancellationToken::new(), move |_| consul_get_key(state, cid, key_c));
                let kv_u = kv_get.clone();
                window
                    .spawn(cx, async move |cx| {
                        if let Some(val) = succeeded(fut.await, "The key could not be read", cx) {
                            let _ = cx.update(|window, cx| {
                                kv_u.update(cx, |s, cx| s.set_loaded_value(key, val, window, cx));
                            });
                        }
                    })
                    .detach();
            }),
            on_put: Rc::new({
                let this = this.clone();
                move |key, val, window, cx| {
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    if kv_put.read(cx).read_only {
                        toast(window, cx, Status::Warning, "Read-only connection", None);
                        return;
                    }
                    let cid = kv_put.read(cx).connection_id.clone();
                    let pref = kv_put.read(cx).prefix_input.read(cx).value().to_string();
                    let rt = cx.global::<DbRuntime>();
                    let fut = rt.run(CancellationToken::new(), move |_| consul_put_key(state, cid, key, val));
                    let this_c = this.clone();
                    let kv_c = kv_put.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let res = fut.await;
                            let _ = cx.update(|window, cx| match res {
                                Ok(_) => {
                                    toast(window, cx, Status::Success, "KV entry saved", None);
                                    let _ = this_c.update(cx, |ws, cx| ws.reload_kv_keys(&kv_c, pref, window, cx));
                                }
                                Err(err) => toast(window, cx, Status::Danger, "KV put failed", Some(err.into())),
                            });
                        })
                        .detach();
                }
            }),
            on_delete: Rc::new({
                let this = this.clone();
                move |key, window, cx| {
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    if kv_del.read(cx).read_only {
                        toast(window, cx, Status::Warning, "Read-only connection", None);
                        return;
                    }
                    let cid = kv_del.read(cx).connection_id.clone();
                    let pref = kv_del.read(cx).prefix_input.read(cx).value().to_string();
                    let this = this.clone();
                    let kv_del = kv_del.clone();
                    confirm_destructive_sql(
                        window,
                        cx,
                        "Delete this key?",
                        key.clone(),
                        "Delete",
                        move |window, cx| {
                            let (state, cid, key, pref) = (state.clone(), cid.clone(), key.clone(), pref.clone());
                            let rt = cx.global::<DbRuntime>();
                            let fut = rt.run(CancellationToken::new(), move |_| consul_delete_key(state, cid, key));
                            let this_c = this.clone();
                            let kv_c = kv_del.clone();
                            window
                                .spawn(cx, async move |cx| {
                                    let res = fut.await;
                                    let _ = cx.update(|window, cx| match res {
                                        Ok(_) => {
                                            toast(window, cx, Status::Success, "KV key deleted", None);
                                            let _ =
                                                this_c.update(cx, |ws, cx| ws.reload_kv_keys(&kv_c, pref, window, cx));
                                        }
                                        Err(err) => {
                                            toast(window, cx, Status::Danger, "KV delete failed", Some(err.into()))
                                        }
                                    });
                                })
                                .detach();
                        },
                    );
                }
            }),
        };
        render_kv_admin_workbench(kv, cb, window, cx)
    }

    pub fn open_messaging_tab(&mut self, cfg: &ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) {
        let mq = cx.new(|cx| MessagingWorkbenchState::new(cfg.id.clone(), window, cx));
        self.reload_messaging(&mq, "public".into(), "default".into(), window, cx);
        self.tabs.push(DocumentTab::Messaging(mq));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        self.sync_assistant_context(cx);
        cx.notify();
    }

    pub fn reload_messaging(
        &self,
        mq: &Entity<MessagingWorkbenchState>,
        tenant: String,
        ns: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let cid = mq.read(cx).connection_id.clone();
        let exp_opt = self.explorers_by_conn.get(&cid).cloned();
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| mq_cluster_and_topics(state, cid, tenant, ns));
        let mq_c = mq.clone();
        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            mq_c.update(cx, |s, cx| {
                s.loading = false;
                match res {
                    Ok((cluster, topics)) => {
                        if let Some(exp) = &exp_opt {
                            let entries: Vec<(String, String)> = topics
                                .iter()
                                .map(|t| (t.short_name.clone(), format!("{}p", t.partitions.unwrap_or(1))))
                                .collect();
                            exp.update(cx, |e, cx| {
                                e.set_non_relational_groups(vec![("Topics".into(), entries)], cx);
                            });
                        }
                        s.cluster = Some(cluster);
                        s.topics = topics;
                    }
                    Err(err) => s.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_messaging_tab(
        &self,
        mq: &Entity<MessagingWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let mq_c = mq.clone();
        let cb = MessagingCallbacks {
            on_refresh: Rc::new(move |t, n, window, cx| {
                let _ = this.update(cx, |ws, cx| ws.reload_messaging(&mq_c, t, n, window, cx));
            }),
        };
        render_messaging_workbench(mq, cb, window, cx)
    }
}

const LOSE_VALUE: &str = "Lose the changed value?";

pub(super) fn unsaved_value(rd: &Entity<RedisWorkbenchState>, cx: &App) -> Option<String> {
    let rd = rd.read(cx);
    let key = rd.selected_value.as_ref().map(|value| value.key_display.clone()).unwrap_or_default();
    rd.has_unsaved_value(cx).then(|| format!("{key}: a changed value that is not saved"))
}

fn open_redis_key(rd: &Entity<RedisWorkbenchState>, db: u32, key: String, window: &mut Window, cx: &mut App) {
    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
    let conn_id = rd.read(cx).connection_id.clone();
    rd.update(cx, |s, cx| s.choose_key(key.clone(), cx));
    let rt = cx.global::<DbRuntime>();
    let read = key.clone();
    let fut = rt.run(CancellationToken::new(), move |_| redis_get(state, conn_id, db, read));
    let rd_u = rd.clone();
    window
        .spawn(cx, async move |cx| {
            let res = fut.await;
            let _ = cx.update(|window, cx| {
                rd_u.update(cx, |s, cx| match res {
                    _ if !s.shows(db, &key) => {}
                    Ok(val) => s.set_selected_value(Some(val), window, cx),
                    Err(err) => {
                        (s.selected_key, s.error) = (None, Some(err));
                        cx.notify();
                    }
                });
            });
        })
        .detach();
}

fn redis_reload_after_mutation<F>(
    rd: &Entity<RedisWorkbenchState>,
    db: u32,
    key: String,
    make_fut: F,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) where
    F: FnOnce(
            std::sync::Arc<dbx_core::connection::AppState>,
            String,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>>
        + 'static,
{
    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
    let cid = rd.read(cx).connection_id.clone();
    let rt = cx.global::<DbRuntime>();
    let fut_op = make_fut(state.clone(), cid.clone());
    let read = key.clone();
    let fut = rt.run(CancellationToken::new(), move |_| async move {
        fut_op.await?;
        redis_get(state, cid, db, read).await
    });
    let rd_u = rd.clone();
    window
        .spawn(cx, async move |cx| {
            let res = fut.await;
            let _ = cx.update(|window, cx| match res {
                Ok(val) => {
                    rd_u.update(cx, |s, cx| {
                        if s.shows(db, &key) {
                            s.set_selected_value(Some(val), window, cx);
                        }
                    });
                    toast(window, cx, Status::Success, "Redis collection updated", None);
                }
                Err(err) => toast(window, cx, Status::Danger, "Redis mutation failed", Some(err.into())),
            });
        })
        .detach();
}

/// The group of the tree that lists the databases of a Redis server.
const KEYSPACES: &str = "Keyspaces";

fn still_edited(window: &mut Window, cx: &mut App) {
    let next = Some("Save it or cancel first.".into());
    toast(window, cx, Status::Info, "The document is still being edited", next);
}

fn collect_redis_prefixes(keys: &[dbx_drivers::db::redis_driver::RedisKeyInfo]) -> Vec<(String, String)> {
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for k in keys {
        let prefix = match k.key_display.split_once(':') {
            Some((p, _)) => format!("{p}:*"),
            None => "(root)".to_string(),
        };
        *counts.entry(prefix).or_insert(0) += 1;
    }
    counts.into_iter().map(|(p, n)| (p, format!("{n}"))).collect()
}

fn format_redis_cmd_result(out: &RedisCommandResult) -> String {
    match &out.value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => "(nil)".to_string(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}
