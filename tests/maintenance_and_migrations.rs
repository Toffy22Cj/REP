use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use rep_server::config::AppConfig;
use rep_server::db::DbPool;
use rep_server::init_app;
use rep_server::security::maintenance::{DrainResult, MaintenanceGate};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tempfile::TempDir;
use tower::ServiceExt;

const LEGACY_INIT_SQL: &str = include_str!("../migrations/sqlite/0001_init.sql");

fn split_sql(sql: &str) -> Vec<&str> {
    sql.split(';')
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.lines()
                    .any(|l| !l.trim().is_empty() && !l.trim().starts_with("--"))
        })
        .collect()
}

#[tokio::test]
async fn sqlx_adopts_new_and_legacy_sqlite_and_rejects_partial_or_unknown_schemas() {
    let tmp = TempDir::new().unwrap();

    // 1. Base de datos nueva -> SQLx aplica 0001_init y crea _sqlx_migrations
    let fresh_path = tmp.path().join("fresh.db");
    let fresh_url = format!("sqlite://{}?mode=rwc", fresh_path.display());
    let fresh_db = DbPool::connect(&fresh_url).await.expect("fresh connect");
    if let DbPool::Sqlite(pool) = &fresh_db {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations WHERE version = 1 AND success = 1")
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
    }

    // 2. Base existente pre-SQLx (18 tablas + datos reales, sin _sqlx_migrations) -> adopción segura e idempotente
    let legacy_path = tmp.path().join("legacy.db");
    let legacy_url = format!("sqlite://{}?mode=rwc", legacy_path.display());
    {
        let opts = SqliteConnectOptions::from_str(&legacy_url)
            .unwrap()
            .create_if_missing(true);
        let raw_pool = SqlitePool::connect_with(opts).await.unwrap();
        for stmt in split_sql(LEGACY_INIT_SQL) {
            sqlx::query(stmt).execute(&raw_pool).await.unwrap();
        }
        sqlx::query("INSERT INTO materias(nombre) VALUES ('Matemáticas')")
            .execute(&raw_pool)
            .await
            .unwrap();
        raw_pool.close().await;
    }

    let adopted = DbPool::connect(&legacy_url)
        .await
        .expect("legacy pre-SQLx DB must be safely adopted");
    if let DbPool::Sqlite(pool) = &adopted {
        let mig_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations WHERE version = 1 AND success = 1")
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(mig_count, 1);
        let mat_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM materias WHERE nombre = 'Matemáticas'")
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(mat_count, 1, "Los datos existentes deben permanecer intactos");
    }
    // Reconexión idempotente (valida checksum SHA-384 en _sqlx_migrations)
    let _reopened = DbPool::connect(&legacy_url)
        .await
        .expect("reopening adopted DB must pass SQLx checksum validation");

    // 3. Base parcialmente inicializada (solo 1 tabla) -> debe rechazarse sin crear _sqlx_migrations
    let partial_path = tmp.path().join("partial.db");
    let partial_url = format!("sqlite://{}?mode=rwc", partial_path.display());
    {
        let opts = SqliteConnectOptions::from_str(&partial_url)
            .unwrap()
            .create_if_missing(true);
        let raw_pool = SqlitePool::connect_with(opts).await.unwrap();
        sqlx::query("CREATE TABLE materias (id INTEGER PRIMARY KEY, nombre TEXT NOT NULL)")
            .execute(&raw_pool)
            .await
            .unwrap();
        raw_pool.close().await;
    }
    let partial_res = DbPool::connect(&partial_url).await;
    assert!(
        partial_res.is_err(),
        "Una base parcialmente inicializada debe rechazarse explícitamente"
    );

    // 4. Base con tabla desconocida adicional -> debe rechazarse sin modificar datos
    let unknown_path = tmp.path().join("unknown.db");
    let unknown_url = format!("sqlite://{}?mode=rwc", unknown_path.display());
    {
        let opts = SqliteConnectOptions::from_str(&unknown_url)
            .unwrap()
            .create_if_missing(true);
        let raw_pool = SqlitePool::connect_with(opts).await.unwrap();
        for stmt in split_sql(LEGACY_INIT_SQL) {
            sqlx::query(stmt).execute(&raw_pool).await.unwrap();
        }
        sqlx::query("CREATE TABLE tabla_ajena (id INTEGER PRIMARY KEY)")
            .execute(&raw_pool)
            .await
            .unwrap();
        raw_pool.close().await;
    }
    let unknown_res = DbPool::connect(&unknown_url).await;
    assert!(
        unknown_res.is_err(),
        "Un esquema con tablas desconocidas debe rechazarse"
    );
}

