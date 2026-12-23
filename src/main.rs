use rep_server::config::AppConfig;
use rep_server::init_app;
use std::net::SocketAddr;
use tracing_subscriber::{EnvFilter, fmt};

#[tokio::main]
async fn main() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    fmt().with_env_filter(filter).init();

    let config = match AppConfig::from_env() {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("Error de configuración: {e}");
            std::process::exit(1);
        }
    };

    // Modo verificación/migración aislada para dry-run seguro desde rep-updater (sin abrir sockets ni mDNS)
    if std::env::args().any(|a| a == "--migrate-only") {
        match rep_server::db::DbPool::connect(&config.database_url).await {
            Ok(db) => {
                db.checkpoint().await;
                tracing::info!("Migraciones SQLx aplicadas y verificadas (--migrate-only OK)");
                std::process::exit(0);
            }
            Err(e) => {
                tracing::error!("Fallo ejecutando migraciones SQLx (--migrate-only): {e}");
                std::process::exit(1);
            }
        }
    }

    let host = config.host;
    let port = config.port;
    let (router, state, mut shutdown_rx) = match init_app(config).await {
        Ok(res) => res,
        Err(e) => {
            tracing::error!("No se pudo inicializar el servidor REP: {e:?}");
            std::process::exit(1);
        }
    };

    // Iniciar descubrimiento automático en LAN (UDP + mDNS) si está habilitado
    state.red.iniciar_descubrimiento();

    let addr = SocketAddr::new(host, port);
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("No se pudo enlazar {addr}: {e}");
            std::process::exit(1);
        }
    };

    tracing::info!(
        "REP Server {} (Rust) escuchando en http://{addr} · Panel: http://localhost:{port}/admin/",
        rep_server::version()
    );

    let red_cleanup = state.red.clone();
    let db_cleanup = state.db.clone();
    let server = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        #[cfg(unix)]
        let terminate = async {
            if let Ok(mut sig) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                sig.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("Señal SIGINT recibida, cerrando servidor...");
            }
            _ = terminate => {
                tracing::info!("Señal SIGTERM recibida (systemd), cerrando servidor...");
            }
            _ = shutdown_rx.changed() => {
                tracing::info!("Apagado solicitado desde el panel administrativo...");
            }
        }
        red_cleanup.detener_descubrimiento();
        db_cleanup.checkpoint().await;
    });

    if let Err(e) = server.await {
        tracing::error!("Error del servidor HTTP: {e}");
        std::process::exit(1);
    }
}
