use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use sqlx::{
    MySqlPool, Row, SqlitePool,
    mysql::{MySqlPoolOptions, MySqlRow},
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous},
};
use std::str::FromStr;

const MYSQL_INIT_SQL: &str = include_str!("../migrations/mysql/0001_init.sql");

static SQLITE_MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations/sqlite");

/// Tablas exactas definidas en `migrations/sqlite/0001_init.sql` para adopción segura
/// de bases de datos SQLite preexistentes hacia `_sqlx_migrations`.
const BASELINE_SQLITE_TABLES: &[&str] = &[
    "actividades",
    "asistencias",
    "audit_logs",
    "bloques_horario",
    "calificaciones",
    "cursos",
    "estudiantes",
    "materias",
    "notificaciones",
    "opciones",
    "periodos_academicos",
    "preguntas",
    "profesor_materia",
    "profesores",
    "recursos",
    "respuestas_estudiante",
    "respuestas_pregunta",
    "usuarios",
];

/// Índices exactos definidos en `migrations/sqlite/0001_init.sql`.
const BASELINE_SQLITE_INDEXES: &[&str] = &[
    "idx_actividades_fecha",
    "idx_actividades_pm",
    "idx_asistencias_est",
    "idx_asistencias_pm_fecha",
    "idx_audit_timestamp",
    "idx_bloque_asignacion",
    "idx_bloque_dia",
    "idx_estudiantes_curso",
    "idx_opciones_pregunta",
    "idx_periodo_fechas",
    "idx_pm_curso",
    "idx_pm_materia",
    "idx_pm_profesor",
    "idx_preguntas_actividad",
    "idx_recursos_pm",
    "idx_respuesta_actividad",
    "idx_respuesta_estudiante",
    "idx_respuestas_pregunta_preg",
    "idx_respuestas_pregunta_re",
];

/// Claves foráneas mínimas verificadas vía `PRAGMA foreign_key_list` antes de adoptar línea base.
const BASELINE_REQUIRED_FKS: &[(&str, &str)] = &[
    ("estudiantes", "cursos"),
    ("profesor_materia", "profesores"),
    ("profesor_materia", "materias"),
    ("profesor_materia", "cursos"),
    ("actividades", "profesor_materia"),
    ("calificaciones", "estudiantes"),
    ("calificaciones", "actividades"),
    ("bloques_horario", "profesor_materia"),
];

/// Columnas obligatorias verificadas en tablas clave antes de registrar línea base SQLx.
const BASELINE_REQUIRED_COLUMNS: &[(&str, &[&str])] = &[
    (
        "usuarios",
        &[
            "id",
            "nombre",
            "apellido",
            "correo",
            "identificacion",
            "rol",
            "activo",
            "debe_cambiar_contrasena",
        ],
    ),
    ("estudiantes", &["id", "curso_id"]),
    (
        "profesor_materia",
        &["id", "profesor_id", "materia_id", "curso_id"],
    ),
    (
        "actividades",
        &["id", "profesor_materia_id", "titulo", "fecha_entrega"],
    ),
    (
        "bloques_horario",
        &["id", "profesor_materia_id", "dia", "hora_inicio", "hora_fin"],
    ),
    (
        "periodos_academicos",
        &["id", "anio", "numero", "porcentaje"],
    ),
    (
        "calificaciones",
        &["id", "estudiante_id", "actividad_id", "puntuacion"],
    ),
];

/// Pool unificado de base de datos:
/// - **SQLite** (modo embebido local con WAL + caché de 64MB y `:memory:` para tests).
/// - **MySQL** (compatible con bases de datos de producción existentes del sistema Java).
#[derive(Clone)]
pub enum DbPool {
    Sqlite(SqlitePool),
    MySql(MySqlPool),
}

pub enum DbRow {
    Sqlite(SqliteRow),
    MySql(MySqlRow),
}

#[derive(Debug, Clone, Copy)]
pub struct DbExecResult {
    pub rows_affected: u64,
    pub last_insert_id: i64,
}

