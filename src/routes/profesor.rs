use crate::db::DbPool;
use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{AppJson, AppPath, AppQuery, ProfesorUser};
use crate::models::{
    CursoDto, EstadoAsistencia, EstadoEstudiante, Materia, UsuarioJson,
};
use crate::routes::actividades::{
    calcular_dashboard_profesor, calcular_estadisticas_actividad, validar_profesor_actividad,
};
use crate::routes::admin::{cargar_usuario_json_por_id, row_to_pm_json, row_to_usuario_json};
use crate::services::notas::{Planilla, generar_planilla};
use crate::services::politica::validar_nota;
use crate::services::reportes::{
    estudiantes_csv, planilla_excel, planilla_pdf, promedios_pdf, resultados_excel,
    resultados_pdf, sanitize_filename_segment,
};
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_optional};
use axum::{
    Json,
    body::Body,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

// =========================================================================
// Validaciones de propiedad del profesor
// =========================================================================

async fn validar_profesor_curso_materia(
    db: &DbPool,
    profesor_id: i64,
    curso_id: i64,
    materia_id: i64,
) -> AppResult<i64> {
    let row = db_fetch_optional!(
        db,
        "SELECT id FROM profesor_materia WHERE profesor_id = ? AND curso_id = ? AND materia_id = ?",
        profesor_id,
        curso_id,
        materia_id
    )?
    .ok_or_else(|| AppError::new(ErrorCode::ACCESO_DENEGADO))?;
    Ok(row.get_i64("id"))
}

async fn validar_profesor_curso(db: &DbPool, profesor_id: i64, curso_id: i64) -> AppResult<()> {
    if db_fetch_optional!(
        db,
        "SELECT id FROM profesor_materia WHERE profesor_id = ? AND curso_id = ? LIMIT 1",
        profesor_id,
        curso_id
    )?
    .is_none()
    {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }
    Ok(())
}

async fn validar_profesor_estudiante(
    db: &DbPool,
    profesor_id: i64,
    estudiante_id: i64,
) -> AppResult<()> {
    let est = db_fetch_optional!(
        db,
        "SELECT curso_id FROM estudiantes WHERE id = ?",
        estudiante_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ESTUDIANTE_NO_ENCONTRADO, estudiante_id))?;
    let Some(curso_id) = est.get_opt_i64("curso_id") else {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    };
    validar_profesor_curso(db, profesor_id, curso_id).await
}

async fn validar_profesor_respuesta(
    db: &DbPool,
    profesor_id: i64,
    respuesta_id: i64,
) -> AppResult<()> {
    let row = db_fetch_optional!(
        db,
        "SELECT pm.profesor_id
         FROM respuestas_estudiante r
         JOIN actividades a ON a.id = r.actividad_id
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE r.id = ?",
        respuesta_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::RESPUESTA_NO_ENCONTRADA, respuesta_id))?;
    if row.get_i64("profesor_id") != profesor_id {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }
    Ok(())
}

// =========================================================================
// 1. Asignaciones, Materias, Cursos, Dashboard
// =========================================================================

/// `GET /api/profesor/asignaciones`
pub async fn asignaciones(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
) -> AppResult<Json<Vec<Value>>> {
    let rows = db_fetch_all!(
        &state.db,
        "SELECT pm.id, pm.materia_id, m.nombre AS materia, pm.curso_id, c.grado, c.grupo
         FROM profesor_materia pm
         JOIN materias m ON m.id = pm.materia_id
         JOIN cursos c ON c.id = pm.curso_id
         WHERE pm.profesor_id = ?",
        prof.id
    )?;
    let mut list: Vec<(String, String, Value)> = rows
        .into_iter()
        .map(|r| {
            let mat = r.get_string("materia");
            let cur = format!("{}-{}", r.get_i32("grado"), r.get_string("grupo"));
            let val = json!({
                "id": r.get_i64("id"),
                "materiaId": r.get_i64("materia_id"),
                "materia": mat,
                "cursoId": r.get_i64("curso_id"),
                "curso": cur,
                "nombre": format!("{mat} · {cur}")
            });
            (mat, cur, val)
        })
        .collect();
    list.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(Json(list.into_iter().map(|(_, _, v)| v).collect()))
}

