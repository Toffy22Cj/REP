use dashmap::DashMap;
use std::time::{Duration, Instant};

const MAX_TRACKED_CLIENTS: usize = 10_000;

#[derive(Debug, Clone)]
struct Bucket {
    tokens: u32,
    capacity: u32,
    window: Duration,
    window_start: Instant,
}

impl Bucket {
    fn new(capacity: u32, window: Duration) -> Self {
        Self {
            tokens: capacity,
            capacity,
            window,
            window_start: Instant::now(),
        }
    }

    fn refresh(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.window_start) >= self.window {
            self.tokens = self.capacity;
            self.window_start = now;
        }
    }

    fn available(&mut self) -> u32 {
        self.refresh();
        self.tokens
    }

    fn consume_one(&mut self) -> bool {
        self.refresh();
        if self.tokens > 0 {
            self.tokens -= 1;
            true
        } else {
            false
        }
    }
}

/// Limitador de tasa concurrente (`DashMap`) acotado en memoria a 10.000 IPs.
/// Replica exactamente las reglas de Bucket4j:
/// - Login (`/api/auth/login`, `/admin/login`): solo los intentos FALLIDOS consumen cuota.
/// - API general (`/api/**`): 100 solicitudes/minuto por IP (configurable).
pub struct RateLimiter {
    login_buckets: DashMap<String, Bucket>,
    general_buckets: DashMap<String, Bucket>,
    login_capacity: u32,
    login_window: Duration,
    login_window_minutes: u64,
    api_capacity: u32,
}

impl RateLimiter {
    pub fn new(login_capacity: u32, login_window_minutes: u64, api_capacity: u32) -> Self {
        Self {
            login_buckets: DashMap::new(),
            general_buckets: DashMap::new(),
            login_capacity: login_capacity.max(1),
            login_window: Duration::from_secs(login_window_minutes.max(1) * 60),
            login_window_minutes: login_window_minutes.max(1),
            api_capacity: api_capacity.max(1),
        }
    }

    pub fn login_window_minutes(&self) -> u64 {
        self.login_window_minutes
    }

    /// Devuelve `true` si la IP tiene intentos de login disponibles (no consume todavía).
    pub fn is_login_allowed(&self, ip: &str) -> bool {
        if let Some(mut bucket) = self.login_buckets.get_mut(ip) {
            bucket.available() > 0
        } else {
            true
        }
    }

    /// Registra un intento FALLIDO de inicio de sesión consumiendo 1 token de la IP.
    pub fn record_failed_login(&self, ip: &str) {
        if !self.login_buckets.contains_key(ip) && self.login_buckets.len() >= MAX_TRACKED_CLIENTS {
            self.login_buckets.clear();
        }
        let mut entry = self
            .login_buckets
            .entry(ip.to_string())
            .or_insert_with(|| Bucket::new(self.login_capacity, self.login_window));
        entry.consume_one();
    }

    /// Consume 1 token del cubo general de API para la IP.
    pub fn try_consume_api(&self, ip: &str) -> bool {
        if !self.general_buckets.contains_key(ip)
            && self.general_buckets.len() >= MAX_TRACKED_CLIENTS
        {
            self.general_buckets.clear();
        }
        let mut entry = self
            .general_buckets
            .entry(ip.to_string())
            .or_insert_with(|| Bucket::new(self.api_capacity, Duration::from_secs(60)));
        entry.consume_one()
    }
}
