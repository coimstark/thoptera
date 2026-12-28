pub mod about;
pub mod danger_confirm;
pub mod env_badge;
pub mod field_dialog;
pub mod list_cursor;
pub mod nav_icon;
pub mod password_prompt;
pub mod provider_icon;
pub mod secret_prompt;
pub mod ssh_prompt;
pub mod status_strip;
pub mod tab_strip;
pub mod toast;
pub mod toolbar;

use gpui_kit::{AnyElement, IntoElement, ParentElement as _, Styled as _, div};

pub use about::open_about;
pub use danger_confirm::confirm_destructive_sql;
pub use env_badge::env_badge;
pub use field_dialog::{DialogField, field_dialog};
pub use nav_icon::{NavIcon, NavIconKind};
pub use password_prompt::prompt_password;
pub use provider_icon::ProviderIcon;
pub use secret_prompt::install_secret_prompts;
pub use ssh_prompt::install_ssh_prompts;
pub use status_strip::{StatusStripProps, render_status_strip};
pub use tab_strip::{TabIcon, TabItemView, render_tab_strip};
pub use toast::toast;
pub use toolbar::{ToolbarCategory, WorkspaceToolbarCallbacks, WorkspaceToolbarProps, render_workspace_toolbar};

/// Workaround for PRISM 0.4.0 ghost IconButton ignoring `disabled` opacity:
/// wraps any disabled element in `.opacity(0.35)` so disabled state is unmistakable.
pub fn disabled_dim(disabled: bool, el: impl IntoElement) -> AnyElement {
    if disabled { div().opacity(0.35).child(el).into_any_element() } else { el.into_any_element() }
}
