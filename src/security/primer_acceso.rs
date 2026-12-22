use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct CredencialProvisional {
    pub identificacion: String,
    pub contrasena: String,
}

#[derive(Default)]
struct EstadoPrimerAcceso {
    pendiente: Option<CredencialProvisional>,
    mostrada: bool,
}

/// Contraseña provisional del administrador inicial, únicamente en memoria.
/// Se revela una sola vez al navegador abierto en el propio equipo servidor (loopback).
#[derive(Default)]
pub struct PrimerAccesoService {
    estado: Mutex<EstadoPrimerAcceso>,
}

impl PrimerAccesoService {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn registrar(&self, identificacion: String, contrasena: String) {
        let mut g = self.estado.lock().expect("lock primer_acceso");
        g.pendiente = Some(CredencialProvisional {
            identificacion,
            contrasena,
        });
        g.mostrada = false;
    }

    pub fn revelar_una_vez(&self) -> Option<CredencialProvisional> {
        let mut g = self.estado.lock().expect("lock primer_acceso");
        if g.pendiente.is_none() || g.mostrada {
            return None;
        }
        g.mostrada = true;
        g.pendiente.clone()
    }

    pub fn pendiente(&self) -> bool {
        let g = self.estado.lock().expect("lock primer_acceso");
        g.pendiente.is_some()
    }

    pub fn ya_mostrada(&self) -> bool {
        let g = self.estado.lock().expect("lock primer_acceso");
        g.mostrada
    }

    pub fn olvidar(&self, identificacion: &str) {
        let mut g = self.estado.lock().expect("lock primer_acceso");
        if g.pendiente
            .as_ref()
            .is_some_and(|c| c.identificacion == identificacion)
        {
            g.pendiente = None;
        }
    }
}
