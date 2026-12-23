use base64::{Engine as _, engine::general_purpose::STANDARD};
use rand::RngCore;
use std::env;
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use uuid::Uuid;

/// Gestión del directorio de datos local `REP_HOME` (secretos con permisos 0600).
#[derive(Debug, Clone)]
pub struct RepHome {
    dir: PathBuf,
}

impl RepHome {
    pub fn from_env() -> Self {
        let dir = env::var("REP_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let home = env::var("HOME")
                    .or_else(|_| env::var("USERPROFILE"))
                    .unwrap_or_else(|_| ".".to_string());
                PathBuf::from(home).join(".rep")
            });
        Self::new(dir)
    }

    pub fn new(dir: PathBuf) -> Self {
        if let Err(e) = fs::create_dir_all(&dir) {
            tracing::warn!("No se pudo crear REP_HOME {}: {e}", dir.display());
        }
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Lee un archivo de texto en `REP_HOME` o lo crea con permisos 0600 en sistemas POSIX.
    pub fn read_or_create<F>(&self, filename: &str, generator: F) -> std::io::Result<String>
    where
        F: FnOnce() -> String,
    {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(filename);
        if path.exists() {
            let content = fs::read_to_string(&path)?.trim().to_string();
            if !content.is_empty() {
                return Ok(content);
            }
        }
        let value = generator();
        fs::write(&path, &value)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
        Ok(value)
    }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub host: IpAddr,
    pub port: u16,
    pub database_url: String,
    pub rep_home: RepHome,
    pub storage_dir: PathBuf,
    pub static_dir: PathBuf,
    pub jwt_secret: String,
    pub jwt_expiration_ms: u64,
    pub bcrypt_cost: u32,
    pub allowed_origins: Vec<String>,
    pub trust_proxy_headers: bool,
    pub admin_identificacion: String,
    pub admin_initial_password: Option<String>,
    pub login_max_intentos: u32,
    pub login_bloqueo_minutos: u64,
    pub api_per_minute: u32,
    pub max_file_size_bytes: usize,
    pub nota_minima_aprobatoria: f32,
    pub vencidas_cuentan_cero: bool,
    pub seed_demo: bool,
    pub version: String,
    pub descubrimiento_activo: bool,
    pub descubrimiento_puerto: u16,
    pub anuncio_puerto: u16,
    pub anuncio_intervalo_segundos: u64,
    pub red_nombre_default: Option<String>,
    pub hotspot_permitido: bool,
    pub mdns_activo: bool,
    pub maintenance_marker_path: Option<PathBuf>,
    pub maintenance_token_path: Option<PathBuf>,
}

impl AppConfig {
    pub fn from_env() -> Result<Self, String> {
        let _ = dotenvy::dotenv();
        let rep_home = RepHome::from_env();

        let host = parse_server_host(env::var("SERVER_HOST").ok().as_deref())?;
        let port = env_u16("SERVER_PORT", 8080);

        // Si DATABASE_URL está definida la usamos; si REP_PROFILE=local (o no hay DB_HOST),
        // usamos SQLite embebida en REP_HOME/datos/rep.db. Con DB_HOST usa MySQL.
        let database_url = if let Ok(url) = env::var("DATABASE_URL") {
            url
        } else if env::var("REP_PROFILE").as_deref() == Ok("local")
            || env::var("DB_HOST").map(|v| v.trim().is_empty()).unwrap_or(true)
        {
            let datos_dir = rep_home.dir().join("datos");
            let _ = fs::create_dir_all(&datos_dir);
            let db_path = datos_dir.join("rep.db");
            format!("sqlite://{}?mode=rwc", db_path.display())
        } else {
            let host = env::var("DB_HOST").unwrap_or_else(|_| "localhost".into());
            let db_port = env::var("DB_PORT").unwrap_or_else(|_| "3306".into());
            let name = env::var("DB_NAME").unwrap_or_else(|_| "colegio".into());
            let user = env::var("DB_USERNAME").unwrap_or_else(|_| "admin".into());
            let pass = env::var("DB_PASSWORD").unwrap_or_else(|_| "admin".into());
            format!("mysql://{user}:{pass}@{host}:{db_port}/{name}")
        };

        let storage_dir = env::var("STORAGE_DIR")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| rep_home.dir().join("uploads"));

