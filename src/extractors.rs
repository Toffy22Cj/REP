use crate::db::{DbPool, DbRow};
use crate::db_fetch_optional;
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{Rol, Sexo, TipoIdentificacion, UsuarioDb};
use crate::security::jwt::JwtService;
use crate::security::sessions::SessionStore;
use crate::state::AppState;
use axum::{
    extract::{FromRequest, FromRequestParts, Path, Query, Request},
    http::{HeaderMap, header, request::Parts},
};
use serde::de::DeserializeOwned;
use std::sync::Arc;

/// Carga un `UsuarioDb` completo desde la tabla `usuarios`.
pub async fn cargar_usuario_por_identificacion(
    db: &DbPool,
    identificacion: &str,
) -> AppResult<Option<UsuarioDb>> {
    let row = db_fetch_optional!(
        db,
        r#"SELECT id, nombre, apellido, correo, identificacion, tipo_identificacion,
                  "contraseña" AS contrasena_hash, rol, edad, creado_en, fecha_ingreso,
                  activo, credenciales_actualizadas_en, debe_cambiar_contrasena, sexo
           FROM usuarios WHERE identificacion = ?"#,
        identificacion
    )?;
    Ok(row.map(row_to_usuario))
}

pub async fn cargar_usuario_por_id(db: &DbPool, id: i64) -> AppResult<Option<UsuarioDb>> {
    let row = db_fetch_optional!(
        db,
        r#"SELECT id, nombre, apellido, correo, identificacion, tipo_identificacion,
                  "contraseña" AS contrasena_hash, rol, edad, creado_en, fecha_ingreso,
                  activo, credenciales_actualizadas_en, debe_cambiar_contrasena, sexo
           FROM usuarios WHERE id = ?"#,
        id
    )?;
    Ok(row.map(row_to_usuario))
}

pub fn row_to_usuario(r: DbRow) -> UsuarioDb {
    let rol = Rol::from_str_exact(&r.get_string("rol")).unwrap_or(Rol::ESTUDIANTE);
    let tipo_identificacion =
        TipoIdentificacion::from_str_exact(&r.get_string("tipo_identificacion"))
            .unwrap_or(TipoIdentificacion::CC);
    let sexo = r.get_opt_string("sexo").and_then(|s| Sexo::from_str_opt(&s));
    UsuarioDb {
        id: r.get_i64("id"),
        nombre: r.get_string("nombre"),
        apellido: r.get_string("apellido"),
        correo: r.get_string("correo"),
        identificacion: r.get_string("identificacion"),
        tipo_identificacion,
        contrasena_hash: r.get_string("contrasena_hash"),
        rol,
        edad: r.get_opt_i32("edad"),
        creado_en: r.get_opt_datetime("creado_en"),
        fecha_ingreso: r.get_opt_date("fecha_ingreso"),
        activo: r.get_bool("activo"),
        credenciales_actualizadas_en: r.get_opt_datetime("credenciales_actualizadas_en"),
        debe_cambiar_contrasena: r.get_opt_bool("debe_cambiar_contrasena").unwrap_or(false),
        sexo,
    }
}

/// Resuelve la IP del cliente respetando `trust_proxy_headers`.
pub fn resolve_client_ip(headers: &HeaderMap, peer_ip: Option<String>, trust_proxy: bool) -> String {
    if trust_proxy {
        if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
            && let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty()) {
                return first.to_string();
            }
        if let Some(xri) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
            let t = xri.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    peer_ip.unwrap_or_else(|| "127.0.0.1".to_string())
}

/// Autentica la petición desde `Authorization: Bearer <jwt>` o (si `allow_session`)
/// cookie `JSESSIONID`. Siempre recarga el rol y estado desde la base de datos.
pub async fn resolve_auth_user(
    state: &AppState,
    headers: &HeaderMap,
    path: &str,
    allow_session: bool,
) -> AppResult<Option<UsuarioDb>> {
    // 1. Bearer JWT (prioridad)
    if let Some(auth_val) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok())
        && let Some(token) = auth_val.strip_prefix("Bearer ") {
            let claims = state
                .jwt
                .verify_token(token.trim())
                .map_err(|e| e.with_path(path))?;
            let usuario = cargar_usuario_por_identificacion(&state.db, &claims.sub)
                .await?
                .ok_or_else(|| AppError::new(ErrorCode::TOKEN_INVALIDO).with_path(path))?;
            if !usuario.activo {
                return Err(AppError::with_message(
                    ErrorCode::TOKEN_INVALIDO,
                    "La cuenta está inactiva. Contacte al administrador",
                )
                .with_path(path));
            }
            if JwtService::token_anterior_al_cambio(&claims, &usuario) {
                return Err(AppError::with_message(
                    ErrorCode::TOKEN_INVALIDO,
                    "La contraseña de la cuenta cambió. Inicie sesión de nuevo",
                )
                .with_path(path));
            }
            return Ok(Some(usuario));
        }

    // 2. Cookie de sesión web JSESSIONID (solo en rutas admin)
    if allow_session
        && let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok())
            && let Some(sid) = SessionStore::extract_cookie(cookie_hdr)
                && let Some(sess) = state.sessions.get_and_touch(&sid)
                    && let Some(u) = cargar_usuario_por_id(&state.db, sess.user_id).await?
                        && u.activo {
                            return Ok(Some(u));
                        }

    Ok(None)
}

/// Comprueba si la ruta está exenta del bloqueo por contraseña provisional.
pub fn ruta_exenta_cambio_contrasena(path: &str) -> bool {
    !path.starts_with("/api/")
        || path.starts_with("/api/perfil")
        || path.starts_with("/api/admin/perfil")
        || path.starts_with("/api/auth/")
        || path.starts_with("/api/public/")
}

