use rand::RngCore;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

const MAINTENANCE_BIT: u64 = 1u64 << 63;
const IN_FLIGHT_MASK: u64 = !MAINTENANCE_BIT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainResult {
    Drained,
    TimedOut { remaining: u64 },
}

/// Guardia RAII que garantiza la liberación del contador de peticiones en curso
/// ante retornos normales, errores, panics o cancelación de futuros Tokio.
pub struct InFlightGuard {
    gate: Arc<MaintenanceGate>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let prev = self.gate.state.fetch_sub(1, Ordering::AcqRel);
        if ((prev.wrapping_sub(1)) & IN_FLIGHT_MASK) == 0 {
            self.gate.drained_notify.notify_waiters();
        }
    }
}

/// Puerta de admisión y drenado atómica libre de condiciones de carrera.
///
/// Usa un único `AtomicU64` (bit 63 = modo mantenimiento, bits 0..62 = `in_flight_requests`)
/// para garantizar que ninguna petición nueva pueda ser admitida después de activar
/// mantenimiento y que `enter_and_drain` observe el drenado exacto a cero.
pub struct MaintenanceGate {
    state: AtomicU64,
    drained_notify: Notify,
    last_auth_activity_epoch_sec: AtomicI64,
    marker_path: Option<PathBuf>,
    local_token: Option<String>,
}

impl MaintenanceGate {
    pub fn new(marker_path: Option<PathBuf>, token_path: Option<PathBuf>) -> Arc<Self> {
        let marker_exists = marker_path.as_ref().is_some_and(|p| p.exists());
        let initial_state = if marker_exists {
            tracing::warn!(
                "Marcador de mantenimiento detectado al arrancar ({:?}); servidor iniciado en MODO MANTENIMIENTO",
                marker_path
            );
            MAINTENANCE_BIT
        } else {
            0
        };

        let local_token = token_path.as_deref().and_then(write_local_maintenance_token);

        Arc::new(Self {
            state: AtomicU64::new(initial_state),
            drained_notify: Notify::new(),
            last_auth_activity_epoch_sec: AtomicI64::new(0),
            marker_path,
            local_token,
        })
    }

    /// Intenta admitir una petición HTTP. Retorna `None` si el modo mantenimiento está activo.
    pub fn try_enter(self: &Arc<Self>) -> Option<InFlightGuard> {
        let mut cur = self.state.load(Ordering::Acquire);
        loop {
            if (cur & MAINTENANCE_BIT) != 0 {
                return None;
            }
            let next = cur.checked_add(1)?;
            if (next & MAINTENANCE_BIT) != 0 {
                return None;
            }
            match self.state.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(InFlightGuard {
                        gate: Arc::clone(self),
                    });
                }
                Err(actual) => cur = actual,
            }
        }
    }

    /// Activa el modo mantenimiento atómicamente y espera hasta que `in_flight == 0` o venza `timeout`.
    pub async fn enter_and_drain(&self, timeout: Duration) -> DrainResult {
        self.state.fetch_or(MAINTENANCE_BIT, Ordering::AcqRel);

        let drain_fut = async {
            loop {
                // Registrar la notificación ANTES de leer `in_flight()` evita notificaciones perdidas
                let notified = self.drained_notify.notified();
                if self.in_flight() == 0 {
                    return DrainResult::Drained;
                }
                notified.await;
            }
        };

        match tokio::time::timeout(timeout, drain_fut).await {
            Ok(res) => res,
            Err(_) => {
                let rem = self.in_flight();
                if rem == 0 {
                    DrainResult::Drained
                } else {
                    DrainResult::TimedOut { remaining: rem }
                }
            }
        }
    }

    /// Desactiva el modo mantenimiento (solo debe llamarse tras confirmar salud y retirar el marcador).
    pub fn exit_maintenance(&self) {
        self.state.fetch_and(!MAINTENANCE_BIT, Ordering::AcqRel);
    }

    pub fn is_maintenance(&self) -> bool {
        (self.state.load(Ordering::Acquire) & MAINTENANCE_BIT) != 0
    }

    pub fn in_flight(&self) -> u64 {
        self.state.load(Ordering::Acquire) & IN_FLIGHT_MASK
    }

    pub fn marker_present(&self) -> bool {
        self.marker_path.as_ref().is_some_and(|p| p.exists())
    }

    /// Registra actividad autenticada reciente (solo informativa; no se usa para drenado).
    pub fn record_authenticated_activity(&self) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if now > 0 {
            self.last_auth_activity_epoch_sec
                .store(now, Ordering::Relaxed);
        }
    }

    pub fn seconds_since_last_auth_activity(&self) -> Option<u64> {
        let last = self.last_auth_activity_epoch_sec.load(Ordering::Relaxed);
        if last <= 0 {
            return None;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(last);
        Some(now.saturating_sub(last) as u64)
    }

    /// Comparación en tiempo constante del token local efímero de mantenimiento.
    pub fn verify_local_token(&self, candidate: &str) -> bool {
        let Some(expected) = self.local_token.as_deref() else {
            return false;
        };
        let a = expected.as_bytes();
        let b = candidate.trim().as_bytes();
        if a.len() != b.len() || a.is_empty() {
            return false;
        }
        let mut diff = 0u8;
        for (x, y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        diff == 0
    }
}

fn write_local_maintenance_token(path: &Path) -> Option<String> {
    let parent = path.parent()?;
    if !parent.exists() {
        return None;
    }
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }

    let tmp = parent.join(format!(
        ".{}.tmp.{}",
        path.file_name()?.to_string_lossy(),
        std::process::id()
    ));
    if fs::write(&tmp, &hex).is_err() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o640));
    }
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o640));
    }
    Some(hex)
}
