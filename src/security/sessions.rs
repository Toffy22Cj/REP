use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use dashmap::DashMap;
use rand::RngCore;
use std::time::{Duration, Instant};

const SESSION_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_SESSIONS: usize = 5_000;
pub const SESSION_COOKIE_NAME: &str = "JSESSIONID";

#[derive(Debug, Clone)]
pub struct AdminSession {
    pub user_id: i64,
    pub identificacion: String,
    pub last_seen: Instant,
}

/// Almacén de sesiones web concurrente sin bloqueos globales (`DashMap`).
/// Soporta rotación de ID al autenticar (protección contra fijación de sesión)
/// y expiración deslizante de 30 minutos.
pub struct SessionStore {
    sessions: DashMap<String, AdminSession>,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionStore {
    pub fn new() -> Self {
        Self {
            sessions: DashMap::new(),
        }
    }

    pub fn create(&self, user_id: i64, identificacion: String) -> String {
        if self.sessions.len() >= MAX_SESSIONS {
            self.purge_expired();
            if self.sessions.len() >= MAX_SESSIONS {
                self.sessions.clear();
            }
        }
        let mut bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let id = URL_SAFE_NO_PAD.encode(bytes);
        self.sessions.insert(
            id.clone(),
            AdminSession {
                user_id,
                identificacion,
                last_seen: Instant::now(),
            },
        );
        id
    }

    pub fn get_and_touch(&self, session_id: &str) -> Option<AdminSession> {
        let now = Instant::now();
        let mut entry = self.sessions.get_mut(session_id)?;
        if now.duration_since(entry.last_seen) > SESSION_TTL {
            drop(entry);
            self.sessions.remove(session_id);
            return None;
        }
        entry.last_seen = now;
        Some(entry.clone())
    }

    pub fn remove(&self, session_id: &str) {
        self.sessions.remove(session_id);
    }

    pub fn purge_expired(&self) {
        let now = Instant::now();
        self.sessions
            .retain(|_, v| now.duration_since(v.last_seen) <= SESSION_TTL);
    }

    /// Devuelve el número real de sesiones web administrativas no expiradas.
    pub fn active_count(&self) -> usize {
        self.purge_expired();
        self.sessions.len()
    }

    pub fn extract_cookie(cookie_header: &str) -> Option<String> {
        for part in cookie_header.split(';') {
            let trimmed = part.trim();
            if let Some(val) = trimmed.strip_prefix(&format!("{SESSION_COOKIE_NAME}=")) {
                let val = val.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
        None
    }

    pub fn build_set_cookie(session_id: &str) -> String {
        format!(
            "{SESSION_COOKIE_NAME}={session_id}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
            SESSION_TTL.as_secs()
        )
    }

    pub fn build_clear_cookie() -> String {
        format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0")
    }
}
