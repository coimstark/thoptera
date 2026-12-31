use gpui_kit::component::command::{CommandGroup, CommandItem};
use gpui_kit::{Action, Context, Window};
use prism_ui::prelude::*;

use crate::commands::{
    CancelQuery, CheckForUpdates, ExplainQuery, FocusNavigation, FormatSql, NewConnection, NewQueryTab, OpenAbout,
    OpenAdministration, OpenAssistant, OpenBackup, OpenConnectionCenter, OpenDataCompare, OpenErDiagram,
    OpenMonitoring, OpenPlugins, OpenSchemaDiff, OpenSettings, OpenTransfer, RunAllStatements, RunQuery, SaveOrApply,
    ToggleAssistant, ToggleInspector, ToggleSidebar, ToggleSplitPane,
};
use crate::features::explorer::ExplorerNode;
use crate::features::tools::{OpenTool, ToolKind};

use super::ThopteraWorkspace;

impl ThopteraWorkspace {
    /// The keywords are the names that the toolbar and the menus use.
    pub fn open_command_palette_modal(&self, window: &mut Window, cx: &mut Context<Self>) {
        type Entry = (&'static str, &'static str, IconName, Box<dyn Action>);
        let commands: [(&str, Vec<Entry>); 3] = [
            (
                "Workspace",
                vec![
                    ("New SQL Query Tab", "New Query", IconName::FileCode, Box::new(NewQueryTab)),
                    ("Connection Center", "Connection Manager", IconName::Server, Box::new(OpenConnectionCenter)),
                    ("New Connection", "", IconName::Plus, Box::new(NewConnection)),
                    ("Go to Navigation Pane", "Explorer Tree", IconName::PanelLeft, Box::new(FocusNavigation)),
                    ("Toggle Explorer Sidebar", "Navigation Pane", IconName::PanelLeft, Box::new(ToggleSidebar)),
                    ("Toggle Split Pane", "", IconName::LayoutDashboard, Box::new(ToggleSplitPane)),
                    (
                        "Toggle Contextual Inspector",
                        "Information Pane",
                        IconName::PanelRight,
                        Box::new(ToggleInspector),
                    ),
                    ("Settings", "Preferences", IconName::Settings, Box::new(OpenSettings)),
                ],
            ),
            (
                "Query & Data",
                vec![
                    ("Run Current Statement", "", IconName::Play, Box::new(RunQuery)),
                    ("Run All Statements", "", IconName::Play, Box::new(RunAllStatements)),
                    ("Explain Execution Plan", "", IconName::Eye, Box::new(ExplainQuery)),
                    ("Format SQL Document", "", IconName::WandSparkles, Box::new(FormatSql)),
                    ("Cancel Running Query", "", IconName::Square, Box::new(CancelQuery)),
                    ("Schema Compare", "Structure Synchronization", IconName::GitCompare, Box::new(OpenSchemaDiff)),
                    ("Data Compare", "Data Synchronization", IconName::Table, Box::new(OpenDataCompare)),
                    ("ER Diagram", "Model", IconName::GitBranch, Box::new(OpenErDiagram)),
                    ("Apply Staged Changes", "", IconName::Check, Box::new(SaveOrApply)),
                ],
            ),
            (
                "Operations & Administration",
                vec![
                    (
                        "Administration (Sessions, Users, Variables)",
                        "Users & Administration",
                        IconName::Server,
                        Box::new(OpenAdministration),
                    ),
                    ("Monitoring & Driver Runtimes", "Server Monitor", IconName::Activity, Box::new(OpenMonitoring)),
                    ("Transfer / Import / Export", "", IconName::ArrowLeftRight, Box::new(OpenTransfer)),
                    ("Backup & Restore Schedules", "", IconName::HardDrive, Box::new(OpenBackup)),
                    ("Toggle AI Assistant", "", IconName::Sparkles, Box::new(ToggleAssistant)),
                    ("AI SQL Assistant", "", IconName::Sparkles, Box::new(OpenAssistant)),
                    ("Plugins & Extensions Manager", "", IconName::Blocks, Box::new(OpenPlugins)),
                    ("Find in Database", "Search", IconName::Search, Box::new(OpenTool(ToolKind::Search))),
                    ("Data Profile", "Analyze Columns", IconName::ChartBar, Box::new(OpenTool(ToolKind::Profile))),
                    ("Export", "Rows to a File", IconName::Upload, Box::new(OpenTool(ToolKind::Export))),
                    (
                        "Dependencies",
                        "Between Objects",
                        IconName::GitBranch,
                        Box::new(OpenTool(ToolKind::Dependencies)),
                    ),
                    ("Generate Data", "Rows for Tests", IconName::Plus, Box::new(OpenTool(ToolKind::Generate))),
                    ("Data Dictionary", "Document", IconName::Info, Box::new(OpenTool(ToolKind::Dictionary))),
                    ("Compare Rows", "Differences", IconName::Table, Box::new(OpenTool(ToolKind::Compare))),
                    ("Import", "File to a Table", IconName::Download, Box::new(OpenTool(ToolKind::Import))),
                    ("Check for Updates", "New Version", IconName::Download, Box::new(CheckForUpdates)),
                    ("About Thoptera", "", IconName::Info, Box::new(OpenAbout)),
                ],
            ),
        ];
        let groups = commands.iter().map(|(name, entries)| {
            CommandGroup::new().label(*name).items(entries.iter().map(|(label, keyword, icon, action)| {
                // Only for its shortcut to be shown: see below.
                CommandItem::new().label(*label).keywords([*keyword]).icon(*icon).action(action.boxed_clone())
            }))
        });
        let mut groups: Vec<_> = groups.collect();

        let conn_group = CommandGroup::new().label("Connections").items(self.connections.iter().map(|c| {
            CommandItem::new()
                .label(format!("Connect: {}", c.name))
                .icon(IconName::Database)
                .keywords([c.host.clone(), c.db_type.as_str().to_string()])
        }));

        groups.push(conn_group);

        let conns = self.connections.clone();
        let this = cx.entity().downgrade();
        open_command_palette_with(window, cx, "", groups, move |group, row, window, cx| {
            if let Some((_, _, _, action)) = commands.get(group).and_then(|(_, entries)| entries.get(row)) {
                // An item's own action would go to the palette, which has the keyboard and knows
                // no commands. Once it is closed the keyboard is back where the command belongs.
                let action = action.boxed_clone();
                window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
            } else if let Some(cfg) = conns.get(row).cloned() {
                let _ = this.update(cx, |ws, cx| ws.connect_and_open(cfg, window, cx));
            }
        });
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

        let saved_queries = exp.saved_queries.clone();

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

        let queries_group = CommandGroup::new()
            .label("Saved Queries")
            .items(saved_queries.iter().map(|q| CommandItem::new().label(q.title.clone()).icon(IconName::FileCode)));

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
                    if let Some(saved) = saved_queries.get(row).cloned() {
                        let _ = this.update(cx, |ws, cx| ws.open_saved_query(saved, window, cx));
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