/// `GET /api/profesor/materias`
pub async fn materias(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
) -> AppResult<Json<Vec<Materia>>> {
    let rows = db_fetch_all!(
        &state.db,
        "SELECT DISTINCT m.id, m.nombre
         FROM profesor_materia pm
         JOIN materias m ON m.id = pm.materia_id
         WHERE pm.profesor_id = ?",
        prof.id
    )?;
    Ok(Json(
        rows.into_iter()
            .map(|r| Materia {
                id: r.get_i64("id"),
                nombre: r.get_string("nombre"),
            })
            .collect(),
    ))
}

/// `GET /api/profesor/cursos` (una sola consulta con `COUNT(e.id)` en lugar de N+1)
pub async fn cursos(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
) -> AppResult<Json<Vec<CursoDto>>> {
    let rows = db_fetch_all!(
        &state.db,
        "SELECT c.id, c.grado, c.grupo, COUNT(DISTINCT e.id) AS cnt
         FROM profesor_materia pm
         JOIN cursos c ON c.id = pm.curso_id
         LEFT JOIN estudiantes e ON e.curso_id = c.id
         WHERE pm.profesor_id = ?
         GROUP BY c.id, c.grado, c.grupo
         ORDER BY c.grado ASC, c.grupo ASC",
        prof.id
    )?;
    Ok(Json(
        rows.into_iter()
            .map(|r| {
                let grado = r.get_i32("grado");
                let grupo = r.get_string("grupo");
                CursoDto {
                    id: r.get_i64("id"),
                    nombre: format!("{grado}-{grupo}"),
                    grado,
                    grupo,
                    cantidad_estudiantes: r.get_i64("cnt"),
                }
            })
            .collect(),
    ))
}

/// `GET /api/profesor/dashboard`
pub async fn dashboard(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
) -> AppResult<Json<Value>> {
    Ok(Json(calcular_dashboard_profesor(&state.db, prof.id).await?))
}

// =========================================================================
// 2. Notas (Planilla + Exportación PDF/XLSX)
// =========================================================================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotasQuery {
    pub curso_id: i64,
    pub materia_id: i64,
    pub periodo_id: Option<i64>,
}

