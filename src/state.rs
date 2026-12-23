use crate::config::AppConfig;
use crate::db::DbPool;
use crate::red::RedService;
use crate::security::jwt::JwtService;
use crate::security::maintenance::MaintenanceGate;
use crate::security::primer_acceso::PrimerAccesoService;
use crate::security::rate_limit::RateLimiter;
use crate::security::sessions::SessionStore;
use crate::services::almacenamiento::AlmacenamientoArchivos;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::watch;

/// Estado compartido inmutable de la aplicación (`Arc<AppState>`).
/// Cero locks globales en lectura; estructuras concurrentes con sharding (`DashMap`).
pub struct AppState {
    pub db: DbPool,
    pub config: AppConfig,
    pub jwt: JwtService,
    pub sessions: SessionStore,
    pub rate_limiter: RateLimiter,
    pub primer_acceso: PrimerAccesoService,
    pub almacenamiento: AlmacenamientoArchivos,
    pub red: Arc<RedService>,
    pub maintenance: Arc<MaintenanceGate>,
    pub started_at: Instant,
    pub shutdown_tx: watch::Sender<bool>,
}

impl AppState {
    pub fn new(db: DbPool, config: AppConfig) -> (Arc<Self>, watch::Receiver<bool>) {
        let jwt = JwtService::new(&config.jwt_secret, config.jwt_expiration_ms);
        let rate_limiter = RateLimiter::new(
            config.login_max_intentos,
            config.login_bloqueo_minutos,
            config.api_per_minute,
        );
        let almacenamiento = AlmacenamientoArchivos::new(
            config.storage_dir.clone(),
            config.max_file_size_bytes,
        );
        let red = RedService::new(&config);
        let maintenance = MaintenanceGate::new(
            config.maintenance_marker_path.clone(),
            config.maintenance_token_path.clone(),
        );
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let state = Arc::new(Self {
            db,
            config,
            jwt,
            sessions: SessionStore::new(),
            rate_limiter,
            primer_acceso: PrimerAccesoService::new(),
            almacenamiento,
            red,
            maintenance,
            started_at: Instant::now(),
            shutdown_tx,
        });
        (state, shutdown_rx)
    }
}
