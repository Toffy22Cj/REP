use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use sqlx::{
    MySqlPool, Row, SqlitePool,
    mysql::{MySqlPoolOptions, MySqlRow},
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous},
};
use std::str::FromStr;

const SQLITE_INIT_SQL: &str = include_str!("../migrations/sqlite/0001_init.sql");
const MYSQL_INIT_SQL: &str = include_str!("../migrations/mysql/0001_init.sql");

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
                for stmt in split_sql_statements(SQLITE_INIT_SQL) {
                    sqlx::query(stmt).execute(pool).await?;
                }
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