/// `GET /api/profesor/notas`
pub async fn notas(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<NotasQuery>,
) -> AppResult<Json<Planilla>> {
    validar_profesor_curso_materia(&state.db, prof.id, q.curso_id, q.materia_id).await?;
    let planilla = generar_planilla(
        &state.db,
        q.curso_id,
        q.materia_id,
        q.periodo_id,
        state.config.nota_minima_aprobatoria,
        state.config.vencidas_cuentan_cero,
    )
    .await?;
    Ok(Json(planilla))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotasExportQuery {
    pub curso_id: i64,
    pub materia_id: i64,
    pub formato: Option<String>,
    pub periodo_id: Option<i64>,
}

/// `GET /api/profesor/notas/export`
pub async fn notas_export(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<NotasExportQuery>,
) -> AppResult<Response> {
    validar_profesor_curso_materia(&state.db, prof.id, q.curso_id, q.materia_id).await?;
    let formato = q
        .formato
        .as_deref()
        .unwrap_or("xlsx")
        .trim()
        .to_ascii_lowercase();
    if formato != "pdf" && formato != "xlsx" {
        return Err(AppError::new(ErrorCode::FORMATO_EXPORTACION_NO_SOPORTADO));
    }

    let planilla = generar_planilla(
        &state.db,
        q.curso_id,
        q.materia_id,
        q.periodo_id,
        state.config.nota_minima_aprobatoria,
        state.config.vencidas_cuentan_cero,
    )
    .await?;

    let sufijo_periodo = planilla
        .periodo
        .as_ref()
        .map(|p| format!("-{}", sanitize_filename_segment(&p.nombre)))
        .unwrap_or_default();
    let filename = format!(
        "notas-{}-{}{}.{}",
        sanitize_filename_segment(&planilla.materia),
        sanitize_filename_segment(&planilla.curso),
        sufijo_periodo,
        formato
    );

    let (bytes, ct) = if formato == "pdf" {
        (planilla_pdf(&planilla), "application/pdf")
    } else {
        (
            planilla_excel(&planilla)?,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        )
    };

    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

// =========================================================================
// 3. Respuestas y Calificación
// =========================================================================

/// `GET /api/profesor/actividades/{actividadId}/respuestas` (solo entregadas, ordenadas por apellido)
pub async fn respuestas_entregadas_actividad(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppPath(actividad_id): AppPath<i64>,
) -> AppResult<Json<Vec<Value>>> {
    validar_profesor_actividad(&state.db, prof.id, actividad_id).await?;
    let rows = db_fetch_all!(
        &state.db,
        "SELECT r.id, r.estudiante_id, r.nota, r.fecha_entrega, r.calificado_por, r.observaciones,
                u.nombre, u.apellido
         FROM respuestas_estudiante r
         JOIN usuarios u ON u.id = r.estudiante_id
         WHERE r.actividad_id = ? AND r.entregado = 1",
        actividad_id
    )?;

    let mut items: Vec<(String, Value)> = rows
        .into_iter()
        .map(|r| {
            let ape = r.get_string("apellido");
            let nom = r.get_string("nombre");
            let val = json!({
                "id": r.get_i64("id"),
                "estudianteId": r.get_i64("estudiante_id"),
                "nombreEstudiante": format!("{nom} {ape}").trim(),
                "nota": r.get_opt_f32("nota"),
                "fechaEntrega": r.get_opt_datetime("fecha_entrega"),
                "calificada": r.get_opt_i64("calificado_por").is_some(),
                "observaciones": r.get_opt_string("observaciones")
            });
            (ape.to_lowercase(), val)
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Json(items.into_iter().map(|(_, v)| v).collect()))
}

/// `GET /api/profesor/actividades/{actividadId}/estadisticas`
pub async fn estadisticas_actividad(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppPath(actividad_id): AppPath<i64>,
) -> AppResult<Json<Value>> {
    let row = validar_profesor_actividad(&state.db, prof.id, actividad_id).await?;
    Ok(Json(
        calcular_estadisticas_actividad(&state.db, actividad_id, row.get_i64("curso_id")).await?,
    ))
}

async fn cargar_respuestas_entidad_json(
    db: &DbPool,
    where_sql: &str,
    bind_a: Option<i64>,
    bind_b: Option<i64>,
    bind_c: Option<i64>,
) -> AppResult<Vec<Value>> {
    let sql = format!(
        "SELECT r.id, r.estudiante_id, r.actividad_id, r.nota, r.entregado, r.fecha_inicio,
                r.fecha_entrega, r.duracion_minutos, r.observaciones, r.calificado_por
         FROM respuestas_estudiante r
         JOIN actividades a ON a.id = r.actividad_id
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE {where_sql}"
    );
    let rows = match (bind_a, bind_b, bind_c) {
        (Some(a), Some(b), Some(c)) => db_fetch_all!(db, &sql, a, b, c)?,
        (Some(a), Some(b), None) => db_fetch_all!(db, &sql, a, b)?,
        (Some(a), None, None) => db_fetch_all!(db, &sql, a)?,
        _ => db_fetch_all!(db, &sql)?,
    };
    Ok(rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get_i64("id"),
                "estudianteId": r.get_i64("estudiante_id"),
                "actividadId": r.get_i64("actividad_id"),
                "nota": r.get_opt_f32("nota"),
                "entregado": r.get_bool("entregado"),
                "fechaInicio": r.get_opt_datetime("fecha_inicio"),
                "fechaEntrega": r.get_opt_datetime("fecha_entrega"),
                "duracionMinutos": r.get_opt_i32("duracion_minutos"),
                "observaciones": r.get_opt_string("observaciones"),
                "calificadoPorId": r.get_opt_i64("calificado_por")
            })
        })
        .collect())
}

/// `GET /api/profesor/respuestas/actividad/{actividadId}`
pub async fn respuestas_por_actividad(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppPath(actividad_id): AppPath<i64>,
) -> AppResult<Json<Vec<Value>>> {
    validar_profesor_actividad(&state.db, prof.id, actividad_id).await?;
    Ok(Json(
        cargar_respuestas_entidad_json(&state.db, "r.actividad_id = ?", Some(actividad_id), None, None)
            .await?,
    ))
}

