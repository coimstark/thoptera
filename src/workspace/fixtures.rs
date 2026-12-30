use std::collections::{HashMap, HashSet};

use dbx_ai_provider::ai::AiProvider;
use dbx_core::db::{ColumnInfo, DatabaseInfo, ForeignKeyInfo, IndexInfo, QueryMessage, QueryResult, TableInfo};
use dbx_drivers::db::document_result::DocumentQueryResult;
use dbx_drivers::db::redis_driver::{
    RedisBlob, RedisBlobEncoding, RedisDatabaseInfo, RedisKeyInfo, RedisValue, RedisValueData,
};
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::InputState;
use gpui_kit::{Context, Window, prelude::*};

use crate::app::{
    Account, AdminTab, BuilderCatalog, ColumnPrivilege, DocumentQuery, column_privilege_names, default_ai_config,
    default_connection_config, ensure_fixture_services,
};
use crate::features::administration::{AdministrationState, ColumnGrants};
use crate::features::assistant::{AssistantChatMessage, AssistantState};
use crate::features::connections::{ConnectionCenterState, ConnectionEditorState, ConnectionTestOutcome};
use crate::features::data_grid::DataGridViewState;
use crate::features::diagrams::ErDiagramState;
use crate::features::explorer::{ExplorerQueryEntry, ExplorerState, dialect_badge_name};
use crate::features::nosql::{AggregationKind, DocumentPage, DocumentWorkbenchState, RedisWorkbenchState};
use crate::features::plugins::PluginsWorkbenchState;
use crate::features::query::builder::ColumnRef;
use crate::features::query::{QueryBuilderState, QueryTabState};
use crate::features::schema::TableStructureState;
use crate::features::settings::SettingsSection;
use crate::persistence::{ConnectionGroupEntry, SafetyPreferences};
use crate::tasks::TaskTracker;

use super::{DocumentTab, RightDockMode, ThopteraWorkspace, WorkspaceSurface};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixtureKind {
    Objects,
    ConnectionCenter,
    ConnectionEditor,
    SqlWorkspace,
    QueryBuilder,
    DataGridInspector,
    TableTriggers,
    ErDiagram,
    RedisWorkbench,
    Accounts,
    Documents,
    ColumnPrivileges,
    Indexes,
    Aggregation,
    Assistant,
    Plugins,
    Settings,
}