impl DbPool {
    pub async fn connect(database_url: &str) -> Result<Self, sqlx::Error> {
        if database_url.starts_with("mysql://") {
            let pool = MySqlPoolOptions::new()
                .max_connections(20)
                .min_connections(2)
                .connect(database_url)
                .await?;
            let db = Self::MySql(pool);
            db.run_migrations().await?;
            Ok(db)
        } else {
            let is_memory = database_url.contains(":memory:");
            let mut opts = SqliteConnectOptions::from_str(database_url)?
                .create_if_missing(true)
                .foreign_keys(true)
                .busy_timeout(std::time::Duration::from_secs(5));
            if !is_memory {
                opts = opts
                    .journal_mode(SqliteJournalMode::Wal)
                    .synchronous(SqliteSynchronous::Normal);
            }
            // En SQLite :memory:, limitar a 1 conexión evita bases de datos distintas por conexión.
            let max_conns = if is_memory { 1 } else { 8 };
            let pool = SqlitePoolOptions::new()
                .max_connections(max_conns)
                .connect_with(opts)
                .await?;
            if !is_memory {
                let _ = sqlx::query("PRAGMA cache_size = -64000;")
                    .execute(&pool)
                    .await;
                let _ = sqlx::query("PRAGMA temp_store = MEMORY;")
                    .execute(&pool)
                    .await;
            }
            let db = Self::Sqlite(pool);
            db.run_migrations().await?;
            Ok(db)
        }
    }

    pub async fn run_migrations(&self) -> Result<(), sqlx::Error> {
        match self {
            DbPool::Sqlite(pool) => {
                adopt_pre_sqlx_sqlite_if_needed(pool).await?;
                SQLITE_MIGRATOR.run(pool).await.map_err(sqlx::Error::from)?;
            }
            DbPool::MySql(pool) => {
                for stmt in split_sql_statements(MYSQL_INIT_SQL) {
                    sqlx::query(stmt).execute(pool).await?;
                }
            }
        }
        Ok(())
    }

    pub async fn ping(&self) -> Result<(), sqlx::Error> {
        match self {
            DbPool::Sqlite(p) => {
                sqlx::query("SELECT 1").execute(p).await?;
            }
            DbPool::MySql(p) => {
                sqlx::query("SELECT 1").execute(p).await?;
            }
        }
        Ok(())
    }

    /// Compacta y vacía el archivo WAL en SQLite (`PRAGMA wal_checkpoint(TRUNCATE)`),
    /// garantizando consistencia en disco y reduciendo la huella de almacenamiento.
    pub async fn checkpoint(&self) {
        if let DbPool::Sqlite(p) = self
            && let Err(e) = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE);")
                .execute(p)
                .await
        {
            tracing::warn!("No se pudo ejecutar wal_checkpoint(TRUNCATE): {e}");
        }
    }
}