/// Extractor de usuario autenticado ya verificado por el middleware de seguridad.
#[derive(Debug, Clone)]
pub struct AuthUser(pub UsuarioDb);

impl FromRequestParts<Arc<AppState>> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let path = parts.uri.path().to_string();
        if let Some(u) = parts.extensions.get::<UsuarioDb>().cloned() {
            return Ok(AuthUser(u));
        }
        let allow_session = path.starts_with("/api/admin") || path.starts_with("/admin");
        let user = resolve_auth_user(state, &parts.headers, &path, allow_session)
            .await?
            .ok_or_else(|| AppError::new(ErrorCode::NO_AUTENTICADO).with_path(&path))?;
        if user.debe_cambiar_contrasena && !ruta_exenta_cambio_contrasena(&path) {
            return Err(AppError::new(ErrorCode::CAMBIO_CONTRASENA_OBLIGATORIO).with_path(&path));
        }
        Ok(AuthUser(user))
    }
}

/// Extractor tipado para rutas exclusivas de `ADMIN`.
#[derive(Debug, Clone)]
pub struct AdminUser(pub UsuarioDb);

impl FromRequestParts<Arc<AppState>> for AdminUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let path = parts.uri.path().to_string();
        let AuthUser(user) = AuthUser::from_request_parts(parts, state).await?;
        if user.rol != Rol::ADMIN {
            return Err(AppError::new(ErrorCode::ACCESO_DENEGADO).with_path(&path));
        }
        Ok(AdminUser(user))
    }
}

/// Extractor tipado para rutas exclusivas de `PROFESOR`.
#[derive(Debug, Clone)]
pub struct ProfesorUser(pub UsuarioDb);

impl FromRequestParts<Arc<AppState>> for ProfesorUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let path = parts.uri.path().to_string();
        let AuthUser(user) = AuthUser::from_request_parts(parts, state).await?;
        if user.rol != Rol::PROFESOR {
            return Err(AppError::new(ErrorCode::ACCESO_DENEGADO).with_path(&path));
        }
        Ok(ProfesorUser(user))
    }
}

/// Extractor tipado para rutas de `PROFESOR` o `ADMIN`.
#[derive(Debug, Clone)]
pub struct ProfesorOAdmin(pub UsuarioDb);

impl FromRequestParts<Arc<AppState>> for ProfesorOAdmin {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let path = parts.uri.path().to_string();
        let AuthUser(user) = AuthUser::from_request_parts(parts, state).await?;
        if !matches!(user.rol, Rol::PROFESOR | Rol::ADMIN) {
            return Err(AppError::new(ErrorCode::ACCESO_DENEGADO).with_path(&path));
        }
        Ok(ProfesorOAdmin(user))
    }
}

/// Extractor tipado para rutas de `ESTUDIANTE` o `ADMIN`.
#[derive(Debug, Clone)]
pub struct EstudianteOAdmin(pub UsuarioDb);

impl FromRequestParts<Arc<AppState>> for EstudianteOAdmin {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let path = parts.uri.path().to_string();
        let AuthUser(user) = AuthUser::from_request_parts(parts, state).await?;
        if !matches!(user.rol, Rol::ESTUDIANTE | Rol::ADMIN) {
            return Err(AppError::new(ErrorCode::ACCESO_DENEGADO).with_path(&path));
        }
        Ok(EstudianteOAdmin(user))
    }
}

/// Extractor JSON que convierte errores de sintaxis/tipo en `400 JSON_MALFORMADO`.
pub struct AppJson<T>(pub T);

impl<S, T> FromRequest<S> for AppJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let path = req.uri().path().to_string();
        match axum::Json::<T>::from_request(req, state).await {
            Ok(axum::Json(v)) => Ok(AppJson(v)),
            Err(_) => Err(AppError::new(ErrorCode::JSON_MALFORMADO).with_path(path)),
        }
    }
}

/// Extractor Query que devuelve `PARAMETRO_FALTANTE` o `PARAMETRO_INVALIDO` según corresponda.
pub struct AppQuery<T>(pub T);

impl<S, T> FromRequestParts<S> for AppQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let path = parts.uri.path().to_string();
        match Query::<T>::from_request_parts(parts, state).await {
            Ok(Query(v)) => Ok(AppQuery(v)),
            Err(err) => {
                let text = err.body_text();
                if let Some(idx) = text.find("missing field `") {
                    let rest = &text[idx + "missing field `".len()..];
                    let field = rest.split('`').next().unwrap_or("parametro");
                    return Err(AppError::detail_kv(
                        ErrorCode::PARAMETRO_FALTANTE,
                        Some(format!("Falta el parámetro obligatorio '{field}'")),
                        "parametro",
                        field,
                    )
                    .with_path(path));
                }
                Err(AppError::new(ErrorCode::PARAMETRO_INVALIDO).with_path(path))
            }
        }
    }
}

/// Extractor Path que devuelve `400 PARAMETRO_INVALIDO` en caso de tipo incorrecto.
pub struct AppPath<T>(pub T);

impl<S, T> FromRequestParts<S> for AppPath<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Send,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let path = parts.uri.path().to_string();
        match Path::<T>::from_request_parts(parts, state).await {
            Ok(Path(v)) => Ok(AppPath(v)),
            Err(_) => Err(AppError::new(ErrorCode::PARAMETRO_INVALIDO).with_path(path)),
        }
    }
}