pub fn build_fixture_workspace(
    kind: FixtureKind,
    window: &mut Window,
    cx: &mut Context<ThopteraWorkspace>,
) -> ThopteraWorkspace {
    ensure_fixture_services(cx);
    let connection_center = cx.new(|cx| ConnectionCenterState::new(window, cx));
    let nav_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
    let pg_explorer = cx.new(|cx| ExplorerState::new(nav_filter.clone(), cx));
    let rd_explorer = cx.new(|cx| ExplorerState::new(nav_filter, cx));
    let plugins = cx.new(|cx| PluginsWorkbenchState::new(window, cx));
    let focus_handle = cx.focus_handle();

    let mut pg = default_connection_config(DatabaseType::Postgres, "Billing Primary");
    pg.id = "fx-pg".into();
    pg.host = "pg-prod.internal".into();
    pg.port = 5432;
    pg.database = Some("billing".into());
    pg.username = "readonly_ops".into();
    pg.is_production = true;
    pg.read_only = true;
    pg.ssl = true;
    pg.note = "Production billing replica (read-only guard enabled)".into();

    let mut my = default_connection_config(DatabaseType::Mysql, "Catalog Staging");
    my.id = "fx-mysql".into();
    my.host = "10.20.4.18".into();
    my.port = 3306;
    my.database = Some("catalog".into());
    my.username = "app_rw".into();

    let mut sq = default_connection_config(DatabaseType::Sqlite, "Local Analytics");
    sq.id = "fx-sqlite".into();
    sq.host = "~/data/analytics.db".into();
    sq.port = 0;

    let mut rd = default_connection_config(DatabaseType::Redis, "Session Cache");
    rd.id = "fx-redis".into();
    rd.host = "127.0.0.1".into();
    rd.port = 6379;

    let mut mg = default_connection_config(DatabaseType::MongoDb, "Event Store");
    mg.id = "fx-mongo".into();
    mg.host = "mongo-dev.internal".into();
    mg.port = 27017;
    mg.database = Some("events".into());

    let connections = vec![pg.clone(), my.clone(), sq.clone(), rd.clone(), mg.clone()];
    let groups = vec![
        ConnectionGroupEntry { id: "grp-prod".into(), name: "Production".into(), connection_ids: vec![pg.id.clone()] },
        ConnectionGroupEntry {
            id: "grp-dev".into(),
            name: "Local & Staging".into(),
            connection_ids: vec![my.id, sq.id, rd.id.clone(), mg.id.clone()],
        },
    ];

    let mut connected_ids = HashSet::new();
    connected_ids.insert(pg.id.clone());

    let mut favorites = HashSet::new();
    favorites.insert(pg.id.clone());

    pg_explorer.update(cx, |exp, cx| {
        exp.set_db_type(DatabaseType::Postgres, window, cx);
        exp.set_databases(
            vec![DatabaseInfo {
                name: "billing".into(),
                size_bytes: None,
                created_at: None,
                updated_at: None,
                comment: None,
                default_charset: None,
                default_collation: None,
                compatibility_mode: None,
            }],
            cx,
        );
        exp.set_schemas("billing".into(), vec!["public".into(), "audit".into()], cx);
        exp.set_tables(
            "billing".into(),
            "public".into(),
            vec![
                table_info("invoices", "TABLE"),
                table_info("invoice_items", "TABLE"),
                table_info("subscriptions", "TABLE"),
                table_info("customers", "TABLE"),
                table_info("payment_events", "TABLE"),
                table_info("mrr_summary", "VIEW"),
            ],
            cx,
        );
        exp.saved_queries = vec![
            ExplorerQueryEntry {
                id: "sq-mrr".into(),
                title: "billing_mrr.sql".into(),
                sql: "SELECT status, SUM(amount_usd) AS mrr FROM public.invoices GROUP BY 1;".into(),
                subtitle: "billing".into(),
                success: true,
            },
            ExplorerQueryEntry {
                id: "sq-unpaid".into(),
                title: "unpaid_invoices.sql".into(),
                sql: "SELECT id, status, amount_usd FROM public.invoices WHERE status <> 'paid' ORDER BY amount_usd DESC;".into(),
                subtitle: "billing".into(),
                success: true,
            },
        ];
        exp.history_entries = vec![
            ExplorerQueryEntry {
                id: "h-1".into(),
                title: "Billing Primary".into(),
                sql: "SELECT i.id, c.company, i.status, i.amount_usd FROM public.invoices i JOIN public.customers c ON c.id = i.customer_id ORDER BY i.issued_at DESC LIMIT 50;".into(),
                subtitle: "14 ms · billing".into(),
                success: true,
            },
            ExplorerQueryEntry {
                id: "h-2".into(),
                title: "Billing Primary".into(),
                sql: "SELECT count(*) FROM public.payment_events WHERE paid_at >= NOW() - INTERVAL '7 days';".into(),
                subtitle: "6 ms · billing".into(),
                success: true,
            },
        ];
    });

    rd_explorer.update(cx, |exp, cx| {
        exp.set_db_type(DatabaseType::Redis, window, cx);
        exp.set_non_relational_groups(
            vec![
                ("Keyspaces".into(), vec![("db0".into(), "142 keys".into()), ("db1".into(), "18 keys".into())]),
                (
                    "Key Prefixes".into(),
                    vec![
                        ("session:*".into(), "48".into()),
                        ("user:*".into(), "36".into()),
                        ("rate:*".into(), "24".into()),
                        ("leaderboard:*".into(), "4".into()),
                    ],
                ),
            ],
            cx,
        );
    });

    let mut explorers_by_conn = HashMap::new();
    explorers_by_conn.insert(pg.id.clone(), pg_explorer.clone());
    explorers_by_conn.insert(rd.id.clone(), rd_explorer);

    let fixture_result = fixture_query_result();
    let wide_result = fixture_wide_grid_result();

    let assistant = cx.new(|cx| {
        let mut st = AssistantState::new(
            pg.id.clone(),
            "billing".into(),
            Some(DatabaseType::Postgres),
            default_ai_config(AiProvider::Openai),
            window,
            cx,
        );
        st.connection_label = pg.name.clone();
        st.config_expanded = false;
        st.messages = vec![
            AssistantChatMessage {
                role: "user".into(),
                content: "Find unpaid invoices from the last 30 days ordered by amount.".into(),
                tools_used: Vec::new(),
            },
            AssistantChatMessage {
                role: "assistant".into(),
                content: "Here is an indexed query joining `public.invoices` with `public.customers`, filtered to unpaid invoices issued in the last 30 days:\n```sql\nSELECT i.id, c.company, i.status, i.amount_usd, i.issued_at\nFROM public.invoices AS i\nJOIN public.customers AS c ON c.id = i.customer_id\nWHERE i.status <> 'paid'\n  AND i.issued_at >= NOW() - INTERVAL '30 days'\nORDER BY i.amount_usd DESC\nLIMIT 50;\n```\nYou can execute it directly or open it in a dedicated query tab."
                    .into(),
                tools_used: vec!["list_tables".into(), "get_columns".into()],
            },
        ];
        st
    });

    let mut active_surface = WorkspaceSurface::Workspace;
    let mut right_dock = RightDockMode::Closed;
    let mut right_dock_width = 276.0f32;
    let mut tabs: Vec<DocumentTab> = Vec::new();
    let mut active_tab = 0;
    let mut active_connection_id = Some(pg.id.clone());
    let mut active_database = Some("billing".to_string());

    match kind {
        FixtureKind::Objects => {
            active_surface = WorkspaceSurface::Workspace;
            right_dock = RightDockMode::Inspector;
            right_dock_width = 276.0;
        }
        FixtureKind::ConnectionCenter => {
            active_surface = WorkspaceSurface::Connections;
            connection_center.update(cx, |cc, cx| {
                cc.selected_id = Some(pg.id.clone());
                cc.test_outcomes.insert(
                    pg.id.clone(),
                    ConnectionTestOutcome { ok: true, latency_ms: 11, summary: "Connected · PostgreSQL 16.4".into() },
                );
                cx.notify();
            });
        }
        FixtureKind::ConnectionEditor => {
            active_surface = WorkspaceSurface::Connections;
            let editor = ConnectionEditorState::from_config(&pg, false, window, cx);
            connection_center.update(cx, |cc, cx| {
                cc.selected_id = Some(pg.id.clone());
                cc.editor = Some(editor);
                cx.notify();
            });
        }
        FixtureKind::SqlWorkspace => {
            let q = cx.new(|cx| {
                let mut st = QueryTabState::new(
                    "billing_mrr.sql",
                    Some(pg.id.clone()),
                    DatabaseType::Postgres,
                    "billing",
                    "public",
                    "SELECT\n    i.id,\n    c.company,\n    i.status,\n    i.amount_cents / 100.0 AS amount_usd,\n    i.issued_at\nFROM public.invoices AS i\nJOIN public.customers AS c ON c.id = i.customer_id\nWHERE i.status IN ('paid', 'pending')\nORDER BY i.issued_at DESC\nLIMIT 50;",
                    window,
                    cx,
                );
                st.set_result(fixture_result.clone(), window, cx);
                st
            });
            let g = cx.new(|cx| {
                DataGridViewState::new_with_prefs(
                    pg.id.clone(),
                    DatabaseType::Postgres,
                    "billing".into(),
                    "public".into(),
                    "invoices".into(),
                    true,
                    true,
                    200,
                    HashSet::from(["id".to_string()]),
                    HashMap::new(),
                    wide_result.clone(),
                    window,
                    cx,
                )
            });
            tabs.push(DocumentTab::Query(q));
            tabs.push(DocumentTab::DataGrid(g));
            active_tab = 0;
        }
        FixtureKind::QueryBuilder => {
            let builder = cx.new(|cx| {
                let mut st = QueryBuilderState::new(DatabaseType::Postgres, "public".into(), window, cx);
                let table = |name: &str, columns: &[(&str, &str)]| {
                    let columns = columns.iter().enumerate().map(|(ix, (name, kind))| fixture_col(name, kind, ix == 0));
                    (name.to_string(), columns.collect::<Vec<_>>())
                };
                let customers = table("customers", &[("id", "BIGINT"), ("company", "TEXT"), ("region", "TEXT")]);
                let invoices = table(
                    "invoices",
                    &[("id", "BIGINT"), ("customer_id", "BIGINT"), ("status", "TEXT"), ("amount_usd", "DECIMAL")],
                );
                let catalog = BuilderCatalog {
                    schemas: vec!["public".into(), "audit".into()],
                    schema: "public".into(),
                    columns: HashMap::from([customers, invoices]),
                    keys: HashMap::from([(
                        "invoices".into(),
                        vec![fk("fk_inv_customer", "customer_id", "customers", "id")],
                    )]),
                    problems: Vec::new(),
                };
                let (seq, _) = st.begin_loading(cx);
                st.loaded(seq, Ok(catalog), cx);
                st.add_table("customers", cx);
                st.add_table("invoices", cx);
                let tables: Vec<u32> = st.model.tables.iter().map(|table| table.id).collect();
                for (table, column) in [(tables[0], "company"), (tables[1], "status"), (tables[1], "amount_usd")] {
                    st.set_shown(ColumnRef { table, column: column.into() }, true, window, cx);
                }
                st.model.fields[2].aggregate = Some("SUM");
                st.model.fields[2].descending = Some(true);
                st
            });
            let query = cx.new(|cx| {
                let mut st = QueryTabState::new(
                    "revenue.sql",
                    Some(pg.id.clone()),
                    DatabaseType::Postgres,
                    "billing",
                    "public",
                    "",
                    window,
                    cx,
                );
                st.builder = Some(builder);
                st.builder_open = true;
                st
            });
            tabs.push(DocumentTab::Query(query));
            active_tab = 0;
        }
        FixtureKind::DataGridInspector => {
            let st_entity = cx.new(|cx| {
                let mut st = TableStructureState::new(
                    pg.id.clone(),
                    DatabaseType::Postgres,
                    "billing".into(),
                    "public".into(),
                    "invoices".into(),
                    pg.read_only,
                    pg.is_production,
                    window,
                    cx,
                );
                let cols = vec![
                    fixture_col("id", "INTEGER", true),
                    fixture_col("invoice_no", "VARCHAR", false),
                    fixture_col("company", "TEXT", false),
                    fixture_col("status", "TEXT", false),
                    fixture_col("amount_usd", "DECIMAL", false),
                    fixture_col("issued_at", "TIMESTAMPTZ", false),
                    fixture_col("metadata", "JSONB", false),
                ];
                let indexes = vec![
                    IndexInfo {
                        owner: None,
                        name: "invoices_pkey".into(),
                        columns: vec!["id".into()],
                        is_unique: true,
                        is_primary: true,
                        filter: None,
                        index_type: Some("btree".into()),
                        included_columns: None,
                        comment: None,
                        key_is_expression: Vec::new(),
                        key_directions: Vec::new(),
                        visibility: None,
                        key_metadata_complete: false,
                        column_opclasses: Vec::new(),
                        key_options: Vec::new(),
                        constraint_backed: false,
                    },
                    IndexInfo {
                        owner: None,
                        name: "idx_invoices_status_issued".into(),
                        columns: vec!["status".into(), "issued_at".into()],
                        is_unique: false,
                        is_primary: false,
                        filter: None,
                        index_type: Some("btree".into()),
                        included_columns: None,
                        comment: None,
                        key_is_expression: Vec::new(),
                        key_directions: Vec::new(),
                        visibility: None,
                        key_metadata_complete: false,
                        column_opclasses: Vec::new(),
                        key_options: Vec::new(),
                        constraint_backed: false,
                    },
                ];
                let ddl = "CREATE TABLE public.invoices (\n    id integer PRIMARY KEY,\n    invoice_no varchar NOT NULL,\n    company text NOT NULL,\n    status text NOT NULL,\n    amount_usd numeric(12,2) NOT NULL,\n    issued_at timestamptz NOT NULL DEFAULT now(),\n    metadata jsonb\n);\nCREATE INDEX idx_invoices_status_issued ON public.invoices (status, issued_at);".to_string();
                let structure = crate::app::TableStructure { columns: cols, indexes, ddl, ..Default::default() };
                st.load_metadata(structure, window, cx);
                st
            });
            let g = cx.new(|cx| {
                let mut st = DataGridViewState::new_with_prefs(
                    pg.id.clone(),
                    DatabaseType::Postgres,
                    "billing".into(),
                    "public".into(),
                    "invoices".into(),
                    pg.read_only,
                    pg.is_production,
                    200,
                    HashSet::from(["id".to_string()]),
                    HashMap::new(),
                    wide_result,
                    window,
                    cx,
                );
                st.structure_state = Some(st_entity);
                st.select_inspected_cell(0, 6, window, cx);
                st
            });
            tabs.push(DocumentTab::DataGrid(g));
            active_tab = 0;
            right_dock = RightDockMode::Inspector;
            right_dock_width = 276.0;
        }
        FixtureKind::TableTriggers => {
            let st = cx.new(|cx| {
                let mut st = TableStructureState::new(
                    pg.id.clone(),
                    DatabaseType::Mysql,
                    "billing".into(),
                    String::new(),
                    "invoices".into(),
                    false,
                    false,
                    window,
                    cx,
                );
                let body = "BEGIN\n  INSERT INTO invoice_log (invoice_id, at) VALUES (NEW.id, NOW());\nEND";
                let triggers = ["invoices_added", "invoices_changed"].map(|name| dbx_core::types::TableTrigger {
                    name: name.into(),
                    timing: "AFTER".into(),
                    event: "INSERT".into(),
                    source: body.into(),
                    definer: Some("billing@%".into()),
                    sql_mode: Some("STRICT_TRANS_TABLES".into()),
                    character_set_client: Some("utf8mb4".into()),
                    collation_connection: Some("utf8mb4_general_ci".into()),
                    ..Default::default()
                });
                let columns = vec![fixture_col("id", "int", true)];
                let structure =
                    crate::app::TableStructure { columns, triggers: triggers.to_vec(), ..Default::default() };
                st.load_metadata(structure, window, cx);
                st.active_subtab = 3;
                st.edit_trigger("invoices_changed", window, cx);
                st.new_triggers[0].timing.update(cx, |input, cx| input.set_value("BEFORE", window, cx));
                st.recompute_preview(window, cx);
                st
            });
            tabs.push(DocumentTab::Structure(st));
            active_tab = 0;
        }
        FixtureKind::ErDiagram => {
            let er = cx.new(|_| {
                let mut st = ErDiagramState::new(pg.id.clone(), "billing".into(), "public".into());
                let mut cols: HashMap<String, Vec<ColumnInfo>> = HashMap::new();
                cols.insert(
                    "customers".into(),
                    vec![
                        fixture_col("id", "BIGINT", true),
                        fixture_col("company", "TEXT", false),
                        fixture_col("tier", "TEXT", false),
                        fixture_col("region", "TEXT", false),
                    ],
                );
                cols.insert(
                    "subscriptions".into(),
                    vec![
                        fixture_col("id", "BIGINT", true),
                        fixture_col("customer_id", "BIGINT", false),
                        fixture_col("plan_code", "TEXT", false),
                        fixture_col("active", "BOOLEAN", false),
                    ],
                );
                cols.insert(
                    "invoices".into(),
                    vec![
                        fixture_col("id", "BIGINT", true),
                        fixture_col("customer_id", "BIGINT", false),
                        fixture_col("subscription_id", "BIGINT", false),
                        fixture_col("status", "TEXT", false),
                        fixture_col("amount_usd", "DECIMAL", false),
                        fixture_col("issued_at", "TIMESTAMPTZ", false),
                    ],
                );
                cols.insert(
                    "invoice_items".into(),
                    vec![
                        fixture_col("id", "BIGINT", true),
                        fixture_col("invoice_id", "BIGINT", false),
                        fixture_col("sku", "TEXT", false),
                        fixture_col("qty", "INTEGER", false),
                    ],
                );
                cols.insert(
                    "payment_events".into(),
                    vec![
                        fixture_col("id", "BIGINT", true),
                        fixture_col("invoice_id", "BIGINT", false),
                        fixture_col("provider", "TEXT", false),
                        fixture_col("paid_at", "TIMESTAMPTZ", false),
                    ],
                );
                let mut fks: HashMap<String, Vec<ForeignKeyInfo>> = HashMap::new();
                fks.insert("subscriptions".into(), vec![fk("fk_sub_customer", "customer_id", "customers", "id")]);
                fks.insert(
                    "invoices".into(),
                    vec![
                        fk("fk_inv_customer", "customer_id", "customers", "id"),
                        fk("fk_inv_subscription", "subscription_id", "subscriptions", "id"),
                    ],
                );
                fks.insert("invoice_items".into(), vec![fk("fk_item_invoice", "invoice_id", "invoices", "id")]);
                fks.insert("payment_events".into(), vec![fk("fk_pay_invoice", "invoice_id", "invoices", "id")]);
                st.load_schema_graph(cols, fks);
                st.selected_table = Some("invoices".into());
                st
            });
            tabs.push(DocumentTab::ErDiagram(er));
            active_tab = 0;
        }
        FixtureKind::RedisWorkbench => {
            connected_ids.insert(rd.id.clone());
            active_connection_id = Some(rd.id.clone());
            active_database = Some("db0".into());
            let rd_tab = cx.new(|cx| {
                let mut st = RedisWorkbenchState::new(rd.id.clone(), false, window, cx);
                st.databases = vec![
                    RedisDatabaseInfo { db: 0, keys: Some(142) },
                    RedisDatabaseInfo { db: 1, keys: Some(18) },
                ];
                st.keys = vec![
                    RedisKeyInfo {
                        key_raw: "session:usr_104".into(),
                        key_display: "session:usr_104".into(),
                        key_type: "string".into(),
                        ttl: 3600,
                        size: 96,
                        value_preview: "{\"user_id\":104,\"role\":\"admin\"}".into(),
                    },
                    RedisKeyInfo {
                        key_raw: "user:104:profile".into(),
                        key_display: "user:104:profile".into(),
                        key_type: "hash".into(),
                        ttl: -1,
                        size: 5,
                        value_preview: "name, org, tier...".into(),
                    },
                    RedisKeyInfo {
                        key_raw: "rate:api:billing".into(),
                        key_display: "rate:api:billing".into(),
                        key_type: "string".into(),
                        ttl: 58,
                        size: 4,
                        value_preview: "142".into(),
                    },
                    RedisKeyInfo {
                        key_raw: "leaderboard:plans".into(),
                        key_display: "leaderboard:plans".into(),
                        key_type: "zset".into(),
                        ttl: -1,
                        size: 12,
                        value_preview: "enterprise (4200)".into(),
                    },
                    RedisKeyInfo {
                        key_raw: "events:billing".into(),
                        key_display: "events:billing".into(),
                        key_type: "stream".into(),
                        ttl: -1,
                        size: 284,
                        value_preview: "invoice.paid".into(),
                    },
                ];
                st.set_selected_value(
                    Some(RedisValue {
                        key_display: "session:usr_104".into(),
                        key_raw: "session:usr_104".into(),
                        ttl: 3600,
                        redis_type: "string".into(),
                        data: RedisValueData::String {
                            content: RedisBlob {
                                encoding: RedisBlobEncoding::Utf8,
                                raw_base64: "eyJ1c2VyX2lkIjoxMDQsIm9yZyI6Im5vcnRod2luZCIsInJvbGUiOiJhZG1pbiIsInNjb3BlcyI6WyJiaWxsaW5nOnJlYWQiLCJpbnZvaWNlczpleHBvcnQiXX0=".into(),
                            },
                            total_bytes: Some(88),
                            truncated: false,
                        },
                    }),
                    window,
                    cx,
                );
                st
            });
            tabs.push(DocumentTab::Redis(rd_tab));
            active_tab = 0;
        }
        FixtureKind::Accounts | FixtureKind::ColumnPrivileges => {
            let accounts = cx.new(|cx| {
                let mut st = AdministrationState::new(pg.id.clone(), DatabaseType::Postgres, "billing".into(), false);
                st.active_tab = AdminTab::Users;
                let rows = ["app_reader", "app_writer", "billing_owner"].map(|name| vec![name.into(), true.into()]);
                let result = QueryResult {
                    columns: vec!["name".into(), "can_login".into()],
                    column_types: vec!["NAME".into(), "BOOL".into()],
                    column_sortables: vec![true; 2],
                    rows: rows.to_vec(),
                    ..fixture_query_result()
                };
                st.set_result(result, false, window, cx);
                st.selected_row = Some(rows[0].clone());
                if kind == FixtureKind::ColumnPrivileges {
                    let account = Account { name: "app_reader".into(), ..Account::default() };
                    let mut privileges = Vec::new();
                    for column in ["id", "customer_id", "status", "amount_usd", "internal_note"] {
                        for name in column_privilege_names(DatabaseType::Postgres) {
                            let by_table = *name == "INSERT";
                            let granted = *name == "SELECT" && column != "internal_note";
                            privileges.push(ColumnPrivilege {
                                column: column.into(),
                                privilege: name.to_string(),
                                granted,
                                grantable: granted && column == "status",
                                by_table,
                                effective: Some(granted || by_table),
                            });
                        }
                    }
                    let mut columns = ColumnGrants::new(account, ("public".into(), "invoices".into()), privileges);
                    columns.wanted.insert(("status".into(), "UPDATE".into()));
                    st.columns = Some(columns);
                }
                st
            });
            tabs.push(DocumentTab::Administration(accounts));
            active_tab = 0;
        }
        FixtureKind::Documents | FixtureKind::Indexes | FixtureKind::Aggregation => {
            connected_ids.insert(mg.id.clone());
            active_connection_id = Some(mg.id.clone());
            active_database = Some("billing".into());
            let documents = cx.new(|cx| {
                let (id, db_type) = (mg.id.clone(), DatabaseType::MongoDb);
                let mut st = DocumentWorkbenchState::new(id, db_type, "billing".into(), false, window, cx);
                let names = serde_json::json!([{ "name": "invoices", "id": "1" }, { "name": "customers", "id": "2" }]);
                st.collections = serde_json::from_value(names).expect("collections");
                st.begin_load(DocumentPage::First(DocumentQuery {
                    collection: "invoices".into(),
                    ..DocumentQuery::default()
                }));
                let numbers = 10_000..10_100;
                let result = DocumentQueryResult {
                    documents: numbers.clone().map(|n| serde_json::json!({ "_id": n, "status": "paid" })).collect(),
                    raw_documents: None,
                    extended_documents: Some(
                        numbers
                            .map(|n| serde_json::json!({ "_id": { "$numberInt": n.to_string() }, "status": "paid" }))
                            .collect(),
                    ),
                    total: 1284,
                    total_is_exact: true,
                    next_cursor: None,
                };
                st.set_documents_result(result, window, cx);
                st.set_editing(kind == FixtureKind::Documents, window, cx);
                if kind == FixtureKind::Indexes {
                    st.active_tab = 2;
                    st.meta_of = Some("invoices".into());
                    st.stats = Some(serde_json::json!({ "count": 1284, "size": 411_648, "avgObjSize": 320 }));
                    let index = |name: &str, field: &str, unique: bool, expire: Option<u32>| {
                        serde_json::json!({
                            "name": name, "keys": [{ "field": field, "direction": "1" }], "is_unique": unique,
                            "expire_after_seconds": expire, "properties_complete": true,
                        })
                    };
                    st.indexes = vec![
                        index("_id_", "_id", false, None),
                        index("number_1", "number", true, None),
                        index("drafts_expire", "drafted_at", false, Some(86_400)),
                    ];
                }
                if kind == FixtureKind::Aggregation {
                    st.active_tab = 3;
                    let pipeline = "[\n  { \"$match\": { \"status\": \"paid\" } },\n  { \"$group\": { \"_id\": \"$region\", \"total\": { \"$sum\": \"$amount\" } } }\n]";
                    st.aggregation.pipeline.update(cx, |ed, cx| ed.set_value(pipeline, window, cx));
                    st.begin_aggregation(window, cx);
                    let totals = [("EU", 41_250), ("APAC", 18_900)];
                    let documents = totals.map(|(region, total)| serde_json::json!({ "_id": region, "total": total }));
                    let result = DocumentQueryResult {
                        documents: documents.to_vec(),
                        raw_documents: None,
                        extended_documents: None,
                        total: 2,
                        total_is_exact: true,
                        next_cursor: None,
                    };
                    st.end_aggregation("invoices", AggregationKind::Read, Ok(result), window, cx);
                }
                st
            });
            tabs.push(DocumentTab::Document(documents));
            active_tab = 0;
        }
        FixtureKind::Assistant => {
            let unpaid_result = fixture_unpaid_invoices_result();
            let q = cx.new(|cx| {
                let mut st = QueryTabState::new(
                    "unpaid_invoices.sql",
                    Some(pg.id.clone()),
                    DatabaseType::Postgres,
                    "billing",
                    "public",
                    "SELECT\n    i.id,\n    c.company,\n    i.status,\n    i.amount_usd\nFROM public.invoices AS i\nJOIN public.customers AS c ON c.id = i.customer_id\nWHERE i.status <> 'paid'\n  AND i.issued_at >= NOW() - INTERVAL '30 days'\nORDER BY i.amount_usd DESC;",
                    window,
                    cx,
                );
                st.set_result(unpaid_result, window, cx);
                st
            });
            tabs.push(DocumentTab::Query(q));
            active_tab = 0;
            right_dock = RightDockMode::Assistant;
            right_dock_width = 276.0;
        }
        FixtureKind::Plugins => {
            active_surface = WorkspaceSurface::Plugins;
        }
        FixtureKind::Settings => {
            active_surface = WorkspaceSurface::Settings;
        }
    }

    let objects_filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
    let _ = dialect_badge_name(DatabaseType::Postgres);

    ThopteraWorkspace {
        focus_handle,
        active_surface,
        right_dock,
        right_dock_width,
        objects_tab_active: tabs.is_empty(),
        object_category: crate::components::ToolbarCategory::Table,
        objects_view_mode: crate::features::objects::ObjectsViewMode::Detail,
        objects_filter_input,
        selected_objects: vec![crate::features::objects::ObjectKey::new("public", "public", "invoices")],
        info_pane_tab: crate::features::info_pane::InfoPaneTab::General,
        nav_active_only: false,
        nav_favorites_only: false,
        connections,
        groups,
        connected_ids,
        favorites,
        snippets: Vec::new(),
        recents: vec![pg.id],
        active_connection_id,
        active_database,
        chosen_database: None,
        sidebar_collapsed: false,
        sidebar_width: 220.0,
        tree_cursor: cx.new(crate::components::list_cursor::ListCursor::new),
        objects_cursor: cx.new(crate::components::list_cursor::ListCursor::new),
        tabs,
        active_tab,
        split_tab: None,
        connection_center,
        standalone_editor: None,
        main_window: None,
        secondary_windows: Default::default(),
        explorer: pg_explorer,
        explorers_by_conn,
        assistant,
        plugins,
        settings_section: SettingsSection::General,
        safety_prefs: SafetyPreferences::default(),
        grid_column_widths: HashMap::new(),
        grid_layouts: HashMap::new(),
        query_parameters: HashMap::new(),
        default_page_size: 200,
        tracker: TaskTracker::default(),
        updates: {
            let this = cx.entity().downgrade();
            cx.new(|_| super::updates::Updates::new(this))
        },
        update_prefs: Default::default(),
        active_query_cancels: HashMap::new(),
        locale: Default::default(),
        mcp_policy: Default::default(),
        menu_bar: (!crate::platform::HAS_SYSTEM_MENU_BAR).then(|| gpui_kit::component::menu::AppMenuBar::new(cx)),
        session_ready: false,
        last_saved_session: None,
        _subs: Vec::new(),
    }
}

