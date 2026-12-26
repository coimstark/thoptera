use prism_ui::prelude::*;

use crate::theme::ConnectionEnv;

pub fn env_badge(env: ConnectionEnv) -> Badge {
    Badge::new(env.label()).status(env.status()).plain()
}