/// Adopta de forma segura una base SQLite creada por la implementación previa a SQLx:
/// - Si ya existe `_sqlx_migrations`, no hace nada (delega validación y migraciones a SQLx).
/// - Si la base está vacía, no hace nada (SQLx aplicará desde `0001_init.sql`).
/// - Si existen tablas sin `_sqlx_migrations`, valida `PRAGMA integrity_check`, coincidencia
///   exacta de las 18 tablas de `0001_init.sql` y columnas obligatorias. Rechaza esquemas
///   parciales o desconocidos sin modificar datos ni insertar registros artificiales.
async fn adopt_pre_sqlx_sqlite_if_needed(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let has_sqlx: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_one(pool)
    .await?;
    if has_sqlx > 0 {
        return Ok(());
    }

    let existing_tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .fetch_all(pool)
    .await?;

    if existing_tables.is_empty() {
        return Ok(());
    }

    // 1. Integridad física de la BD antes de adoptar
    let integrity: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check;")
        .fetch_all(pool)
        .await?;
    if integrity.len() != 1 || !integrity[0].eq_ignore_ascii_case("ok") {
        return Err(sqlx::Error::Protocol(format!(
            "Adopción SQLx abortada: PRAGMA integrity_check falló ({})",
            integrity.join("; ")
        )));
    }

    // 2. Coincidencia exacta con las 18 tablas de 0001_init.sql (rechaza esquemas parciales o desconocidos)
    let expected: std::collections::BTreeSet<&str> =
        BASELINE_SQLITE_TABLES.iter().copied().collect();
    let actual: std::collections::BTreeSet<&str> =
        existing_tables.iter().map(String::as_str).collect();

    if actual != expected {
        let missing: Vec<&str> = expected.difference(&actual).copied().collect();
        let unknown: Vec<&str> = actual.difference(&expected).copied().collect();
        return Err(sqlx::Error::Protocol(format!(
            "Adopción SQLx rechazada: esquema incompatible (tablas faltantes: [{}], tablas desconocidas: [{}])",
            missing.join(", "),
            unknown.join(", ")
        )));
    }

    // 3. Verificación de columnas clave en tablas principales
    for (table, req_cols) in BASELINE_REQUIRED_COLUMNS {
        let pragma_sql = format!("PRAGMA table_info(\"{table}\");");
        let rows = sqlx::query(&pragma_sql).fetch_all(pool).await?;
        let present: std::collections::HashSet<String> = rows
            .into_iter()
            .filter_map(|r| r.try_get::<String, _>("name").ok())
            .collect();
        for col in *req_cols {
            if !present.contains(*col) {
                return Err(sqlx::Error::Protocol(format!(
                    "Adopción SQLx rechazada: falta columna obligatoria '{col}' en tabla '{table}'"
                )));
            }
        }
    }

    // 4. Verificación de índices esperados de 0001_init.sql
    let existing_indexes: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'index' AND name NOT LIKE 'sqlite_autoindex_%' ORDER BY name",
    )
    .fetch_all(pool)
    .await?;
    let expected_idx: std::collections::BTreeSet<&str> =
        BASELINE_SQLITE_INDEXES.iter().copied().collect();
    let actual_idx: std::collections::BTreeSet<&str> =
        existing_indexes.iter().map(String::as_str).collect();
    let missing_idx: Vec<&str> = expected_idx.difference(&actual_idx).copied().collect();
    if !missing_idx.is_empty() {
        return Err(sqlx::Error::Protocol(format!(
            "Adopción SQLx rechazada: faltan índices obligatorios de 0001_init.sql: [{}]",
            missing_idx.join(", ")
        )));
    }

    // 5. Verificación de restricciones de claves foráneas (estructura + datos consistentes)
    for (table, ref_table) in BASELINE_REQUIRED_FKS {
        let pragma_sql = format!("PRAGMA foreign_key_list(\"{table}\");");
        let rows = sqlx::query(&pragma_sql).fetch_all(pool).await?;
        let has_ref = rows.into_iter().any(|r| {
            r.try_get::<String, _>("table")
                .map(|t| t == *ref_table)
                .unwrap_or(false)
        });
        if !has_ref {
            return Err(sqlx::Error::Protocol(format!(
                "Adopción SQLx rechazada: falta clave foránea obligatoria {table} -> {ref_table}"
            )));
        }
    }
    let fk_violations = sqlx::query("PRAGMA foreign_key_check;")
        .fetch_all(pool)
        .await?;
    if !fk_violations.is_empty() {
        return Err(sqlx::Error::Protocol(format!(
            "Adopción SQLx rechazada: existen {} violaciones de clave foránea en la BD",
            fk_violations.len()
        )));
    }

    // 6. Obtener versión, descripción y checksum SHA-384 oficiales de la migración 1 desde SQLITE_MIGRATOR
    let baseline = SQLITE_MIGRATOR
        .iter()
        .find(|m| m.version == 1)
        .ok_or_else(|| {
            sqlx::Error::Protocol(
                "No se encontró la migración base versión 1 en SQLITE_MIGRATOR".into(),
            )
        })?;

    // 5. Registrar línea base transaccionalmente usando el esquema oficial de SQLx
    let mut tx = pool.begin().await?;
    sqlx::query(
        r#"
        CREATE TABLE _sqlx_migrations (
            version BIGINT PRIMARY KEY,
            description TEXT NOT NULL,
            installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            success BOOLEAN NOT NULL,
            checksum BLOB NOT NULL,
            execution_time BIGINT NOT NULL
        );
        "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES (?1, ?2, 1, ?3, 0)",
    )
    .bind(baseline.version)
    .bind(baseline.description.as_ref())
    .bind(baseline.checksum.as_ref())
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    tracing::info!(
        "Base SQLite preexistente adoptada en _sqlx_migrations (versión base={}, descripción='{}')",
        baseline.version,
        baseline.description
    );
    Ok(())
}

fn split_sql_statements(sql: &str) -> Vec<&str> {
    sql.split(';')
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.lines()
                    .any(|line| !line.trim().is_empty() && !line.trim().starts_with("--"))
        })
        .collect()
}

/// Adapta comillas de identificadores ANSI (`"contraseña"`) a backticks para MySQL.
pub fn adapt_mysql_sql(sql: &str) -> std::borrow::Cow<'_, str> {
    if sql.contains("\"contraseña\"") {
        std::borrow::Cow::Owned(sql.replace("\"contraseña\"", "`contraseña`"))
    } else {
        std::borrow::Cow::Borrowed(sql)
    }
}