pub fn table_info(name: &str, table_type: &str) -> TableInfo {
    TableInfo {
        name: name.into(),
        table_type: table_type.into(),
        valid: None,
        comment: None,
        parent_schema: None,
        parent_name: None,
    }
}

fn fk(name: &str, column: &str, ref_table: &str, ref_column: &str) -> ForeignKeyInfo {
    ForeignKeyInfo {
        name: name.into(),
        column: column.into(),
        ref_schema: Some("public".into()),
        ref_table: ref_table.into(),
        ref_column: ref_column.into(),
        on_update: None,
        on_delete: None,
    }
}

fn fixture_col(name: &str, data_type: &str, is_primary_key: bool) -> ColumnInfo {
    ColumnInfo {
        name: name.into(),
        data_type: data_type.into(),
        resolved_schema: None,
        resolved_table: None,
        resolved_object_type: None,
        is_nullable: !is_primary_key,
        column_default: None,
        is_primary_key,
        is_unique: is_primary_key,
        extra: None,
        comment: None,
        numeric_precision: None,
        numeric_scale: None,
        character_maximum_length: None,
        enum_values: None,
        character_set: None,
        collation: None,
        identity_seed: None,
        identity_increment: None,
        identity_current: None,
        metadata_capabilities: None,
    }
}

