use gpui_kit::component::command::{CommandGroup, CommandItem};
use gpui_kit::{Context, Window};
use prism_ui::prelude::*;

use crate::commands::{
    CancelQuery, ExplainQuery, FormatSql, NewConnection, NewQueryTab, OpenAbout, OpenAdministration, OpenAssistant,
    OpenBackup, OpenConnectionCenter, OpenDataCompare, OpenErDiagram, OpenMonitoring, OpenPlugins, OpenSchemaDiff,
    OpenSettings, OpenTransfer, RunAllStatements, RunQuery, SaveOrApply, ToggleAssistant, ToggleInspector,
    ToggleSidebar, ToggleSplitPane,
};
use crate::features::explorer::ExplorerNode;

use super::ThopteraWorkspace;

impl ThopteraWorkspace {
    pub fn open_command_palette_modal(&self, window: &mut Window, cx: &mut Context<Self>) {
        let nav_group = CommandGroup::new()
            .label("Workspace")
            .item(CommandItem::new().label("New SQL Query Tab").icon(IconName::FileCode).action(Box::new(NewQueryTab)))
            .item(
                CommandItem::new()
                    .label("Connection Center")
                    .icon(IconName::Server)
                    .action(Box::new(OpenConnectionCenter)),
            )
            .item(CommandItem::new().label("New Connection").icon(IconName::Plus).action(Box::new(NewConnection)))
            .item(
                CommandItem::new()
                    .label("Toggle Explorer Sidebar")
                    .icon(IconName::PanelLeft)
                    .action(Box::new(ToggleSidebar)),
            )
            .item(
                CommandItem::new()
                    .label("Toggle Split Pane")
                    .icon(IconName::LayoutDashboard)
                    .action(Box::new(ToggleSplitPane)),
            )
            .item(
                CommandItem::new()
                    .label("Toggle Contextual Inspector")
                    .icon(IconName::PanelRight)
                    .action(Box::new(ToggleInspector)),
            )
            .item(CommandItem::new().label("Settings").icon(IconName::Settings).action(Box::new(OpenSettings)));

        let query_group = CommandGroup::new()
            .label("Query & Data")
            .item(CommandItem::new().label("Run Current Statement").icon(IconName::Play).action(Box::new(RunQuery)))
            .item(
                CommandItem::new().label("Run All Statements").icon(IconName::Play).action(Box::new(RunAllStatements)),
            )
            .item(CommandItem::new().label("Explain Execution Plan").icon(IconName::Eye).action(Box::new(ExplainQuery)))
            .item(
                CommandItem::new()
                    .label("Format SQL Document")
                    .icon(IconName::WandSparkles)
                    .action(Box::new(FormatSql)),
            )
            .item(CommandItem::new().label("Cancel Running Query").icon(IconName::Square).action(Box::new(CancelQuery)))
            .item(
                CommandItem::new().label("Schema Compare").icon(IconName::GitCompare).action(Box::new(OpenSchemaDiff)),
            )
            .item(CommandItem::new().label("Data Compare").icon(IconName::Table).action(Box::new(OpenDataCompare)))
            .item(CommandItem::new().label("ER Diagram").icon(IconName::GitBranch).action(Box::new(OpenErDiagram)))
            .item(CommandItem::new().label("Apply Staged Changes").icon(IconName::Check).action(Box::new(SaveOrApply)));

        let ops_group = CommandGroup::new()
            .label("Operations & Administration")
            .item(
                CommandItem::new()
                    .label("Administration (Sessions, Users, Variables)")
                    .icon(IconName::Server)
                    .action(Box::new(OpenAdministration)),
            )
            .item(
                CommandItem::new()
                    .label("Monitoring & Driver Runtimes")
                    .icon(IconName::Activity)
                    .action(Box::new(OpenMonitoring)),
            )
            .item(
                CommandItem::new()
                    .label("Transfer / Import / Export")
                    .icon(IconName::ArrowLeftRight)
                    .action(Box::new(OpenTransfer)),
            )
            .item(
                CommandItem::new()
                    .label("Backup & Restore Schedules")
                    .icon(IconName::HardDrive)
                    .action(Box::new(OpenBackup)),
            )
            .item(
                CommandItem::new()
                    .label("Toggle AI Assistant")
                    .icon(IconName::Sparkles)
                    .action(Box::new(ToggleAssistant)),
            )
            .item(CommandItem::new().label("AI SQL Assistant").icon(IconName::Sparkles).action(Box::new(OpenAssistant)))
            .item(
                CommandItem::new()
                    .label("Plugins & Extensions Manager")
                    .icon(IconName::Blocks)
                    .action(Box::new(OpenPlugins)),
            )
            .item(CommandItem::new().label("About Thoptera").icon(IconName::Info).action(Box::new(OpenAbout)));

        let conn_group = CommandGroup::new().label("Connections").items(self.connections.iter().map(|c| {
            CommandItem::new()
                .label(format!("Connect: {}", c.name))
                .icon(IconName::Database)
                .keywords([c.host.clone(), c.db_type.as_str().to_string()])
        }));

        let conns = self.connections.clone();
        let this = cx.entity().downgrade();
        open_command_palette_with(
            window,
            cx,
            "",
            vec![nav_group, query_group, ops_group, conn_group],
            move |group, row, window, cx| {
                if group == 3
                    && let Some(cfg) = conns.get(row).cloned()
                {
                    let _ = this.update(cx, |ws, cx| ws.connect_and_open(cfg, window, cx));
                }
            },
        );
    }

