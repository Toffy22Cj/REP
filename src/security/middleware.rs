use crate::error::{AppError, ErrorCode};
use crate::extractors::resolve_client_ip;
use crate::state::AppState;
use axum::{
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::Response,
};
use http_body_util::BodyExt;
use std::net::SocketAddr;
use std::sync::Arc;

/// Middleware global:
/// 1. Rate limiting por IP (login solo cuenta fallos; API general acotada a 100/min).
/// 2. Cabeceras de seguridad (`X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, CSP).
/// 3. Inyección automática de `path` en respuestas JSON `ApiError` cuando el handler usa `?`.
pub async fn security_and_rate_limit_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    let peer_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip().to_string());
    let client_ip = resolve_client_ip(req.headers(), peer_ip, state.config.trust_proxy_headers);

    // 0. Puerta atómica de mantenimiento y conteo de peticiones en curso (RAII)
    let exempt_maintenance = path.starts_with("/actuator/health")
        || path == "/api/public/servidor"
        || path == "/api/admin/system/maintenance"
        || path == "/error";

    let _in_flight_guard = if exempt_maintenance {
        None
    } else {
        match state.maintenance.try_enter() {
            Some(guard) => {
                // Registro informativo de actividad autenticada reciente (no es criterio de drenado)
                if req.headers().contains_key(header::AUTHORIZATION)
                    || req
                        .headers()
                        .get(header::COOKIE)
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|c| c.contains("JSESSIONID="))
                {
                    state.maintenance.record_authenticated_activity();
                }
                Some(guard)
            }
            None => {
                let mut resp = AppError::new(ErrorCode::MANTENIMIENTO_EN_CURSO)
                    .into_response_with_path(&path);
                resp.headers_mut()
                    .insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
                return add_security_headers(resp, &path);
            }
        }
    };

    // 1. Rate limiting (excluye /actuator/health y /error)
    let skip_rate = path.starts_with("/actuator/health")
        || path == "/error"
        || path == "/api/admin/system/maintenance";
    let is_login = method == Method::POST
        && (path == "/api/auth/login" || path == "/admin/login");

    if !skip_rate {
        if is_login {
            if !state.rate_limiter.is_login_allowed(&client_ip) {
                let mins = state.rate_limiter.login_window_minutes();
                let resp = AppError::with_message(
                    ErrorCode::DEMASIADAS_SOLICITUDES,
                    format!(
                        "Demasiados intentos fallidos de inicio de sesión. Espere {mins} minutos"
                    ),
                )
                .into_response_with_path(&path);
                return add_security_headers(resp, &path);
            }
        } else if path.starts_with("/api/") && !state.rate_limiter.try_consume_api(&client_ip) {
            let resp = AppError::new(ErrorCode::DEMASIADAS_SOLICITUDES)
                .into_response_with_path(&path);
            return add_security_headers(resp, &path);
        }
    }

    let mut resp = next.run(req).await;

    // Registrar fallo de login únicamente si la respuesta indica error de autenticación
    if is_login && !skip_rate {
        let status = resp.status();
        let failed = status == StatusCode::UNAUTHORIZED
            || status == StatusCode::FORBIDDEN
            || (status.is_redirection()
                && resp
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|loc| loc.contains("error")));
        if failed {
            state.rate_limiter.record_failed_login(&client_ip);
        }
    }

    // Garantizar que toda respuesta ApiError tenga el campo `path` exacto
    if resp.status().as_u16() >= 400
        && resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.contains("application/json"))
    {
        resp = ensure_error_path(resp, &path).await;
    }

    add_security_headers(resp, &path)
}

fn add_security_headers(mut resp: Response, path: &str) -> Response {
    let h = resp.headers_mut();
    if path.starts_with("/api/") || path.starts_with("/admin") {
        h.entry(header::X_FRAME_OPTIONS)
            .or_insert_with(|| HeaderValue::from_static("DENY"));
        h.entry(header::X_CONTENT_TYPE_OPTIONS)
            .or_insert_with(|| HeaderValue::from_static("nosniff"));
    }
    if path.starts_with("/api/") && !path.starts_with("/api/admin/") {
        h.entry(header::CONTENT_SECURITY_POLICY)
            .or_insert_with(|| HeaderValue::from_static("default-src 'self'"));
    }
    resp
}

async fn ensure_error_path(resp: Response, path: &str) -> Response {
    let (mut parts, body) = resp.into_parts();
    let Ok(collected) = body.collect().await else {
        return Response::from_parts(parts, Body::empty());
    };
    let bytes = collected.to_bytes();
    if let Ok(mut val) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && let Some(obj) = val.as_object_mut()
            && obj.contains_key("code") && !obj.contains_key("path") {
                obj.insert("path".to_string(), serde_json::Value::String(path.to_string()));
                if let Ok(new_bytes) = serde_json::to_vec(&val) {
                    parts.headers.remove(header::CONTENT_LENGTH);
                    return Response::from_parts(parts, Body::from(new_bytes));
                }
            }
    Response::from_parts(parts, Body::from(bytes))
}