pub use crate::app::empty_query_result;

pub fn fixture_query_result() -> QueryResult {
    QueryResult {
        deferred_large_value_cells: Vec::new(),
        columns: vec!["id".into(), "company".into(), "status".into(), "amount_usd".into(), "issued_at".into()],
        column_types: vec!["INTEGER".into(), "TEXT".into(), "TEXT".into(), "DECIMAL".into(), "TIMESTAMP".into()],
        column_sortables: vec![true; 5],
        spatial_columns: Vec::new(),
        spatial_values: Vec::new(),
        rows: vec![
            vec![
                serde_json::json!(10424),
                serde_json::json!("Veridian Bio"),
                serde_json::json!("paid"),
                serde_json::json!(1850.00),
                serde_json::json!("2026-12-15 10:15:44Z"),
            ],
            vec![
                serde_json::json!(10423),
                serde_json::json!("Helios Grid Corp"),
                serde_json::json!("paid"),
                serde_json::json!(5400.00),
                serde_json::json!("2026-12-15 07:42:01Z"),
            ],
            vec![
                serde_json::json!(10422),
                serde_json::json!("Kestrel Robotics"),
                serde_json::json!("pending"),
                serde_json::json!(960.50),
                serde_json::json!("2026-12-14 11:04:10Z"),
            ],
            vec![
                serde_json::json!(10421),
                serde_json::json!("Northwind Logistics"),
                serde_json::json!("paid"),
                serde_json::json!(2480.00),
                serde_json::json!("2026-12-14 09:18:22Z"),
            ],
        ],
        raw_key_cells: Vec::new(),
        raw_blob_cells: None,
        affected_rows: 0,
        execution_time_ms: 14,
        server_execute_time_us: None,
        query_timings_ms: None,
        truncated: false,
        session_id: None,
        has_more: true,
        elasticsearch_raw_body: None,
        messages: vec![QueryMessage {
            severity: "info".into(),
            message: "4 rows returned (limit 50)".into(),
            code: None,
            detail: None,
            hint: None,
        }],
    }
}

