use std::sync::Arc;

use sqlx::PgPool;

use crate::chat::ChatHub;
use crate::config::Config;
use crate::email::EmailSender;

/// Shared, cheaply cloneable application state passed to axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub email: EmailSender,
    pub chat: ChatHub,
}

impl AppState {
    pub fn new(pool: PgPool, config: Config) -> Self {
        let email = EmailSender::new(&config.smtp, &config.base_website_url);
        Self {
            pool,
            config: Arc::new(config),
            email,
            chat: ChatHub::new(),
        }
    }
}
