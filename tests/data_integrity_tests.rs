use rep_server::db::DbPool;
use tempfile::TempDir;

#[tokio::test]
async fn sqlite_concurrent_writes_fk_enforcement_and_wal_checkpoint() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("integrity.db");
    let db_url = format!("sqlite://{}?mode=rwc", db_path.display());

    let db = DbPool::connect(&db_url).await.expect("connect");
    let DbPool::Sqlite(pool) = &db else {
        panic!("expected sqlite pool");
    };

    // 1. Claves foráneas activas: insertar estudiante con curso inexistente debe fallar
    let orphan_res = sqlx::query(
        "INSERT INTO estudiantes (id, curso_id, estado) VALUES (9999, 8888, 'activo')",
    )
    .execute(pool)
    .await;
    assert!(
        orphan_res.is_err(),
        "PRAGMA foreign_keys=ON debe impedir registros huérfanos en estudiantes"
    );

    // 2. Escrituras concurrentes sobre la misma tabla (20 tareas simultáneas bajo WAL + busy_timeout)
    let mut handles = Vec::new();
    for i in 0..20usize {
        let p = pool.clone();
        handles.push(tokio::spawn(async move {
            sqlx::query("INSERT INTO materias (nombre) VALUES (?1)")
                .bind(format!("MateriaConcurrente-{i}"))
                .execute(&p)
                .await
                .expect("concurrent WAL insert must succeed without SQLITE_BUSY failure");
        }));
    }
    for h in handles {
        h.await.unwrap();
    }

    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM materias WHERE nombre LIKE 'MateriaConcurrente-%'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(total, 20);

    // 3. WAL checkpoint limpia y compacta el WAL sin errores
    db.checkpoint().await;
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check;")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(integrity.to_lowercase(), "ok");
}