pub fn fixture_wide_grid_result() -> QueryResult {
    QueryResult {
        deferred_large_value_cells: Vec::new(),
        columns: vec![
            "id".into(),
            "invoice_no".into(),
            "company".into(),
            "status".into(),
            "amount_usd".into(),
            "issued_at".into(),
            "metadata".into(),
        ],
        column_types: vec![
            "INTEGER".into(),
            "VARCHAR".into(),
            "TEXT".into(),
            "TEXT".into(),
            "DECIMAL".into(),
            "TIMESTAMPTZ".into(),
            "JSONB".into(),
        ],
        column_sortables: vec![true; 7],
        spatial_columns: Vec::new(),
        spatial_values: Vec::new(),
        rows: vec![
            vec![
                serde_json::json!(10421),
                serde_json::json!("INV-2026-0421"),
                serde_json::json!("Northwind Logistics"),
                serde_json::json!("paid"),
                serde_json::json!(2480.00),
                serde_json::json!("2026-12-14 09:18:22Z"),
                serde_json::json!("{\"plan\":\"enterprise\",\"seats\":42,\"region\":\"us-east-1\"}"),
            ],
            vec![
                serde_json::json!(10422),
                serde_json::json!("INV-2026-0422"),
                serde_json::json!("Kestrel Robotics"),
                serde_json::json!("pending"),
                serde_json::json!(960.50),
                serde_json::json!("2026-12-14 11:04:10Z"),
                serde_json::json!("{\"plan\":\"team\",\"seats\":12,\"auto_renew\":true}"),
            ],
            vec![
                serde_json::json!(10423),
                serde_json::json!("INV-2026-0423"),
                serde_json::json!("Helios Grid Corp"),
                serde_json::json!("paid"),
                serde_json::json!(5400.00),
                serde_json::json!("2026-12-15 07:42:01Z"),
                serde_json::Value::Null,
            ],
            vec![
                serde_json::json!(10424),
                serde_json::json!("INV-2026-0424"),
                serde_json::json!("Veridian Bio"),
                serde_json::json!("overdue"),
                serde_json::json!(1850.00),
                serde_json::json!("2026-11-28 10:15:44Z"),
                serde_json::json!("{\"plan\":\"pro\",\"region\":\"eu-central\",\"retry_count\":2}"),
            ],
        ],
        raw_key_cells: Vec::new(),
        raw_blob_cells: None,
        affected_rows: 0,
        execution_time_ms: 9,
        server_execute_time_us: None,
        query_timings_ms: None,
        truncated: false,
        session_id: None,
        has_more: true,
        elasticsearch_raw_body: None,
        messages: Vec::new(),
    }
}

