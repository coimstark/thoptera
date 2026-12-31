use gpui_kit::component::input::{GoToDefinition, ShowCompletions, ToggleCodeActions};
use gpui_kit::{App, KeyBinding, actions};

actions!(
    thoptera,
    [
        OpenCommandPalette,
        OpenQuickOpen,
        OpenConnectionCenter,
        NewConnection,
        NewQueryTab,
        CloseTab,
        NextTab,
        PrevTab,
        RunQuery,
        RunAllStatements,
        ExplainQuery,
        FormatSql,
        CancelQuery,
        FindUsages,
        DismissModal,
        SaveOrApply,
        FocusNavigation,
        ToggleSidebar,
        ToggleSplitPane,
        ToggleInspector,
        ToggleAssistant,
        OpenSettings,
        RefreshExplorer,
        OpenSchemaDiff,
        OpenErDiagram,
        OpenDataCompare,
        OpenAdministration,
        OpenMonitoring,
        OpenTransfer,
        OpenBackup,
        OpenAssistant,
        OpenPlugins,
        OpenAbout,
        CheckForUpdates,
        Quit,
    ]
);

/// Key context of the window content. A binding without a context outranks every
/// inner control, so Escape is scoped here to let open popups and editors go first.
pub const WORKSPACE_CONTEXT: &str = "ThopteraWorkspace";

pub fn register_keybindings(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let bindings = [
        KeyBinding::new("cmd-k", OpenCommandPalette, None),
        KeyBinding::new("cmd-p", OpenQuickOpen, None),
        KeyBinding::new("cmd-t", OpenConnectionCenter, None),
        KeyBinding::new("cmd-shift-n", NewConnection, None),
        KeyBinding::new("cmd-n", NewQueryTab, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-shift-]", NextTab, None),
        KeyBinding::new("cmd-shift-[", PrevTab, None),
        KeyBinding::new("cmd-enter", RunQuery, None),
        KeyBinding::new("cmd-shift-enter", RunAllStatements, None),
        KeyBinding::new("cmd-e", ExplainQuery, None),
        KeyBinding::new("cmd-shift-l", FormatSql, None),
        KeyBinding::new("cmd-.", CancelQuery, None),
        KeyBinding::new("escape", DismissModal, Some(WORKSPACE_CONTEXT)),
        KeyBinding::new("cmd-s", SaveOrApply, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-shift-e", FocusNavigation, None),
        KeyBinding::new("cmd-\\", ToggleSplitPane, None),
        KeyBinding::new("cmd-alt-i", ToggleInspector, None),
        KeyBinding::new("cmd-j", ToggleAssistant, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-r", RefreshExplorer, None),
        KeyBinding::new("cmd-q", Quit, None),
    ];

    #[cfg(not(target_os = "macos"))]
    let bindings = [
        KeyBinding::new("ctrl-k", OpenCommandPalette, None),
        KeyBinding::new("ctrl-p", OpenQuickOpen, None),
        KeyBinding::new("ctrl-t", OpenConnectionCenter, None),
        KeyBinding::new("ctrl-shift-n", NewConnection, None),
        KeyBinding::new("ctrl-n", NewQueryTab, None),
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-shift-]", NextTab, None),
        KeyBinding::new("ctrl-shift-[", PrevTab, None),
        KeyBinding::new("ctrl-enter", RunQuery, None),
        KeyBinding::new("ctrl-shift-enter", RunAllStatements, None),
        KeyBinding::new("ctrl-e", ExplainQuery, None),
        KeyBinding::new("ctrl-shift-l", FormatSql, None),
        KeyBinding::new("ctrl-.", CancelQuery, None),
        KeyBinding::new("escape", DismissModal, Some(WORKSPACE_CONTEXT)),
        KeyBinding::new("ctrl-s", SaveOrApply, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-shift-e", FocusNavigation, None),
        KeyBinding::new("ctrl-\\", ToggleSplitPane, None),
        KeyBinding::new("ctrl-alt-i", ToggleInspector, None),
        KeyBinding::new("ctrl-j", ToggleAssistant, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-r", RefreshExplorer, None),
        KeyBinding::new("ctrl-q", Quit, None),
    ];

    cx.bind_keys(bindings);
    // Also on macOS, where Command and Space belong to the system.
    cx.bind_keys([
        KeyBinding::new("ctrl-space", ShowCompletions, Some("Input")),
        KeyBinding::new("f12", GoToDefinition, Some("Input")),
        KeyBinding::new("shift-f12", FindUsages, Some("Input")),
        KeyBinding::new("alt-enter", ToggleCodeActions, Some("Input")),
        // The editor has its own use for the key that stops a query.
        KeyBinding::new("secondary-.", CancelQuery, Some("Input")),
    ]);
    // The editor itself knows only Control and Y there.
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([KeyBinding::new("ctrl-shift-z", gpui_kit::component::input::Redo, Some("Input"))]);
}