    pub fn open_quick_open_modal(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mut tables: Vec<(String, String, String)> = Vec::new();
        let mut functions: Vec<(String, String, String)> = Vec::new();
        let exp = self.active_explorer(cx).read(cx);
        for ((db, sc), list) in &exp.tables_by_scope {
            for t in list {
                tables.push((db.clone(), sc.clone(), t.name.clone()));
            }
        }
        if tables.is_empty() {
            for node in exp.node_map.values() {
                if let ExplorerNode::Table { database, schema, table, .. } = node {
                    tables.push((database.clone(), schema.clone(), table.clone()));
                }
            }
        }
        for ((db, sc), fns) in &exp.functions_by_scope {
            for f in fns {
                functions.push((db.clone(), sc.clone(), f.name.clone()));
            }
        }
        if functions.is_empty() {
            for node in exp.node_map.values() {
                if let ExplorerNode::Function { database, schema, name } = node {
                    functions.push((database.clone(), schema.clone(), name.clone()));
                }
            }
        }
        tables.sort_by(|a, b| a.2.cmp(&b.2));
        functions.sort_by(|a, b| a.2.cmp(&b.2));

        let saved_queries: Vec<(String, String)> =
            exp.saved_queries.iter().map(|q| (q.title.clone(), q.sql.clone())).collect();

        let objects_group =
            CommandGroup::new().label("Tables & Views").items(tables.iter().map(|(db, schema, table)| {
                let label = if schema.is_empty() { table.clone() } else { format!("{schema}.{table}") };
                CommandItem::new().label(label).icon(IconName::Table).keywords([
                    db.clone(),
                    schema.clone(),
                    table.clone(),
                ])
            }));

        let funcs_group = CommandGroup::new().label("Functions").items(functions.iter().map(|(db, schema, name)| {
            let label = if schema.is_empty() { name.clone() } else { format!("{schema}.{name}") };
            CommandItem::new().label(label).icon(IconName::Code).keywords([db.clone(), schema.clone(), name.clone()])
        }));

        let queries_group = CommandGroup::new().label("Saved Queries").items(
            saved_queries.iter().map(|(title, _)| CommandItem::new().label(title.clone()).icon(IconName::FileCode)),
        );

        let conns = self.connections.clone();
        let conns_group = CommandGroup::new().label("Connections").items(conns.iter().map(|c| {
            CommandItem::new()
                .label(format!("Switch to: {}", c.name))
                .icon(IconName::Server)
                .keywords([c.host.clone(), c.db_type.as_str().to_string()])
        }));

        let this = cx.entity().downgrade();
        open_command_palette(
            window,
            cx,
            vec![objects_group, funcs_group, queries_group, conns_group],
            move |group, row, window, cx| match group {
                0 => {
                    if let Some((db, schema, table)) = tables.get(row).cloned() {
                        let _ = this.update(cx, |ws, cx| ws.open_table_tab(db, schema, table, window, cx));
                    }
                }
                1 => {
                    if let Some((_, schema, name)) = functions.get(row).cloned() {
                        let qual = if schema.is_empty() { name } else { format!("{schema}.{name}") };
                        let sql = format!("-- Routine: {qual}\nSELECT * FROM pg_proc WHERE proname = '{qual}';\n");
                        let _ = this.update(cx, |ws, cx| ws.open_new_query_tab(Some(sql), window, cx));
                    }
                }
                2 => {
                    if let Some((_, sql)) = saved_queries.get(row).cloned() {
                        let _ = this.update(cx, |ws, cx| ws.open_new_query_tab(Some(sql), window, cx));
                    }
                }
                3 => {
                    if let Some(cfg) = conns.get(row).cloned() {
                        let _ = this.update(cx, |ws, cx| ws.connect_and_open(cfg, window, cx));
                    }
                }
                _ => {}
            },
        );
    }
}