pub fn fixture_unpaid_invoices_result() -> QueryResult {
    QueryResult {
        deferred_large_value_cells: Vec::new(),
        columns: vec!["id".into(), "company".into(), "status".into(), "amount_usd".into()],
        column_types: vec!["INTEGER".into(), "TEXT".into(), "TEXT".into(), "DECIMAL".into()],
        column_sortables: vec![true; 4],
        spatial_columns: Vec::new(),
        spatial_values: Vec::new(),
        rows: vec![
            vec![
                serde_json::json!(10427),
                serde_json::json!("Helios Grid Corp"),
                serde_json::json!("overdue"),
                serde_json::json!(5400.00),
            ],
            vec![
                serde_json::json!(10425),
                serde_json::json!("Northwind Logistics"),
                serde_json::json!("pending"),
                serde_json::json!(2480.00),
            ],
            vec![
                serde_json::json!(10424),
                serde_json::json!("Veridian Bio"),
                serde_json::json!("overdue"),
                serde_json::json!(1850.00),
            ],
            vec![
                serde_json::json!(10422),
                serde_json::json!("Kestrel Robotics"),
                serde_json::json!("pending"),
                serde_json::json!(960.50),
            ],
        ],
        raw_key_cells: Vec::new(),
        raw_blob_cells: None,
        affected_rows: 0,
        execution_time_ms: 11,
        server_execute_time_us: None,
        query_timings_ms: None,
        truncated: false,
        session_id: None,
        has_more: false,
        elasticsearch_raw_body: None,
        messages: vec![QueryMessage {
            severity: "info".into(),
            message: "4 unpaid rows returned (last 30 days, ordered by amount_usd DESC)".into(),
            code: None,
            detail: None,
            hint: None,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::fixture_unpaid_invoices_result;

    #[test]
    fn unpaid_invoices_fixture_excludes_paid_rows_and_orders_desc() {
        let res = fixture_unpaid_invoices_result();
        assert_eq!(res.rows.len(), 4);
        let mut prev = f64::INFINITY;
        for row in &res.rows {
            let status = row[2].as_str().unwrap_or_default();
            assert_ne!(status, "paid");
            let amount = row[3].as_f64().unwrap();
            assert!(amount <= prev);
            prev = amount;
        }
    }
}
