use crate::db::DbPool;
use crate::error::AppResult;
use crate::models::AuditLogJson;
use crate::{db_execute, db_fetch_all};
use chrono::Local;

pub async fn registrar(
    db: &DbPool,
    username: &str,
    action: &str,
    details: &str,
) {
    let now = Local::now().naive_local();
    let res = db_execute!(
        db,
        "INSERT INTO audit_logs (username, action, details, timestamp) VALUES (?, ?, ?, ?)",
        username,
        action,
        details,
        now
    );
    if let Err(e) = res {
        tracing::warn!("No se pudo registrar auditoría ({action}): {e}");
    }
}

pub async fn listar(db: &DbPool, limite: i32) -> AppResult<Vec<AuditLogJson>> {
    let tamano = limite.clamp(1, 5000) as i64;
    let rows = db_fetch_all!(
        db,
        "SELECT id, username, action, details, timestamp FROM audit_logs ORDER BY timestamp DESC, id DESC LIMIT ?",
        tamano
    )?;
    Ok(rows
        .into_iter()
        .map(|r| AuditLogJson {
            id: r.get_i64("id"),
            username: r.get_string("username"),
            action: r.get_string("action"),
            details: r.get_opt_string("details").unwrap_or_default(),
            timestamp: r
                .get_opt_datetime("timestamp")
                .unwrap_or_else(|| Local::now().naive_local()),
        })
        .collect())
}