impl DbRow {
    pub fn get_i64(&self, col: &str) -> i64 {
        match self {
            DbRow::Sqlite(r) => r.try_get::<i64, _>(col).unwrap_or(0),
            DbRow::MySql(r) => r
                .try_get::<i64, _>(col)
                .or_else(|_| r.try_get::<i32, _>(col).map(i64::from))
                .or_else(|_| r.try_get::<u64, _>(col).map(|v| v as i64))
                .unwrap_or(0),
        }
    }

    pub fn get_opt_i64(&self, col: &str) -> Option<i64> {
        match self {
            DbRow::Sqlite(r) => r.try_get::<Option<i64>, _>(col).ok().flatten(),
            DbRow::MySql(r) => r
                .try_get::<Option<i64>, _>(col)
                .ok()
                .flatten()
                .or_else(|| r.try_get::<Option<i32>, _>(col).ok().flatten().map(i64::from)),
        }
    }

    pub fn get_i32(&self, col: &str) -> i32 {
        self.get_opt_i32(col).unwrap_or(0)
    }

    pub fn get_opt_i32(&self, col: &str) -> Option<i32> {
        match self {
            DbRow::Sqlite(r) => r.try_get::<Option<i32>, _>(col).ok().flatten(),
            DbRow::MySql(r) => r.try_get::<Option<i32>, _>(col).ok().flatten(),
        }
    }

    pub fn get_f64(&self, col: &str) -> f64 {
        self.get_opt_f64(col).unwrap_or(0.0)
    }

    pub fn get_opt_f64(&self, col: &str) -> Option<f64> {
        match self {
            DbRow::Sqlite(r) => r
                .try_get::<Option<f64>, _>(col)
                .ok()
                .flatten()
                .or_else(|| r.try_get::<Option<f32>, _>(col).ok().flatten().map(f64::from)),
            DbRow::MySql(r) => r
                .try_get::<Option<f64>, _>(col)
                .ok()
                .flatten()
                .or_else(|| r.try_get::<Option<f32>, _>(col).ok().flatten().map(f64::from)),
        }
    }

    pub fn get_opt_f32(&self, col: &str) -> Option<f32> {
        self.get_opt_f64(col).map(|v| v as f32)
    }

    pub fn get_bool(&self, col: &str) -> bool {
        self.get_opt_bool(col).unwrap_or(false)
    }

    pub fn get_opt_bool(&self, col: &str) -> Option<bool> {
        match self {
            DbRow::Sqlite(r) => r
                .try_get::<Option<bool>, _>(col)
                .ok()
                .flatten()
                .or_else(|| r.try_get::<Option<i64>, _>(col).ok().flatten().map(|v| v != 0)),
            DbRow::MySql(r) => r
                .try_get::<Option<bool>, _>(col)
                .ok()
                .flatten()
                .or_else(|| r.try_get::<Option<i8>, _>(col).ok().flatten().map(|v| v != 0)),
        }
    }

    pub fn get_string(&self, col: &str) -> String {
        self.get_opt_string(col).unwrap_or_default()
    }

    pub fn get_opt_string(&self, col: &str) -> Option<String> {
        match self {
            DbRow::Sqlite(r) => r.try_get::<Option<String>, _>(col).ok().flatten(),
            DbRow::MySql(r) => r.try_get::<Option<String>, _>(col).ok().flatten(),
        }
    }

    pub fn get_opt_date(&self, col: &str) -> Option<NaiveDate> {
        match self {
            DbRow::Sqlite(r) => r
                .try_get::<Option<NaiveDate>, _>(col)
                .ok()
                .flatten()
                .or_else(|| {
                    r.try_get::<Option<String>, _>(col)
                        .ok()
                        .flatten()
                        .and_then(|s| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok())
                }),
            DbRow::MySql(r) => r.try_get::<Option<NaiveDate>, _>(col).ok().flatten(),
        }
    }