/// `GET /api/profesor/respuestas/estudiante/{estudianteId}`
pub async fn respuestas_por_estudiante(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppPath(estudiante_id): AppPath<i64>,
) -> AppResult<Json<Vec<Value>>> {
    validar_profesor_estudiante(&state.db, prof.id, estudiante_id).await?;
    Ok(Json(
        cargar_respuestas_entidad_json(&state.db, "r.estudiante_id = ?", Some(estudiante_id), None, None)
            .await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct CalificarQuery {
    pub nota: f32,
}

/// `PUT /api/profesor/respuestas/{id}/calificar?nota=...`
pub async fn calificar_respuesta(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppPath(id): AppPath<i64>,
    AppQuery(q): AppQuery<CalificarQuery>,
) -> AppResult<Json<Value>> {
    validar_profesor_respuesta(&state.db, prof.id, id).await?;
    let nota = validar_nota(Some(q.nota))?;
    db_execute!(
        &state.db,
        "UPDATE respuestas_estudiante SET nota = ?, calificado_por = ? WHERE id = ?",
        nota as f64,
        prof.id,
        id
    )?;
    let list = cargar_respuestas_entidad_json(&state.db, "r.id = ?", Some(id), None, None).await?;
    Ok(Json(list.into_iter().next().unwrap_or_else(|| json!({"id": id, "nota": nota}))))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FiltrarRespuestasQuery {
    pub actividad_id: Option<i64>,
    pub curso_id: Option<i64>,
    pub materia_id: Option<i64>,
}

/// `GET /api/profesor/respuestas/filtrar`
pub async fn filtrar_respuestas(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<FiltrarRespuestasQuery>,
) -> AppResult<Json<Vec<Value>>> {
    if let Some(aid) = q.actividad_id {
        validar_profesor_actividad(&state.db, prof.id, aid).await?;
    }
    if let (Some(cid), Some(mid)) = (q.curso_id, q.materia_id) {
        validar_profesor_curso_materia(&state.db, prof.id, cid, mid).await?;
    }
    let list = match (q.actividad_id, q.curso_id, q.materia_id) {
        (Some(a), None, None) => {
            cargar_respuestas_entidad_json(&state.db, "r.actividad_id = ?", Some(a), None, None)
                .await?
        }
        (None, Some(c), Some(m)) => {
            cargar_respuestas_entidad_json(
                &state.db,
                "pm.curso_id = ? AND pm.materia_id = ?",
                Some(c),
                Some(m),
                None,
            )
            .await?
        }
        (Some(a), Some(c), Some(m)) => {
            cargar_respuestas_entidad_json(
                &state.db,
                "r.actividad_id = ? AND pm.curso_id = ? AND pm.materia_id = ?",
                Some(a),
                Some(c),
                Some(m),
            )
            .await?
        }
        _ => {
            return Err(AppError::with_message(
                ErrorCode::VALIDACION_FALLIDA,
                "Combinación de filtros no soportada",
            ));
        }
    };
    Ok(Json(list))
}

// =========================================================================
// 4. Estudiantes del curso y CSV
// =========================================================================

const SELECT_ESTUDIANTES_FULL: &str = r#"
SELECT u.id, u.nombre, u.apellido, u.correo, u.identificacion, u.tipo_identificacion,
       u."contraseña" AS contrasena_hash, u.rol, u.edad, u.creado_en, u.fecha_ingreso,
       u.activo, u.credenciales_actualizadas_en, u.debe_cambiar_contrasena, u.sexo,
       e.estado AS est_estado, c.grado AS cur_grado, c.grupo AS cur_grupo,
       NULL AS prof_estado
FROM estudiantes e
JOIN usuarios u ON u.id = e.id
LEFT JOIN cursos c ON c.id = e.curso_id
"#;

/// `GET /api/profesor/estudiantes/curso/{cursoId}`
pub async fn estudiantes_curso(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppPath(curso_id): AppPath<i64>,
) -> AppResult<Json<Vec<UsuarioJson>>> {
    validar_profesor_curso(&state.db, prof.id, curso_id).await?;
    let rows = db_fetch_all!(
        &state.db,
        &format!("{SELECT_ESTUDIANTES_FULL} WHERE e.curso_id = ?"),
        curso_id
    )?;
    Ok(Json(rows.into_iter().map(row_to_usuario_json).collect()))
}

/// `GET /api/profesor/estudiantes/curso/{cursoId}/export`
pub async fn exportar_estudiantes_csv(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppPath(curso_id): AppPath<i64>,
) -> AppResult<Response> {
    validar_profesor_curso(&state.db, prof.id, curso_id).await?;
    let rows = db_fetch_all!(
        &state.db,
        "SELECT u.id, u.nombre, u.correo, e.estado
         FROM estudiantes e
         JOIN usuarios u ON u.id = e.id
         WHERE e.curso_id = ?",
        curso_id
    )?;
    let filas: Vec<(i64, String, String, String)> = rows
        .into_iter()
        .map(|r| {
            (
                r.get_i64("id"),
                r.get_string("nombre"),
                r.get_string("correo"),
                r.get_string("estado"),
            )
        })
        .collect();
    let csv = estudiantes_csv(&filas);
    let mut resp = Response::new(Body::from(csv));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv"));
    if let Ok(v) =
        HeaderValue::from_str(&format!("attachment; filename=estudiantes_curso_{curso_id}.csv"))
    {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize)]
pub struct EstadoEstudianteQuery {
    pub estado: String,
}

/// `PUT /api/profesor/estudiantes/{id}/estado?estado=...`
pub async fn cambiar_estado_estudiante(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppPath(id): AppPath<i64>,
    AppQuery(q): AppQuery<EstadoEstudianteQuery>,
) -> AppResult<Json<UsuarioJson>> {
    validar_profesor_estudiante(&state.db, prof.id, id).await?;
    let estado = EstadoEstudiante::parse_exact(&q.estado).ok_or_else(|| {
        AppError::with_message(
            ErrorCode::VALIDACION_FALLIDA,
            format!("Estado de estudiante no válido: {}", q.estado),
        )
    })?;
    db_execute!(
        &state.db,
        "UPDATE estudiantes SET estado = ? WHERE id = ?",
        estado.as_str(),
        id
    )?;
    let out = cargar_usuario_json_por_id(&state.db, id)
        .await?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::ESTUDIANTE_NO_ENCONTRADO, id))?;
    Ok(Json(out))
}

// =========================================================================
// 5. Reportes (Promedios, Entregas, Resultados)
// =========================================================================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursoMateriaQuery {
    pub curso_id: i64,
    pub materia_id: i64,
}

/// `GET /api/profesor/reportes/promedios`
pub async fn reporte_promedios(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<CursoMateriaQuery>,
) -> AppResult<Json<Vec<Value>>> {
    validar_profesor_curso_materia(&state.db, prof.id, q.curso_id, q.materia_id).await?;
    let rows = db_fetch_all!(
        &state.db,
        "SELECT r.actividad_id, AVG(r.nota) AS avg_nota
         FROM respuestas_estudiante r
         JOIN actividades a ON a.id = r.actividad_id
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE pm.curso_id = ? AND pm.materia_id = ? AND r.nota IS NOT NULL
         GROUP BY r.actividad_id",
        q.curso_id,
        q.materia_id
    )?;
    Ok(Json(
        rows.into_iter()
            .map(|r| json!([r.get_i64("actividad_id"), r.get_f64("avg_nota")]))
            .collect(),
    ))
}

/// `GET /api/profesor/reportes/promedios/export`
pub async fn exportar_promedios_pdf(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<CursoMateriaQuery>,
) -> AppResult<Response> {
    validar_profesor_curso_materia(&state.db, prof.id, q.curso_id, q.materia_id).await?;
    let rows = db_fetch_all!(
        &state.db,
        "SELECT r.actividad_id, AVG(r.nota) AS avg_nota
         FROM respuestas_estudiante r
         JOIN actividades a ON a.id = r.actividad_id
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE pm.curso_id = ? AND pm.materia_id = ? AND r.nota IS NOT NULL
         GROUP BY r.actividad_id",
        q.curso_id,
        q.materia_id
    )?;
    let filas: Vec<(i64, f64)> = rows
        .into_iter()
        .map(|r| (r.get_i64("actividad_id"), r.get_f64("avg_nota")))
        .collect();
    let pdf = promedios_pdf(q.curso_id, q.materia_id, &filas);
    let mut resp = Response::new(Body::from(pdf));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!(
        "attachment; filename=promedios_curso_{}_materia_{}.pdf",
        q.curso_id, q.materia_id
    )) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActividadQuery {
    pub actividad_id: i64,
}

/// `GET /api/profesor/reportes/entregas`
pub async fn reporte_entregas(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<ActividadQuery>,
) -> AppResult<Json<Vec<Value>>> {
    validar_profesor_actividad(&state.db, prof.id, q.actividad_id).await?;
    let rows = db_fetch_all!(
        &state.db,
        "SELECT estudiante_id, COUNT(*) AS cnt
         FROM respuestas_estudiante
         WHERE actividad_id = ?
         GROUP BY estudiante_id",
        q.actividad_id
    )?;
    Ok(Json(
        rows.into_iter()
            .map(|r| json!([r.get_i64("estudiante_id"), r.get_i64("cnt")]))
            .collect(),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResultadosQuery {
    pub curso_id: i64,
    pub actividad_id: i64,
    pub formato: String,
}

/// `GET /api/profesor/reportes/resultados/export`
pub async fn exportar_resultados(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<ExportResultadosQuery>,
) -> AppResult<Response> {
    let act = validar_profesor_actividad(&state.db, prof.id, q.actividad_id).await?;
    validar_profesor_curso(&state.db, prof.id, q.curso_id).await?;
    let fmt = q.formato.trim().to_ascii_lowercase();
    if fmt != "pdf" && fmt != "xlsx" {
        return Err(AppError::new(ErrorCode::FORMATO_EXPORTACION_NO_SOPORTADO));
    }

    let rows = db_fetch_all!(
        &state.db,
        "SELECT u.nombre, r.nota
         FROM respuestas_estudiante r
         JOIN estudiantes e ON e.id = r.estudiante_id
         JOIN usuarios u ON u.id = e.id
         WHERE r.actividad_id = ? AND e.curso_id = ?",
        q.actividad_id,
        q.curso_id
    )?;
    let filas: Vec<(String, Option<f32>)> = rows
        .into_iter()
        .map(|r| (r.get_string("nombre"), r.get_opt_f32("nota")))
        .collect();

    let bytes = if fmt == "pdf" {
        resultados_pdf(&act.get_string("titulo"), &filas)
    } else {
        resultados_excel(&filas)?
    };

    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=resultados.{fmt}")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

// =========================================================================
// 6. Asistencia
// =========================================================================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsistenciaFechaQuery {
    pub curso_id: i64,
    pub materia_id: i64,
    pub fecha: NaiveDate,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsistenciaInputDto {
    pub estudiante_id: i64,
    pub estado: Option<String>,
    pub tipo_excusa: Option<String>,
    pub observacion: Option<String>,
}

async fn cargar_asistencias_json(
    db: &DbPool,
    pm_id: i64,
    fecha: NaiveDate,
) -> AppResult<Vec<Value>> {
    let pm_row = db_fetch_optional!(
        db,
        r#"SELECT pm.id AS pm_id,
                  m.id AS m_id, m.nombre AS m_nombre,
                  c.id AS c_id, c.grado AS c_grado, c.grupo AS c_grupo,
                  u.id, u.nombre, u.apellido, u.correo, u.identificacion, u.tipo_identificacion,
                  u."contraseña" AS contrasena_hash, u.rol, u.edad, u.creado_en, u.fecha_ingreso,
                  u.activo, u.credenciales_actualizadas_en, u.debe_cambiar_contrasena, u.sexo,
                  p.estado AS prof_estado
           FROM profesor_materia pm
           JOIN usuarios u ON u.id = pm.profesor_id
           JOIN profesores p ON p.id = pm.profesor_id
           JOIN materias m ON m.id = pm.materia_id
           JOIN cursos c ON c.id = pm.curso_id
           WHERE pm.id = ?"#,
        pm_id
    )?;
    let Some(pm_r) = pm_row else {
        return Ok(Vec::new());
    };
    let pm_json = row_to_pm_json(pm_r);

    let rows = db_fetch_all!(
        db,
        r#"SELECT a.id AS a_id, a.fecha, a.estado AS a_estado, a.tipo_excusa, a.observacion,
                  u.id, u.nombre, u.apellido, u.correo, u.identificacion, u.tipo_identificacion,
                  u."contraseña" AS contrasena_hash, u.rol, u.edad, u.creado_en, u.fecha_ingreso,
                  u.activo, u.credenciales_actualizadas_en, u.debe_cambiar_contrasena, u.sexo,
                  e.estado AS est_estado, c.grado AS cur_grado, c.grupo AS cur_grupo,
                  NULL AS prof_estado
           FROM asistencias a
           JOIN estudiantes e ON e.id = a.estudiante_id
           JOIN usuarios u ON u.id = e.id
           LEFT JOIN cursos c ON c.id = e.curso_id
           WHERE a.profesor_materia_id = ? AND a.fecha = ?"#,
        pm_id,
        fecha
    )?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let aid = r.get_i64("a_id");
            let f = r.get_date("fecha");
            let est_asist = r.get_string("a_estado");
            let tipo_exc = r.get_opt_string("tipo_excusa");
            let obs = r.get_opt_string("observacion");
            let estudiante = row_to_usuario_json(r);
            json!({
                "id": aid,
                "estudiante": estudiante,
                "profesorMateria": pm_json,
                "fecha": f,
                "estado": est_asist,
                "tipoExcusa": tipo_exc,
                "observacion": obs
            })
        })
        .collect())
}

/// `GET /api/profesor/asistencia`
pub async fn obtener_asistencia(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<AsistenciaFechaQuery>,
) -> AppResult<Json<Vec<Value>>> {
    let pm_id = validar_profesor_curso_materia(&state.db, prof.id, q.curso_id, q.materia_id).await?;
    Ok(Json(cargar_asistencias_json(&state.db, pm_id, q.fecha).await?))
}

/// `POST /api/profesor/asistencia`
pub async fn guardar_asistencia(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<AsistenciaFechaQuery>,
    AppJson(items): AppJson<Vec<AsistenciaInputDto>>,
) -> AppResult<Json<Vec<Value>>> {
    let pm_id = validar_profesor_curso_materia(&state.db, prof.id, q.curso_id, q.materia_id).await?;

    for item in items {
        if db_fetch_optional!(
            &state.db,
            "SELECT id FROM estudiantes WHERE id = ?",
            item.estudiante_id
        )?
        .is_none()
        {
            return Err(AppError::not_found_id(
                ErrorCode::ESTUDIANTE_NO_ENCONTRADO,
                item.estudiante_id,
            ));
        }

        let estado = item
            .estado
            .as_deref()
            .and_then(EstadoAsistencia::parse_ci)
            .ok_or_else(|| {
                AppError::field_error(
                    "estado",
                    "Use PRESENTE, RETARDO, EXCUSA o NO_INGRESO",
                )
            })?;

        if let Some(existing) = db_fetch_optional!(
            &state.db,
            "SELECT id FROM asistencias WHERE profesor_materia_id = ? AND estudiante_id = ? AND fecha = ?",
            pm_id,
            item.estudiante_id,
            q.fecha
        )? {
            db_execute!(
                &state.db,
                "UPDATE asistencias SET estado = ?, tipo_excusa = ?, observacion = ? WHERE id = ?",
                estado.as_str(),
                item.tipo_excusa.as_deref(),
                item.observacion.as_deref(),
                existing.get_i64("id")
            )?;
        } else {
            db_execute!(
                &state.db,
                "INSERT INTO asistencias (estudiante_id, profesor_materia_id, fecha, estado, tipo_excusa, observacion)
                 VALUES (?, ?, ?, ?, ?, ?)",
                item.estudiante_id,
                pm_id,
                q.fecha,
                estado.as_str(),
                item.tipo_excusa.as_deref(),
                item.observacion.as_deref()
            )?;
        }
    }

    Ok(Json(cargar_asistencias_json(&state.db, pm_id, q.fecha).await?))
}

/// `GET /api/profesor/asistencia/fechas`
pub async fn fechas_asistencia(
    State(state): State<Arc<AppState>>,
    ProfesorUser(prof): ProfesorUser,
    AppQuery(q): AppQuery<CursoMateriaQuery>,
) -> AppResult<Json<Vec<NaiveDate>>> {
    let pm_id = validar_profesor_curso_materia(&state.db, prof.id, q.curso_id, q.materia_id).await?;
    let rows = db_fetch_all!(
        &state.db,
        "SELECT DISTINCT fecha FROM asistencias WHERE profesor_materia_id = ? ORDER BY fecha DESC",
        pm_id
    )?;
    Ok(Json(rows.into_iter().map(|r| r.get_date("fecha")).collect()))
}