        let static_dir = env::var("STATIC_DIR")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("static"));

        let jwt_secret = match env::var("JWT_SECRET").ok().filter(|v| !v.trim().is_empty()) {
            Some(s) => s,
            None => rep_home
                .read_or_create("jwt.secret", || {
                    let mut bytes = [0u8; 48];
                    rand::rngs::OsRng.fill_bytes(&mut bytes);
                    STANDARD.encode(bytes)
                })
                .map_err(|e| format!("No se pudo inicializar jwt.secret: {e}"))?,
        };
        if jwt_secret.len() < 32 {
            return Err(format!(
                "JWT_SECRET debe tener al menos 32 bytes (tiene {})",
                jwt_secret.len()
            ));
        }

        let allowed_origins = env::var("ALLOWED_ORIGINS")
            .unwrap_or_else(|_| "http://localhost:3000,http://localhost:8080".into())
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let max_file_size_bytes = parse_size_bytes(
            &env::var("MAX_FILE_SIZE").unwrap_or_else(|_| "25MB".into()),
            25 * 1024 * 1024,
        );

        Ok(Self {
            host,
            port,
            database_url,
            rep_home,
            storage_dir,
            static_dir,
            jwt_secret,
            jwt_expiration_ms: env_u64("JWT_EXPIRATION_MS", 86_400_000),
            bcrypt_cost: env_u32("BCRYPT_COST", 10).clamp(4, 14),
            allowed_origins,
            trust_proxy_headers: env_bool("TRUST_PROXY_HEADERS", false),
            admin_identificacion: env::var("ADMIN_IDENTIFICACION")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "22".into()),
            admin_initial_password: env::var("ADMIN_INITIAL_PASSWORD")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            login_max_intentos: env_u32("LOGIN_MAX_INTENTOS", 5),
            login_bloqueo_minutos: env_u64("LOGIN_BLOQUEO_MINUTOS", 15),
            api_per_minute: env_u32("API_RATE_LIMIT_PER_MIN", 100),
            max_file_size_bytes,
            nota_minima_aprobatoria: env::var("NOTA_MINIMA_APROBATORIA")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(3.0),
            vencidas_cuentan_cero: env_bool("VENCIDAS_CUENTAN_CERO", true),
            seed_demo: env_bool("SEED_DEMO", false),
            version: env!("CARGO_PKG_VERSION").to_string(),
            descubrimiento_activo: env_bool("REP_DESCUBRIMIENTO", true),
            descubrimiento_puerto: env_u16("REP_DESCUBRIMIENTO_PUERTO", 47800),
            anuncio_puerto: env_u16("REP_ANUNCIO_PUERTO", 47801),
            anuncio_intervalo_segundos: env_u64("REP_ANUNCIO_INTERVALO", 5),
            red_nombre_default: env::var("REP_NOMBRE")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            hotspot_permitido: env_bool("REP_HOTSPOT", true),
            mdns_activo: env_bool("REP_MDNS", true),
            maintenance_marker_path: env::var("REP_MAINTENANCE_FILE")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    let run_dir = PathBuf::from("/run/rep");
                    if run_dir.exists() {
                        Some(run_dir.join("maintenance.json"))
                    } else {
                        None
                    }
                }),
            maintenance_token_path: env::var("REP_MAINTENANCE_TOKEN_FILE")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    let run_dir = PathBuf::from("/run/rep");
                    if run_dir.exists() {
                        Some(run_dir.join("maintenance.token"))
                    } else {
                        None
                    }
                }),
        })
    }

    /// Configuración aislada determinista para pruebas automatizadas (SQLite en memoria).
    pub fn for_testing(temp_dir: &Path) -> Self {
        let rep_home = RepHome::new(temp_dir.join("rep-home"));
        let storage_dir = temp_dir.join("uploads");
        let _ = fs::create_dir_all(&storage_dir);
        Self {
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 8080,
            database_url: "sqlite::memory:".to_string(),
            rep_home,
            storage_dir,
            static_dir: PathBuf::from("static"),
            jwt_secret: "clave-secreta-de-pruebas-con-mas-de-32-caracteres-1234567890".to_string(),
            jwt_expiration_ms: 86_400_000,
            bcrypt_cost: 10,
            allowed_origins: vec![
                "http://localhost:3000".into(),
                "http://localhost:8080".into(),
            ],
            trust_proxy_headers: false,
            admin_identificacion: "22".into(),
            admin_initial_password: Some("AdminTest123".into()),
            login_max_intentos: 5,
            login_bloqueo_minutos: 15,
            api_per_minute: 1000,
            max_file_size_bytes: 25 * 1024 * 1024,
            nota_minima_aprobatoria: 3.0,
            vencidas_cuentan_cero: true,
            seed_demo: false,
            version: env!("CARGO_PKG_VERSION").to_string(),
            descubrimiento_activo: false,
            descubrimiento_puerto: 0,
            anuncio_puerto: 0,
            anuncio_intervalo_segundos: 60,
            red_nombre_default: Some("Servidor de pruebas".into()),
            hotspot_permitido: false,
            mdns_activo: false,
            maintenance_marker_path: Some(temp_dir.join("maintenance.json")),
            maintenance_token_path: Some(temp_dir.join("maintenance.token")),
        }
    }

    pub fn load_or_create_server_id(&self) -> String {
        self.rep_home
            .read_or_create("servidor.id", || Uuid::new_v4().to_string())
            .unwrap_or_else(|_| Uuid::new_v4().to_string())
    }
}

fn env_bool(key: &str, default: bool) -> bool {
    env::var(key)
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
        .unwrap_or(default)
}

fn env_u16(key: &str, default: u16) -> u16 {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

fn env_u32(key: &str, default: u32) -> u32 {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

fn env_u64(key: &str, default: u64) -> u64 {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

pub fn parse_server_host(raw: Option<&str>) -> Result<IpAddr, String> {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    };
    if s.eq_ignore_ascii_case("localhost") {
        return Ok(IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
    IpAddr::from_str(s).map_err(|_| {
        format!(
            "SERVER_HOST inválido ('{s}'): use una dirección IP válida (p. ej. 0.0.0.0 o 127.0.0.1)"
        )
    })
}

pub fn parse_size_bytes(raw: &str, default: usize) -> usize {
    let s = raw.trim().to_ascii_uppercase();
    if let Some(num) = s.strip_suffix("MB") {
        num.trim().parse::<usize>().map(|v| v * 1024 * 1024).unwrap_or(default)
    } else if let Some(num) = s.strip_suffix("KB") {
        num.trim().parse::<usize>().map(|v| v * 1024).unwrap_or(default)
    } else if let Some(num) = s.strip_suffix('B') {
        num.trim().parse::<usize>().unwrap_or(default)
    } else {
        s.parse::<usize>().unwrap_or(default)
    }
}