    pub fn get_date(&self, col: &str) -> NaiveDate {
        self.get_opt_date(col)
            .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap())
    }

    pub fn get_opt_datetime(&self, col: &str) -> Option<NaiveDateTime> {
        match self {
            DbRow::Sqlite(r) => r
                .try_get::<Option<NaiveDateTime>, _>(col)
                .ok()
                .flatten()
                .or_else(|| {
                    r.try_get::<Option<String>, _>(col)
                        .ok()
                        .flatten()
                        .and_then(|s| parse_datetime_flexible(&s))
                }),
            DbRow::MySql(r) => r.try_get::<Option<NaiveDateTime>, _>(col).ok().flatten(),
        }
    }

    pub fn get_opt_time(&self, col: &str) -> Option<NaiveTime> {
        match self {
            DbRow::Sqlite(r) => r
                .try_get::<Option<NaiveTime>, _>(col)
                .ok()
                .flatten()
                .or_else(|| {
                    r.try_get::<Option<String>, _>(col)
                        .ok()
                        .flatten()
                        .and_then(|s| parse_time_flexible(&s))
                }),
            DbRow::MySql(r) => r.try_get::<Option<NaiveTime>, _>(col).ok().flatten(),
        }
    }

    pub fn get_time(&self, col: &str) -> NaiveTime {
        self.get_opt_time(col)
            .unwrap_or_else(|| NaiveTime::from_hms_opt(0, 0, 0).unwrap())
    }
}

pub fn parse_datetime_flexible(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(dt);
        }
    }
    None
}

pub fn parse_time_flexible(s: &str) -> Option<NaiveTime> {
    let s = s.trim();
    for fmt in ["%H:%M:%S%.f", "%H:%M:%S", "%H:%M"] {
        if let Ok(t) = NaiveTime::parse_from_str(s, fmt) {
            return Some(t);
        }
    }
    None
}

#[macro_export]
macro_rules! db_fetch_all {
    ($pool:expr, $sql:expr $(, $arg:expr)* $(,)?) => {{
        match $pool {
            $crate::db::DbPool::Sqlite(p) => {
                sqlx::query($sql)$(.bind($arg))*
                    .fetch_all(p)
                    .await
                    .map(|rows| rows.into_iter().map($crate::db::DbRow::Sqlite).collect::<Vec<_>>())
            }
            $crate::db::DbPool::MySql(p) => {
                let adapted = $crate::db::adapt_mysql_sql($sql).into_owned();
                sqlx::query(&adapted)$(.bind($arg))*
                    .fetch_all(p)
                    .await
                    .map(|rows| rows.into_iter().map($crate::db::DbRow::MySql).collect::<Vec<_>>())
            }
        }
    }};
}

#[macro_export]
macro_rules! db_fetch_optional {
    ($pool:expr, $sql:expr $(, $arg:expr)* $(,)?) => {{
        match $pool {
            $crate::db::DbPool::Sqlite(p) => {
                sqlx::query($sql)$(.bind($arg))*
                    .fetch_optional(p)
                    .await
                    .map(|row| row.map($crate::db::DbRow::Sqlite))
            }
            $crate::db::DbPool::MySql(p) => {
                let adapted = $crate::db::adapt_mysql_sql($sql).into_owned();
                sqlx::query(&adapted)$(.bind($arg))*
                    .fetch_optional(p)
                    .await
                    .map(|row| row.map($crate::db::DbRow::MySql))
            }
        }
    }};
}

#[macro_export]
macro_rules! db_fetch_one {
    ($pool:expr, $sql:expr $(, $arg:expr)* $(,)?) => {{
        match $pool {
            $crate::db::DbPool::Sqlite(p) => {
                sqlx::query($sql)$(.bind($arg))*
                    .fetch_one(p)
                    .await
                    .map($crate::db::DbRow::Sqlite)
            }
            $crate::db::DbPool::MySql(p) => {
                let adapted = $crate::db::adapt_mysql_sql($sql).into_owned();
                sqlx::query(&adapted)$(.bind($arg))*
                    .fetch_one(p)
                    .await
                    .map($crate::db::DbRow::MySql)
            }
        }
    }};
}

#[macro_export]
macro_rules! db_execute {
    ($pool:expr, $sql:expr $(, $arg:expr)* $(,)?) => {{
        match $pool {
            $crate::db::DbPool::Sqlite(p) => {
                sqlx::query($sql)$(.bind($arg))*
                    .execute(p)
                    .await
                    .map(|res| $crate::db::DbExecResult {
                        rows_affected: res.rows_affected(),
                        last_insert_id: res.last_insert_rowid(),
                    })
            }
            $crate::db::DbPool::MySql(p) => {
                let adapted = $crate::db::adapt_mysql_sql($sql).into_owned();
                sqlx::query(&adapted)$(.bind($arg))*
                    .execute(p)
                    .await
                    .map(|res| $crate::db::DbExecResult {
                        rows_affected: res.rows_affected(),
                        last_insert_id: res.last_insert_id() as i64,
                    })
            }
        }
    }};
}