#[tokio::test]
async fn maintenance_gate_concurrent_admission_drain_cancellation_and_timeout() {
    let gate = MaintenanceGate::new(None, None);

    // 1. Prueba concurrente: 32 tareas admiten peticiones mientras otra activa mantenimiento y drena
    let admitted = Arc::new(AtomicUsize::new(0));
    let rejected = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::new();

    for _ in 0..32 {
        let g = Arc::clone(&gate);
        let adm = Arc::clone(&admitted);
        let rej = Arc::clone(&rejected);
        handles.push(tokio::spawn(async move {
            for _ in 0..10 {
                if let Some(_guard) = g.try_enter() {
                    adm.fetch_add(1, Ordering::Relaxed);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                } else {
                    rej.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));
    }

    tokio::time::sleep(Duration::from_millis(12)).await;
    let drain_res = gate.enter_and_drain(Duration::from_secs(5)).await;
    assert_eq!(drain_res, DrainResult::Drained);
    assert!(gate.is_maintenance());
    assert_eq!(gate.in_flight(), 0);
    // Tras drenar, ninguna nueva admisión puede entrar
    assert!(gate.try_enter().is_none());

    for h in handles {
        h.await.unwrap();
    }
    assert!(admitted.load(Ordering::Relaxed) > 0);
    assert!(rejected.load(Ordering::Relaxed) > 0);
    assert_eq!(gate.in_flight(), 0);

    // 2. Cancelación de futuro (abort) libera el InFlightGuard vía Drop
    gate.exit_maintenance();
    let g_cancel = Arc::clone(&gate);
    let task = tokio::spawn(async move {
        let _guard = g_cancel.try_enter().expect("debe admitir");
        tokio::time::sleep(Duration::from_secs(60)).await;
    });
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(gate.in_flight(), 1);
    task.abort();
    let _ = task.await;
    assert_eq!(gate.in_flight(), 0, "El guardia RAII debe liberarse al cancelar el futuro");

    // 3. Timeout de drenado cuando un guardia sigue retenido
    let held_guard = gate.try_enter().expect("debe admitir");
    let timed = gate.enter_and_drain(Duration::from_millis(60)).await;
    assert_eq!(timed, DrainResult::TimedOut { remaining: 1 });
    assert!(gate.is_maintenance());
    drop(held_guard);
    assert_eq!(gate.enter_and_drain(Duration::from_millis(200)).await, DrainResult::Drained);
    assert_eq!(gate.in_flight(), 0);
}

#[tokio::test]
async fn persistent_maintenance_marker_blocks_startup_traffic_until_cleared() {
    let tmp = TempDir::new().unwrap();
    let marker = tmp.path().join("maintenance.json");
    let token_file = tmp.path().join("maintenance.token");
    std::fs::write(&marker, r#"{"transactionId":"tx-test","phase":"activating"}"#).unwrap();

    let mut cfg = AppConfig::for_testing(tmp.path());
    cfg.maintenance_marker_path = Some(marker.clone());
    cfg.maintenance_token_path = Some(token_file.clone());

    let (router, state, _rx) = init_app(cfg).await.expect("init_app");
    assert!(state.maintenance.is_maintenance());
    assert!(token_file.exists(), "Debe generarse el token local efímero de mantenimiento");
    let local_token = std::fs::read_to_string(&token_file).unwrap();

    // 1. Tráfico normal rechazado con 503 durante ventana de mantenimiento
    let normal_req = Request::builder()
        .uri("/api/public/cursos")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(normal_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

    // 2. /actuator/health sigue disponible para verificación
    let health_req = Request::builder()
        .uri("/actuator/health")
        .body(Body::empty())
        .unwrap();
    let health_resp = router.clone().oneshot(health_req).await.unwrap();
    assert_eq!(health_resp.status(), StatusCode::OK);

    // 3. GET /api/admin/system/maintenance con token local en loopback devuelve estado real
    let mut maint_req = Request::builder()
        .uri("/api/admin/system/maintenance")
        .header("x-rep-maintenance-token", local_token.trim())
        .body(Body::empty())
        .unwrap();
    maint_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 50000)));
    let maint_resp = router.clone().oneshot(maint_req).await.unwrap();
    assert_eq!(maint_resp.status(), StatusCode::OK);

    // 4. Retirar marcador y salir de mantenimiento -> tráfico normal vuelve a operar
    std::fs::remove_file(&marker).unwrap();
    let mut exit_req = Request::builder()
        .method("POST")
        .uri("/api/admin/system/maintenance")
        .header("content-type", "application/json")
        .header("x-rep-maintenance-token", local_token.trim())
        .body(Body::from(r#"{"enabled":false}"#))
        .unwrap();
    exit_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 50001)));
    let exit_resp = router.clone().oneshot(exit_req).await.unwrap();
    assert_eq!(exit_resp.status(), StatusCode::OK);
    assert!(!state.maintenance.is_maintenance());

    let normal_after = Request::builder()
        .uri("/api/public/cursos")
        .body(Body::empty())
        .unwrap();
    let after_resp = router.oneshot(normal_after).await.unwrap();
    assert_eq!(after_resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn sqlx_rejects_missing_index_missing_fk_and_inconsistent_sqlx_migrations() {
    let tmp = TempDir::new().unwrap();

    // 1. Esquema con índice faltante -> rechazado sin crear _sqlx_migrations ni alterar datos
    let no_idx_path = tmp.path().join("no_index.db");
    let no_idx_url = format!("sqlite://{}?mode=rwc", no_idx_path.display());
    {
        let opts = SqliteConnectOptions::from_str(&no_idx_url)
            .unwrap()
            .create_if_missing(true);
        let pool = SqlitePool::connect_with(opts).await.unwrap();
        for stmt in split_sql(LEGACY_INIT_SQL) {
            sqlx::query(stmt).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO materias(nombre) VALUES ('Física')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DROP INDEX idx_audit_timestamp;")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    assert!(
        DbPool::connect(&no_idx_url).await.is_err(),
        "Debe rechazarse un esquema con índices faltantes"
    );
    // Verificar que no se creó _sqlx_migrations y los datos siguen intactos
    {
        let pool = SqlitePool::connect(&no_idx_url).await.unwrap();
        let has_sqlx: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='_sqlx_migrations'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(has_sqlx, 0);
        let mat: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM materias WHERE nombre='Física'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(mat, 1);
        pool.close().await;
    }

    // 2. Esquema con clave foránea faltante (estudiantes sin FOREIGN KEY) -> rechazado sin modificar datos
    let no_fk_path = tmp.path().join("no_fk.db");
    let no_fk_url = format!("sqlite://{}?mode=rwc", no_fk_path.display());
    {
        let opts = SqliteConnectOptions::from_str(&no_fk_url)
            .unwrap()
            .create_if_missing(true);
        let pool = SqlitePool::connect_with(opts).await.unwrap();
        for stmt in split_sql(LEGACY_INIT_SQL) {
            sqlx::query(stmt).execute(&pool).await.unwrap();
        }
        sqlx::query("PRAGMA foreign_keys = OFF;").execute(&pool).await.unwrap();
        sqlx::query("DROP TABLE estudiantes;").execute(&pool).await.unwrap();
        sqlx::query("CREATE TABLE estudiantes (id INTEGER PRIMARY KEY, curso_id INTEGER, estado TEXT NOT NULL DEFAULT 'activo');")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("CREATE INDEX idx_estudiantes_curso ON estudiantes(curso_id);")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    assert!(
        DbPool::connect(&no_fk_url).await.is_err(),
        "Debe rechazarse un esquema al que le falta una clave foránea obligatoria"
    );

    // 3. _sqlx_migrations existente pero con checksum alterado -> rechazado por SQLx
    let bad_chk_path = tmp.path().join("bad_checksum.db");
    let bad_chk_url = format!("sqlite://{}?mode=rwc", bad_chk_path.display());
    let _ = DbPool::connect(&bad_chk_url).await.unwrap();
    {
        let pool = SqlitePool::connect(&bad_chk_url).await.unwrap();
        sqlx::query("UPDATE _sqlx_migrations SET checksum = X'DEADBEEF' WHERE version = 1;")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    assert!(
        DbPool::connect(&bad_chk_url).await.is_err(),
        "SQLx debe rechazar un checksum inconsistente en _sqlx_migrations"
    );

    // 4. _sqlx_migrations existente con fila dirty (success = 0) -> rechazado por SQLx
    let dirty_path = tmp.path().join("dirty_mig.db");
    let dirty_url = format!("sqlite://{}?mode=rwc", dirty_path.display());
    let _ = DbPool::connect(&dirty_url).await.unwrap();
    {
        let pool = SqlitePool::connect(&dirty_url).await.unwrap();
        sqlx::query("UPDATE _sqlx_migrations SET success = 0 WHERE version = 1;")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    assert!(
        DbPool::connect(&dirty_url).await.is_err(),
        "SQLx debe rechazar una migración marcada como fallida (success=0)"
    );
}

#[tokio::test]
async fn maintenance_stress_and_exempt_endpoint_authorization() {
    // 1. Estrés concurrente: 64 tareas admitiendo, cancelaciones aleatorias y drenado simultáneo
    let gate = MaintenanceGate::new(None, None);
    let post_drain_admissions = Arc::new(AtomicUsize::new(0));
    let drained_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut handles = Vec::new();

    for i in 0..64usize {
        let g = Arc::clone(&gate);
        let post = Arc::clone(&post_drain_admissions);
        let df = Arc::clone(&drained_flag);
        handles.push(tokio::spawn(async move {
            for iter in 0..25usize {
                if let Some(_guard) = g.try_enter() {
                    if df.load(Ordering::Acquire) {
                        post.fetch_add(1, Ordering::Relaxed);
                    }
                    if (i + iter) % 7 == 0 {
                        tokio::time::sleep(Duration::from_millis(8)).await;
                    } else {
                        tokio::task::yield_now().await;
                    }
                }
            }
        }));
    }

    // Cancelar un subconjunto de tareas en vuelo mientras se activa el drenado
    tokio::time::sleep(Duration::from_millis(6)).await;
    for h in handles.iter().step_by(5) {
        h.abort();
    }

    let res = gate.enter_and_drain(Duration::from_secs(5)).await;
    assert_eq!(res, DrainResult::Drained);
    assert_eq!(gate.in_flight(), 0, "El drenado nunca puede finalizar con in_flight > 0");
    drained_flag.store(true, Ordering::Release);

    for h in handles {
        let _ = h.await;
    }
    assert_eq!(post_drain_admissions.load(Ordering::Relaxed), 0);
    assert_eq!(gate.in_flight(), 0);

    // 2. Autorización estricta en /api/admin/system/maintenance (endpoint exento de bloqueo)
    let tmp = TempDir::new().unwrap();
    let token_file = tmp.path().join("maintenance.token");
    let mut cfg = AppConfig::for_testing(tmp.path());
    cfg.maintenance_token_path = Some(token_file.clone());
    let (router, _state, _rx) = init_app(cfg).await.unwrap();
    let valid_token = std::fs::read_to_string(&token_file).unwrap();

    // Sin autenticación -> 401
    let r_unauth = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/admin/system/maintenance")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

    // Token válido pero desde IP NO loopback -> rechazado (401)
    let mut non_loopback = Request::builder()
        .uri("/api/admin/system/maintenance")
        .header("x-rep-maintenance-token", valid_token.trim())
        .body(Body::empty())
        .unwrap();
    non_loopback.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
        50000,
    )));
    let r_remote = router.clone().oneshot(non_loopback).await.unwrap();
    assert_eq!(
        r_remote.status(),
        StatusCode::UNAUTHORIZED,
        "El token local de mantenimiento solo debe aceptarse desde loopback"
    );

    // Token incorrecto desde loopback -> rechazado (401)
    let mut bad_tok = Request::builder()
        .uri("/api/admin/system/maintenance")
        .header("x-rep-maintenance-token", "00000000000000000000000000000000")
        .body(Body::empty())
        .unwrap();
    bad_tok.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        50002,
    )));
    let r_bad = router.oneshot(bad_tok).await.unwrap();
    assert_eq!(r_bad.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn p1_security_jwt_algorithm_pinning_and_provisional_admin_blocked_from_maintenance() {
    use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
    use rep_server::security::jwt::{Claims, JwtService};

    // 1. JWT firmado con HS256 debe rechazarse cuando el servidor usa secreto >= 64 bytes (HS512)
    let long_secret = "a".repeat(64);
    let jwt_svc = JwtService::new(&long_secret, 3_600_000);
    let forged_claims = Claims {
        sub: "22".to_string(),
        user_id: 1,
        authorities: vec!["ADMIN".to_string()],
        iat: chrono::Utc::now().timestamp(),
        iat_ms: Some(chrono::Utc::now().timestamp_millis()),
        exp: chrono::Utc::now().timestamp() + 3600,
    };
    let hs256_token = encode(
        &Header::new(Algorithm::HS256),
        &forged_claims,
        &EncodingKey::from_secret(long_secret.as_bytes()),
    )
    .unwrap();
    assert!(
        jwt_svc.verify_token(&hs256_token).is_err(),
        "verify_token debe rechazar downgrade de algoritmo HS512 -> HS256"
    );

    // 2. Admin con debe_cambiar_contrasena=true NO puede controlar mantenimiento hasta cambiar clave
    let tmp = TempDir::new().unwrap();
    let cfg = AppConfig::for_testing(tmp.path());
    let (router, state, _rx) = init_app(cfg).await.unwrap();
    // Forzar debe_cambiar_contrasena = 1 en el admin inicial
    if let DbPool::Sqlite(pool) = &state.db {
        sqlx::query("UPDATE usuarios SET debe_cambiar_contrasena = 1 WHERE identificacion = '22'")
            .execute(pool)
            .await
            .unwrap();
    }
    let admin = rep_server::extractors::cargar_usuario_por_identificacion(&state.db, "22")
        .await
        .unwrap()
        .unwrap();
    let admin_jwt = state.jwt.generate_token(&admin).unwrap();

    let req = Request::builder()
        .uri("/api/admin/system/maintenance")
        .header("authorization", format!("Bearer {admin_jwt}"))
        .body(Body::empty())
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "Un admin con contraseña provisional no debe poder acceder al control de mantenimiento"
    );
}
