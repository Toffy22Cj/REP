pub mod actividades;
pub mod admin;
pub mod auth;
pub mod estudiante;
pub mod horario;
pub mod materiales;
pub mod perfil;
pub mod periodos;
pub mod preguntas;
pub mod profesor;

use crate::error::{AppError, ErrorCode};
use crate::extractors::resolve_auth_user;
use crate::models::Rol;
use crate::security::middleware::security_and_rate_limit_middleware;
use crate::state::AppState;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    middleware,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post, put},
};
use serde_json::{Value, json};
use std::sync::Arc;
use tower_http::{
    compression::CompressionLayer,
    cors::CorsLayer,
    services::{ServeDir, ServeFile},
};

pub fn build_router(state: Arc<AppState>) -> Router {
    let static_dir = state.config.static_dir.clone();
    let max_body = state.config.max_file_size_bytes;

    // CORS configurado exactamente según ALLOWED_ORIGINS
    let origins: Vec<HeaderValue> = state
        .config
        .allowed_origins
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::ACCEPT,
            header::HeaderName::from_static("x-requested-with"),
        ])
        .expose_headers([header::AUTHORIZATION, header::CONTENT_DISPOSITION])
        .allow_credentials(true)
        .max_age(std::time::Duration::from_secs(3600));

    

    Router::new()
        // Salud del servicio
        .route("/actuator/health", get(health))
        // Vistas web y autenticación del panel admin
        .route("/", get(|| async { Redirect::temporary("/admin/") }))
        .route("/admin", get(admin_index_html))
        .route("/admin/", get(admin_index_html))
        .route("/admin/index.html", get(admin_index_html))
        .route("/admin/login", get(admin_login_html).post(auth::admin_form_login))
        .route("/admin/login.html", get(admin_login_html))
        .route("/admin/logout", get(auth::admin_logout).post(auth::admin_logout))
        .route("/admin/primer-acceso", get(auth::primer_acceso))
        .nest_service("/admin/css", ServeDir::new(static_dir.join("admin/css")))
        .nest_service("/admin/js", ServeDir::new(static_dir.join("admin/js")))
        .route_service("/favicon.ico", ServeFile::new(static_dir.join("favicon.ico")))
        // Autenticación y endpoints públicos
        .route("/api/auth/login", post(auth::login))
        .route("/api/registro", post(auth::registro_publico))
        .route("/api/public/cursos", get(auth::public_cursos))
        .route("/api/public/servidor", get(auth::public_servidor))
        // Perfil (ambos prefijos: cliente escritorio JWT + panel web sesión)
        .route("/api/perfil", get(perfil::obtener).put(perfil::actualizar))
        .route("/api/perfil/contrasena", put(perfil::cambiar_contrasena))
        .route(
            "/api/admin/perfil",
            get(perfil::obtener).put(perfil::actualizar),
        )
        .route(
            "/api/admin/perfil/contrasena",
            put(perfil::cambiar_contrasena),
        )
        // Periodos académicos
        .route(
            "/api/periodos",
            get(periodos::listar_publico)
                .post(periodos::periodos_solo_lectura)
                .put(periodos::periodos_solo_lectura)
                .delete(periodos::periodos_solo_lectura),
        )
        .route(
            "/api/admin/periodos",
            get(periodos::listar_admin).post(periodos::crear),
        )
        .route(
            "/api/admin/periodos/{id}",
            put(periodos::actualizar).delete(periodos::eliminar),
        )
        // Horarios
        .route(
            "/api/admin/horario",
            get(horario::listar_admin).post(horario::crear),
        )
        .route(
            "/api/admin/horario/{id}",
            put(horario::actualizar).delete(horario::eliminar),
        )
        .route("/api/estudiante/{id}/horario", get(horario::horario_estudiante))
        .route("/api/profesor/horario", get(horario::horario_profesor))
        // Admin Académico, Usuarios, Auditoría, Sistema y Red
        .route(
            "/api/admin/cursos",
            get(admin::listar_cursos).post(admin::crear_curso),
        )
        .route(
            "/api/admin/cursos/{id}",
            get(admin::obtener_curso)
                .put(admin::actualizar_curso)
                .delete(admin::eliminar_curso),
        )
        .route(
            "/api/admin/cursos/{id}/estudiantes",
            get(admin::estudiantes_de_curso),
        )
        .route(
            "/api/admin/materias",
            get(admin::listar_materias).post(admin::crear_materia),
        )
        .route(
            "/api/admin/materias/{id}",
            get(admin::obtener_materia)
                .put(admin::actualizar_materia)
                .delete(admin::eliminar_materia),
        )
        .route(
            "/api/admin/asignaciones",
            get(admin::listar_asignaciones).post(admin::crear_asignacion),
        )
        .route(
            "/api/admin/asignaciones/curso-materia",
            get(admin::asignaciones_curso_materia),
        )
        .route(
            "/api/admin/asignaciones/{id}",
            delete(admin::eliminar_asignacion),
        )
        .route(
            "/api/admin/usuarios",
            get(admin::listar_usuarios).post(admin::crear_usuario),
        )
        .route(
            "/api/admin/usuarios/{id}",
            get(admin::obtener_usuario)
                .put(admin::actualizar_usuario)
                .delete(admin::eliminar_usuario),
        )
        .route(
            "/api/admin/usuarios/{id}/estado",
            put(admin::cambiar_estado_usuario),
        )
        .route(
            "/api/admin/estudiantes/{id}/curso",
            put(admin::asignar_curso_estudiante),
        )
        .route("/api/admin/profesores/{id}", get(admin::obtener_profesor))
        .route(
            "/api/admin/profesores/{id}/estado",
            put(admin::cambiar_estado_profesor),
        )
        .route(
            "/api/admin/profesores/{id}/asignaciones",
            get(admin::asignaciones_profesor),
        )
        .route(
            "/api/admin/profesores/{id}/materias",
            get(admin::materias_profesor),
        )
        .route("/api/admin/stats", get(admin::stats))
        .route("/api/admin/auditoria", get(admin::listar_auditoria))
        .route("/api/admin/system/status", get(admin::system_status))
        .route("/api/admin/system/shutdown", post(admin::system_shutdown))
        .route(
            "/api/admin/system/maintenance",
            get(admin::system_maintenance_status).post(admin::system_maintenance_set),
        )
        .route(
            "/api/admin/red",
            get(admin::red_estado).put(admin::red_actualizar),
        )
        .route(
            "/api/admin/red/hotspot",
            post(admin::red_hotspot_activar).delete(admin::red_hotspot_desactivar),
        )
        // Actividades
        .route(
            "/api/actividades",
            get(actividades::listar).post(actividades::crear),
        )
        .route("/api/actividades/dashboard", get(actividades::dashboard))
        .route("/api/actividades/buscar", get(actividades::buscar))
        .route(
            "/api/actividades/{id}",
            get(actividades::obtener)
                .put(actividades::actualizar)
                .delete(actividades::eliminar),
        )
        .route("/api/actividades/{id}/estado", put(actividades::cambiar_estado))
        .route(
            "/api/actividades/{id}/estadisticas",
            get(actividades::estadisticas),
        )
        .route("/api/actividades/{id}/clonar", post(actividades::clonar))
        .route(
            "/api/actividades/{id}/resultados",
            get(actividades::resultados),
        )
        .route(
            "/api/actividades/{id}/respuestas/{estudiante_id}",
            get(actividades::detalle_respuesta),
        )
        .route(
            "/api/actividades/{id}/notas/{estudiante_id}",
            put(actividades::actualizar_nota),
        )
        .route(
            "/api/actividades/{id}/preguntas",
            get(actividades::obtener_preguntas),
        )
        // Preguntas y adjuntos
        .route("/api/preguntas", post(preguntas::crear))
        .route(
            "/api/preguntas/actividad/{actividad_id}",
            get(preguntas::listar_por_actividad),
        )
        .route(
            "/api/preguntas/opciones/{opcion_id}/archivo",
            get(preguntas::descargar_archivo_opcion),
        )
        .route(
            "/api/preguntas/{id}",
            get(preguntas::obtener)
                .put(preguntas::actualizar)
                .delete(preguntas::eliminar),
        )
        .route(
            "/api/preguntas/{pregunta_id}/opciones",
            post(preguntas::agregar_opcion),
        )
        .route(
            "/api/preguntas/{id}/archivo",
            get(preguntas::descargar_archivo_pregunta)
                .post(preguntas::subir_archivo_pregunta)
                .delete(preguntas::eliminar_archivo_pregunta),
        )
        .route(
            "/api/preguntas/{pregunta_id}/opciones/{opcion_id}/archivo",
            post(preguntas::subir_archivo_opcion),
        )
        .route(
            "/api/preguntas/{pregunta_id}/opciones/archivo",
            post(preguntas::subir_archivo_opcion_por_indice),
        )
        // Material de estudio
        .route(
            "/api/materiales",
            get(materiales::listar).post(materiales::publicar),
        )
        .route("/api/materiales/{id}/archivo", get(materiales::descargar))
        .route("/api/materiales/{id}", delete(materiales::eliminar))
        // Portal Estudiante
        .route("/api/estudiante/{id}/notas", get(estudiante::notas))
        .route("/api/estudiante/{id}/notas/pdf", get(estudiante::notas_pdf))
        .route("/api/estudiante/{id}/materias", get(estudiante::materias))
        .route(
            "/api/estudiante/{id}/actividades",
            get(estudiante::actividades),
        )
        .route(
            "/api/estudiante/{id}/materias/{materia_id}/actividades",
            get(estudiante::actividades_por_materia),
        )
        .route(
            "/api/estudiante/{id}/actividades/{actividad_id}/resolver",
            post(estudiante::resolver_actividad),
        )
        .route(
            "/api/estudiante/{id}/actividades/{actividad_id}/resultado",
            get(estudiante::resultado_actividad),
        )
        // Portal Profesor
        .route("/api/profesor/asignaciones", get(profesor::asignaciones))
        .route("/api/profesor/notas", get(profesor::notas))
        .route("/api/profesor/notas/export", get(profesor::notas_export))
        .route(
            "/api/profesor/actividades/{actividad_id}/respuestas",
            get(profesor::respuestas_entregadas_actividad),
        )
        .route(
            "/api/profesor/actividades/{actividad_id}/estadisticas",
            get(profesor::estadisticas_actividad),
        )
        .route("/api/profesor/materias", get(profesor::materias))
        .route("/api/profesor/cursos", get(profesor::cursos))
        .route(
            "/api/profesor/respuestas/actividad/{actividad_id}",
            get(profesor::respuestas_por_actividad),
        )
        .route(
            "/api/profesor/respuestas/estudiante/{estudiante_id}",
            get(profesor::respuestas_por_estudiante),
        )
        .route(
            "/api/profesor/respuestas/{id}/calificar",
            put(profesor::calificar_respuesta).post(profesor::calificar_respuesta),
        )
        .route(
            "/api/profesor/respuestas/filtrar",
            get(profesor::filtrar_respuestas),
        )
        .route(
            "/api/profesor/estudiantes/curso/{curso_id}",
            get(profesor::estudiantes_curso),
        )
        .route(
            "/api/profesor/estudiantes/curso/{curso_id}/export",
            get(profesor::exportar_estudiantes_csv),
        )
        .route(
            "/api/profesor/estudiantes/{id}/estado",
            put(profesor::cambiar_estado_estudiante),
        )
        .route(
            "/api/profesor/reportes/promedios",
            get(profesor::reporte_promedios),
        )
        .route(
            "/api/profesor/reportes/promedios/export",
            get(profesor::exportar_promedios_pdf),
        )
        .route(
            "/api/profesor/reportes/entregas",
            get(profesor::reporte_entregas),
        )
        .route(
            "/api/profesor/reportes/resultados/export",
            get(profesor::exportar_resultados),
        )
        .route("/api/profesor/dashboard", get(profesor::dashboard))
        .route(
            "/api/profesor/asistencia",
            get(profesor::obtener_asistencia).post(profesor::guardar_asistencia),
        )
        .route(
            "/api/profesor/asistencia/fechas",
            get(profesor::fechas_asistencia),
        )
        .fallback(not_found_fallback)
        .layer(DefaultBodyLimit::max(max_body))
        .layer(CompressionLayer::new())
        .layer(cors)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_and_rate_limit_middleware,
        ))
        .with_state(state)
}

