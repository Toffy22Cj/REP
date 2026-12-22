pub mod config;
pub mod db;
pub mod error;
pub mod extractors;
pub mod models;
pub mod red;
pub mod routes;
pub mod security;
pub mod services;
pub mod state;

use crate::config::AppConfig;
use crate::db::DbPool;
use crate::error::AppResult;
use crate::routes::build_router;
use crate::services::bootstrap::{inicializar_admin, sembrar_demo_si_aplica};
use crate::state::AppState;
use axum::Router;
use std::sync::Arc;
use tokio::sync::watch;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Construye la aplicación completa (BD + migraciones + admin inicial + demo opcional + Router).
pub async fn init_app(
    config: AppConfig,
) -> AppResult<(Router, Arc<AppState>, watch::Receiver<bool>)> {
    let db = DbPool::connect(&config.database_url).await?;
    let (state, shutdown_rx) = AppState::new(db, config);
    inicializar_admin(&state).await?;
    sembrar_demo_si_aplica(&state).await?;
    let router = build_router(state.clone());
    Ok((router, state, shutdown_rx))
}