async fn health(State(state): State<Arc<AppState>>) -> (StatusCode, Json<Value>) {
    match state.db.ping().await {
        Ok(()) => (StatusCode::OK, Json(json!({ "status": "UP" }))),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "status": "DOWN" }))),
    }
}

async fn admin_index_html(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    match resolve_auth_user(&state, &headers, "/admin/index.html", true).await {
        Ok(Some(u)) if u.rol == Rol::ADMIN => {
            let p = state.config.static_dir.join("admin/index.html");
            match tokio::fs::read_to_string(&p).await {
                Ok(html) => Html(html).into_response(),
                Err(_) => AppError::new(ErrorCode::RUTA_NO_ENCONTRADA).into_response(),
            }
        }
        _ => Redirect::to("/admin/login.html").into_response(),
    }
}

async fn admin_login_html(State(state): State<Arc<AppState>>) -> Response {
    let p = state.config.static_dir.join("admin/login.html");
    match tokio::fs::read_to_string(&p).await {
        Ok(html) => Html(html).into_response(),
        Err(_) => AppError::new(ErrorCode::RUTA_NO_ENCONTRADA).into_response(),
    }
}

async fn not_found_fallback(uri: Uri) -> Response {
    AppError::new(ErrorCode::RUTA_NO_ENCONTRADA).into_response_with_path(uri.path())
}
