use crate::db::{DbPool, DbRow};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{AppJson, AppPath, AppQuery, AuthUser, ProfesorOAdmin};
use crate::models::{Rol, TipoActividad, TipoPregunta};
use crate::services::politica::{redondear_nota, validar_nota};
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_one, db_fetch_optional};
use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{Duration, Local, NaiveDate, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActividadDto {
    pub id: i64,
    pub duracion_minutos: Option<i32>,
    pub titulo: String,
    pub tipo: TipoActividad,
    pub descripcion: Option<String>,
    pub fecha_entrega: Option<NaiveDate>,
    pub fecha_creacion: Option<NaiveDateTime>,
    pub profesor_id: i64,
    pub materia_id: i64,
    pub materia_nombre: String,
    pub curso_id: i64,
    pub curso_nombre: String,
    pub activa: bool,
    pub mostrar_respuestas: bool,
    pub estado_entrega: Option<String>,
    pub nota: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActividadCreateDto {
    #[serde(default)]
    pub titulo: String,
    pub tipo: Option<TipoActividad>,
    #[serde(default)]
    pub descripcion: String,
    pub fecha_entrega: Option<NaiveDate>,
    pub duracion_minutos: Option<i32>,
    pub materia_id: Option<i64>,
    pub curso_id: Option<i64>,
    pub mostrar_respuestas: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpcionDto {
    pub id: i64,
    pub texto: String,
    pub es_correcta: Option<bool>,
    pub archivo_disponible: bool,
    pub nombre_archivo: Option<String>,
    pub archivo_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreguntaConOpcionesDto {
    pub id: i64,
    pub enunciado: String,
    pub tipo: TipoPregunta,
    pub opciones: Vec<OpcionDto>,
    pub archivo_disponible: bool,
    pub nombre_archivo: Option<String>,
    pub archivo_url: Option<String>,
    pub archivo_tipo: Option<String>,
    pub archivo_es_imagen: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActividadConPreguntasDto {
    pub id: i64,
    pub titulo: String,
    pub descripcion: Option<String>,
    pub duracion_minutos: Option<i32>,
    pub fecha_entrega: Option<NaiveDate>,
    pub preguntas: Vec<PreguntaConOpcionesDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultadoPreguntaDto {
    pub pregunta_id: i64,
    pub es_correcta: bool,
    pub retroalimentacion: Option<String>,
    pub enunciado: Option<String>,
    pub respuesta_estudiante: Option<String>,
    pub respuesta_correcta: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultadoActividadDto {
    pub actividad_id: i64,
    pub estudiante_id: i64,
    pub nota: Option<f32>,
    pub resultados_preguntas: Option<Vec<ResultadoPreguntaDto>>,
    pub observaciones: Option<String>,
    pub nombre_estudiante: Option<String>,
    pub fecha_entrega: Option<String>,
    pub respuestas_visibles: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RespuestaPreguntaDetalleDto {
    pub id: i64,
    pub pregunta_id: i64,
    pub enunciado: String,
    pub opcion_id: Option<i64>,
    pub opcion_texto: Option<String>,
    pub respuesta_abierta: Option<String>,
    pub archivo_adjunto: Option<String>,
    pub nombre_archivo: Option<String>,
    pub es_correcta: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RespuestaEstudianteDetalleDto {
    pub id: i64,
    pub estudiante_id: i64,
    pub nombre_estudiante: String,
    pub nota: Option<f32>,
    pub observaciones: Option<String>,
    pub fecha_entrega: Option<NaiveDateTime>,
    pub respuestas_preguntas: Vec<RespuestaPreguntaDetalleDto>,
}

const SELECT_ACT_FULL: &str = r#"
SELECT a.id, a.duracion_minutos, a.titulo, a.tipo, a.descripcion, a.fecha_entrega,
       a.fecha_creacion, a.activa, a.mostrar_respuestas, a.permitir_reintentos, a.hora_entrega,
       pm.id AS pm_id, pm.profesor_id, pm.materia_id, m.nombre AS materia_nombre,
       pm.curso_id, c.grado, c.grupo
FROM actividades a
JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
JOIN materias m ON m.id = pm.materia_id
JOIN cursos c ON c.id = pm.curso_id
"#;

pub fn row_to_actividad_dto(r: &DbRow) -> ActividadDto {
    let tipo = TipoActividad::parse_ci(&r.get_string("tipo")).unwrap_or(TipoActividad::Taller);
    ActividadDto {
        id: r.get_i64("id"),
        duracion_minutos: r.get_opt_i32("duracion_minutos"),
        titulo: r.get_string("titulo"),
        tipo,
        descripcion: r.get_opt_string("descripcion"),
        fecha_entrega: r.get_opt_date("fecha_entrega"),
        fecha_creacion: r.get_opt_datetime("fecha_creacion"),
        profesor_id: r.get_i64("profesor_id"),
        materia_id: r.get_i64("materia_id"),
        materia_nombre: r.get_string("materia_nombre"),
        curso_id: r.get_i64("curso_id"),
        curso_nombre: format!("{}-{}", r.get_i32("grado"), r.get_string("grupo")),
        activa: r.get_bool("activa"),
        mostrar_respuestas: r.get_opt_bool("mostrar_respuestas").unwrap_or(true),
        estado_entrega: None,
        nota: None,
    }
}

pub async fn cargar_actividad_dto(db: &DbPool, id: i64) -> AppResult<ActividadDto> {
    let row = db_fetch_optional!(db, &format!("{SELECT_ACT_FULL} WHERE a.id = ?"), id)?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::ACTIVIDAD_NO_ENCONTRADA, id))?;
    Ok(row_to_actividad_dto(&row))
}

/// Verifica que la actividad exista y pertenezca al profesor (`404` si no existe, `403` si no es dueño).
pub async fn validar_profesor_actividad(
    db: &DbPool,
    usuario_id: i64,
    actividad_id: i64,
) -> AppResult<DbRow> {
    let row = db_fetch_optional!(
        db,
        &format!("{SELECT_ACT_FULL} WHERE a.id = ?"),
        actividad_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ACTIVIDAD_NO_ENCONTRADA, actividad_id))?;

    if row.get_i64("profesor_id") != usuario_id {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }
    Ok(row)
}

pub async fn puede_realizar_actividad(
    db: &DbPool,
    estudiante_id: i64,
    actividad_id: i64,
) -> bool {
    let Ok(Some(est)) = db_fetch_optional!(
        db,
        "SELECT curso_id FROM estudiantes WHERE id = ?",
        estudiante_id
    ) else {
        return false;
    };
    let Ok(Some(act)) = db_fetch_optional!(
        db,
        "SELECT a.activa, a.fecha_creacion, a.fecha_entrega, a.hora_entrega, a.permitir_reintentos, pm.curso_id
         FROM actividades a
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE a.id = ?",
        actividad_id
    ) else {
        return false;
    };

    if !act.get_bool("activa") {
        return false;
    }
    if est.get_opt_i64("curso_id") != act.get_opt_i64("curso_id") {
        return false;
    }
    let now = Local::now().naive_local();
    let Some(f_crea) = act.get_opt_datetime("fecha_creacion") else {
        return false;
    };
    if now < f_crea {
        return false;
    }
    if let Some(f_ent) = act.get_opt_date("fecha_entrega") {
        let h_ent = act
            .get_opt_time("hora_entrega")
            .unwrap_or_else(|| NaiveTime::from_hms_opt(23, 59, 0).unwrap());
        if now > f_ent.and_time(h_ent) {
            return false;
        }
    }
    let permitir_reintentos = act.get_bool("permitir_reintentos");
    if !permitir_reintentos {
        let existe = db_fetch_optional!(
            db,
            "SELECT id FROM respuestas_estudiante WHERE estudiante_id = ? AND actividad_id = ? LIMIT 1",
            estudiante_id,
            actividad_id
        )
        .ok()
        .flatten()
        .is_some();
        if existe {
            return false;
        }
    }
    true
}

fn validar_actividad_create(dto: &ActividadCreateDto) -> AppResult<()> {
    let mut errs = BTreeMap::new();
    let tit = dto.titulo.trim();
    if tit.is_empty() || !(3..=100).contains(&tit.chars().count()) {
        errs.insert(
            "titulo".into(),
            "El título debe tener entre 3 y 100 caracteres".into(),
        );
    }
    if dto.tipo.is_none() {
        errs.insert("tipo".into(), "El tipo es obligatorio".into());
    }
    if dto.descripcion.chars().count() > 500 {
        errs.insert(
            "descripcion".into(),
            "La descripción no puede superar 500 caracteres".into(),
        );
    }
    match dto.fecha_entrega {
        None => {
            errs.insert(
                "fechaEntrega".into(),
                "La fecha de entrega es obligatoria".into(),
            );
        }
        Some(f) if f < Local::now().date_naive() => {
            errs.insert("fechaEntrega".into(), "No puede ser en el pasado".into());
        }
        _ => {}
    }
    match dto.duracion_minutos {
        Some(d) if (1..=300).contains(&d) => {}
        _ => {
            errs.insert(
                "duracionMinutos".into(),
                "Debe estar entre 1 y 300 minutos".into(),
            );
        }
    }
    if dto.materia_id.is_none() {
        errs.insert("materiaId".into(), "La materia es obligatoria".into());
    }
    if dto.curso_id.is_none() {
        errs.insert("cursoId".into(), "El curso es obligatorio".into());
    }
    if !errs.is_empty() {
        return Err(AppError::fields_error(errs));
    }
    Ok(())
}

/// `POST /api/actividades`
pub async fn crear(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppJson(dto): AppJson<ActividadCreateDto>,
) -> AppResult<Json<ActividadDto>> {
    if usuario.rol != Rol::PROFESOR {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }
    validar_actividad_create(&dto)?;

    let materia_id = dto.materia_id.unwrap();
    let curso_id = dto.curso_id.unwrap();

    // Exige asignación existente (nunca crea una asignación implícita)
    let pm_row = db_fetch_optional!(
        &state.db,
        "SELECT id FROM profesor_materia WHERE profesor_id = ? AND materia_id = ? AND curso_id = ?",
        usuario.id,
        materia_id,
        curso_id
    )?
    .ok_or_else(|| AppError::new(ErrorCode::ACCESO_DENEGADO))?;

    let pm_id = pm_row.get_i64("id");
    let now = Local::now().naive_local();
    let hora_entrega = NaiveTime::from_hms_opt(23, 59, 0).unwrap();
    let mostrar = dto.mostrar_respuestas.unwrap_or(true);

    let res = db_execute!(
        &state.db,
        "INSERT INTO actividades (titulo, tipo, descripcion, fecha_entrega, hora_entrega, duracion_minutos, profesor_materia_id, fecha_creacion, permitir_reintentos, mostrar_respuestas, activa)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, ?, 1)",
        dto.titulo.trim(),
        dto.tipo.unwrap().as_upper(),
        dto.descripcion.as_str(),
        dto.fecha_entrega.unwrap(),
        hora_entrega,
        dto.duracion_minutos.unwrap(),
        pm_id,
        now,
        mostrar
    )?;

    Ok(Json(
        cargar_actividad_dto(&state.db, res.last_insert_id).await?,
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActividadesFiltro {
    pub materia_id: Option<i64>,
    pub curso_id: Option<i64>,
}

/// `GET /api/actividades`
pub async fn listar(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppQuery(q): AppQuery<ActividadesFiltro>,
) -> AppResult<Json<Vec<ActividadDto>>> {
    if usuario.rol != Rol::PROFESOR {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }
    let rows = match (q.materia_id, q.curso_id) {
        (Some(mid), Some(cid)) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_ACT_FULL} WHERE pm.profesor_id = ? AND pm.materia_id = ? AND pm.curso_id = ?"),
            usuario.id,
            mid,
            cid
        )?,
        (Some(mid), None) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_ACT_FULL} WHERE pm.profesor_id = ? AND pm.materia_id = ?"),
            usuario.id,
            mid
        )?,
        (None, Some(cid)) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_ACT_FULL} WHERE pm.profesor_id = ? AND pm.curso_id = ?"),
            usuario.id,
            cid
        )?,
        (None, None) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_ACT_FULL} WHERE pm.profesor_id = ?"),
            usuario.id
        )?,
    };
    Ok(Json(rows.iter().map(row_to_actividad_dto).collect()))
}

/// `GET /api/actividades/{id}`
pub async fn obtener(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<ActividadDto>> {
    let row = validar_profesor_actividad(&state.db, usuario.id, id).await?;
    Ok(Json(row_to_actividad_dto(&row)))
}

/// `PUT /api/actividades/{id}`
pub async fn actualizar(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
    AppJson(dto): AppJson<ActividadCreateDto>,
) -> AppResult<Json<ActividadDto>> {
    if usuario.rol != Rol::PROFESOR {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }
    validar_actividad_create(&dto)?;
    let existing = validar_profesor_actividad(&state.db, usuario.id, id).await?;
    let mostrar = dto
        .mostrar_respuestas
        .unwrap_or_else(|| existing.get_opt_bool("mostrar_respuestas").unwrap_or(true));

    db_execute!(
        &state.db,
        "UPDATE actividades
         SET titulo = ?, tipo = ?, descripcion = ?, fecha_entrega = ?, duracion_minutos = ?, mostrar_respuestas = ?
         WHERE id = ?",
        dto.titulo.trim(),
        dto.tipo.unwrap().as_upper(),
        dto.descripcion.as_str(),
        dto.fecha_entrega.unwrap(),
        dto.duracion_minutos.unwrap(),
        mostrar,
        id
    )?;

    Ok(Json(cargar_actividad_dto(&state.db, id).await?))
}

/// `DELETE /api/actividades/{id}` -> `204 No Content`
pub async fn eliminar(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<StatusCode> {
    validar_profesor_actividad(&state.db, usuario.id, id).await?;
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM respuestas_estudiante WHERE actividad_id = ? LIMIT 1",
        id
    )?
    .is_some()
    {
        return Err(AppError::with_message(
            ErrorCode::OPERACION_NO_PERMITIDA,
            "No se puede eliminar una actividad que ya tiene entregas de estudiantes",
        ));
    }
    // Borrar archivos de preguntas/opciones asociadas y luego la actividad (ON DELETE CASCADE)
    let p_files = db_fetch_all!(
        &state.db,
        "SELECT archivo_url FROM preguntas WHERE actividad_id = ? AND archivo_url IS NOT NULL",
        id
    )?;
    for r in p_files {
        state.almacenamiento.eliminar(r.get_opt_string("archivo_url").as_deref()).await;
    }
    db_execute!(&state.db, "DELETE FROM actividades WHERE id = ?", id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct ActivaQuery {
    #[serde(deserialize_with = "crate::models::de_bool_flexible")]
    pub activa: bool,
}

/// `PUT /api/actividades/{id}/estado?activa=...`
pub async fn cambiar_estado(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
    AppQuery(q): AppQuery<ActivaQuery>,
) -> AppResult<Json<ActividadDto>> {
    validar_profesor_actividad(&state.db, usuario.id, id).await?;
    db_execute!(
        &state.db,
        "UPDATE actividades SET activa = ? WHERE id = ?",
        q.activa,
        id
    )?;
    Ok(Json(cargar_actividad_dto(&state.db, id).await?))
}

/// Estadísticas compartidas por `/api/actividades/{id}/estadisticas` y `/api/profesor/actividades/{id}/estadisticas`.
pub async fn calcular_estadisticas_actividad(db: &DbPool, actividad_id: i64, curso_id: i64) -> AppResult<Value> {
    let total_est = db_fetch_one!(
        db,
        "SELECT COUNT(*) AS cnt FROM estudiantes WHERE curso_id = ?",
        curso_id
    )?
    .get_i64("cnt");

    let pregs_cnt = db_fetch_one!(
        db,
        "SELECT COUNT(*) AS cnt FROM preguntas WHERE actividad_id = ?",
        actividad_id
    )?
    .get_i64("cnt");

    let resp_rows = db_fetch_all!(
        db,
        "SELECT entregado, calificado_por, nota FROM respuestas_estudiante WHERE actividad_id = ?",
        actividad_id
    )?;

    let total_resp = resp_rows.len() as i64;
    let mut entregadas = 0i64;
    let mut revisadas = 0i64;
    let mut notas: Vec<f64> = Vec::new();
    for r in resp_rows {
        let ent = r.get_bool("entregado");
        if ent {
            entregadas += 1;
            if r.get_opt_i64("calificado_por").is_some() {
                revisadas += 1;
            }
            if let Some(n) = r.get_opt_f64("nota") {
                notas.push(n);
            }
        }
    }

    let en_curso = total_resp - entregadas;
    let sin_iniciar = (total_est - total_resp).max(0);
    let porcentaje_entregas = if total_est == 0 {
        0.0
    } else {
        (entregadas as f64 * 1000.0 / total_est as f64 + 0.5).floor() / 10.0
    };

    let (promedio, nota_max, nota_min) = if notas.is_empty() {
        (None, None, None)
    } else {
        let sum: f64 = notas.iter().sum();
        let avg = sum / notas.len() as f64;
        let max = notas.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let min = notas.iter().copied().fold(f64::INFINITY, f64::min);
        (
            redondear_nota(Some(avg)).map(f64::from),
            redondear_nota(Some(max)).map(f64::from),
            redondear_nota(Some(min)).map(f64::from),
        )
    };

    Ok(json!({
        "totalEstudiantes": total_est,
        "entregasRealizadas": entregadas,
        "totalEntregas": entregadas,
        "porcentajeEntregas": porcentaje_entregas,
        "enCurso": en_curso,
        "sinIniciar": sin_iniciar,
        "revisadas": revisadas,
        "promedio": promedio,
        "notaMaxima": nota_max,
        "maxima": nota_max,
        "notaMinima": nota_min,
        "minima": nota_min,
        "preguntas": pregs_cnt
    }))
}

/// `GET /api/actividades/{id}/estadisticas`
pub async fn estadisticas(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Value>> {
    let row = validar_profesor_actividad(&state.db, usuario.id, id).await?;
    let curso_id = row.get_i64("curso_id");
    Ok(Json(
        calcular_estadisticas_actividad(&state.db, id, curso_id).await?,
    ))
}

/// Dashboard compartido por `/api/actividades/dashboard` y `/api/profesor/dashboard` (consultas en paralelo).
pub async fn calcular_dashboard_profesor(db: &DbPool, profesor_id: i64) -> AppResult<Value> {
    let hace_7 = Local::now().naive_local() - Duration::days(7);

    let (act_stats, cursos_row, est_row, pend_row) = tokio::try_join!(
        async {
            db_fetch_one!(
                db,
                "SELECT COUNT(*) AS total,
                        SUM(CASE WHEN a.activa = 1 THEN 1 ELSE 0 END) AS activas,
                        SUM(CASE WHEN a.fecha_creacion > ? THEN 1 ELSE 0 END) AS recientes
                 FROM actividades a
                 JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
                 WHERE pm.profesor_id = ?",
                hace_7,
                profesor_id
            )
        },
        async {
            db_fetch_one!(
                db,
                "SELECT COUNT(DISTINCT curso_id) AS cnt FROM profesor_materia WHERE profesor_id = ?",
                profesor_id
            )
        },
        async {
            db_fetch_one!(
                db,
                "SELECT COUNT(DISTINCT e.id) AS cnt
                 FROM estudiantes e
                 JOIN profesor_materia pm ON pm.curso_id = e.curso_id
                 WHERE pm.profesor_id = ?",
                profesor_id
            )
        },
        async {
            db_fetch_one!(
                db,
                "SELECT COUNT(*) AS cnt
                 FROM respuestas_estudiante r
                 JOIN actividades a ON a.id = r.actividad_id
                 JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
                 WHERE pm.profesor_id = ?
                   AND r.entregado = 1
                   AND r.calificado_por IS NULL
                   AND EXISTS (SELECT 1 FROM preguntas p WHERE p.actividad_id = a.id AND p.tipo = 'RESPUESTA_ABIERTA')",
                profesor_id
            )
        }
    )?;

    Ok(json!({
        "totalActividades": act_stats.get_i64("total"),
        "actividadesRecientes": act_stats.get_opt_i64("recientes").unwrap_or(0),
        "cursosAsignados": cursos_row.get_i64("cnt"),
        "totalEstudiantes": est_row.get_i64("cnt"),
        "actividadesActivas": act_stats.get_opt_i64("activas").unwrap_or(0),
        "entregasPendientes": pend_row.get_i64("cnt")
    }))
}

/// `GET /api/actividades/dashboard`
pub async fn dashboard(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
) -> AppResult<Json<Value>> {
    Ok(Json(
        calcular_dashboard_profesor(&state.db, usuario.id).await?,
    ))
}

/// `POST /api/actividades/{id}/clonar` (deep copy de actividad, preguntas y opciones)
pub async fn clonar(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<ActividadDto>> {
    let orig = validar_profesor_actividad(&state.db, usuario.id, id).await?;
    let nuevo_titulo = format!("{} (Copia)", orig.get_string("titulo"));
    let now = Local::now().naive_local();

    let res = db_execute!(
        &state.db,
        "INSERT INTO actividades (titulo, tipo, descripcion, fecha_entrega, hora_entrega, duracion_minutos, profesor_materia_id, fecha_creacion, permitir_reintentos, mostrar_respuestas, activa)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1)",
        nuevo_titulo.as_str(),
        orig.get_string("tipo"),
        orig.get_opt_string("descripcion"),
        orig.get_opt_date("fecha_entrega"),
        orig.get_opt_time("hora_entrega")
            .unwrap_or_else(|| NaiveTime::from_hms_opt(23, 59, 0).unwrap()),
        orig.get_opt_i32("duracion_minutos"),
        orig.get_i64("pm_id"),
        now,
        orig.get_bool("permitir_reintentos"),
        orig.get_opt_bool("mostrar_respuestas").unwrap_or(true)
    )?;
    let nueva_act_id = res.last_insert_id;

    let pregs = db_fetch_all!(
        &state.db,
        "SELECT id, enunciado, tipo, archivo_url, archivo_tipo FROM preguntas WHERE actividad_id = ? ORDER BY id ASC",
        id
    )?;
    for p in pregs {
        let old_pid = p.get_i64("id");
        let pr = db_execute!(
            &state.db,
            "INSERT INTO preguntas (actividad_id, enunciado, tipo, archivo_url, archivo_tipo) VALUES (?, ?, ?, ?, ?)",
            nueva_act_id,
            p.get_string("enunciado"),
            p.get_string("tipo"),
            p.get_opt_string("archivo_url"),
            p.get_opt_string("archivo_tipo")
        )?;
        let new_pid = pr.last_insert_id;

        let ops = db_fetch_all!(
            &state.db,
            "SELECT texto, es_correcta, archivo_url, archivo_tipo, nombre_archivo, tiene_archivo
             FROM opciones WHERE pregunta_id = ? ORDER BY id ASC",
            old_pid
        )?;
        for o in ops {
            db_execute!(
                &state.db,
                "INSERT INTO opciones (pregunta_id, texto, es_correcta, archivo_url, archivo_tipo, nombre_archivo, tiene_archivo)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
                new_pid,
                o.get_string("texto"),
                o.get_bool("es_correcta"),
                o.get_opt_string("archivo_url"),
                o.get_opt_string("archivo_tipo"),
                o.get_opt_string("nombre_archivo"),
                o.get_opt_bool("tiene_archivo").unwrap_or(false)
            )?;
        }
    }

    Ok(Json(cargar_actividad_dto(&state.db, nueva_act_id).await?))
}

#[derive(Debug, Deserialize)]
pub struct BuscarQuery {
    pub titulo: String,
}

/// `GET /api/actividades/buscar?titulo=...`
pub async fn buscar(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppQuery(q): AppQuery<BuscarQuery>,
) -> AppResult<Json<Vec<ActividadDto>>> {
    let patron = format!("%{}%", q.titulo.to_lowercase());
    let rows = db_fetch_all!(
        &state.db,
        &format!("{SELECT_ACT_FULL} WHERE pm.profesor_id = ? AND LOWER(a.titulo) LIKE ?"),
        usuario.id,
        patron
    )?;
    Ok(Json(rows.iter().map(row_to_actividad_dto).collect()))
}

/// `GET /api/actividades/{id}/resultados`
pub async fn resultados(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Vec<ResultadoActividadDto>>> {
    validar_profesor_actividad(&state.db, usuario.id, id).await?;
    let rows = db_fetch_all!(
        &state.db,
        "SELECT r.estudiante_id, r.nota, r.observaciones, r.fecha_entrega, u.nombre
         FROM respuestas_estudiante r
         JOIN usuarios u ON u.id = r.estudiante_id
         WHERE r.actividad_id = ?",
        id
    )?;
    let list = rows
        .into_iter()
        .map(|r| ResultadoActividadDto {
            actividad_id: id,
            estudiante_id: r.get_i64("estudiante_id"),
            nota: r.get_opt_f32("nota"),
            resultados_preguntas: None,
            observaciones: r.get_opt_string("observaciones"),
            nombre_estudiante: Some(r.get_string("nombre")),
            fecha_entrega: Some(
                r.get_opt_datetime("fecha_entrega")
                    .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| "Pendiente".to_string()),
            ),
            respuestas_visibles: true,
        })
        .collect();
    Ok(Json(list))
}

/// `GET /api/actividades/{id}/respuestas/{estudianteId}`
pub async fn detalle_respuesta(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath((id, estudiante_id)): AppPath<(i64, i64)>,
) -> AppResult<Json<RespuestaEstudianteDetalleDto>> {
    validar_profesor_actividad(&state.db, usuario.id, id).await?;
    let re = db_fetch_optional!(
        &state.db,
        "SELECT r.id, r.estudiante_id, r.nota, r.observaciones, r.fecha_entrega, u.nombre, u.apellido
         FROM respuestas_estudiante r
         JOIN usuarios u ON u.id = r.estudiante_id
         WHERE r.actividad_id = ? AND r.estudiante_id = ?
         ORDER BY r.entregado DESC, r.id DESC LIMIT 1",
        id,
        estudiante_id
    )?
    .ok_or_else(|| AppError::new(ErrorCode::RESPUESTA_NO_ENCONTRADA))?;

    let re_id = re.get_i64("id");
    let rp_rows = db_fetch_all!(
        &state.db,
        "SELECT rp.id, rp.pregunta_id, p.enunciado, rp.opcion_id, o.texto AS opcion_texto,
                rp.respuesta_abierta, rp.nombre_archivo, rp.es_correcta
         FROM respuestas_pregunta rp
         JOIN preguntas p ON p.id = rp.pregunta_id
         LEFT JOIN opciones o ON o.id = rp.opcion_id
         WHERE rp.respuesta_estudiante_id = ?
         ORDER BY rp.pregunta_id ASC",
        re_id
    )?;

    let rps = rp_rows
        .into_iter()
        .map(|r| RespuestaPreguntaDetalleDto {
            id: r.get_i64("id"),
            pregunta_id: r.get_i64("pregunta_id"),
            enunciado: r.get_string("enunciado"),
            opcion_id: r.get_opt_i64("opcion_id"),
            opcion_texto: r.get_opt_string("opcion_texto"),
            respuesta_abierta: r.get_opt_string("respuesta_abierta"),
            archivo_adjunto: None,
            nombre_archivo: r.get_opt_string("nombre_archivo"),
            es_correcta: r.get_opt_bool("es_correcta"),
        })
        .collect();

    Ok(Json(RespuestaEstudianteDetalleDto {
        id: re_id,
        estudiante_id,
        nombre_estudiante: format!("{} {}", re.get_string("nombre"), re.get_string("apellido"))
            .trim()
            .to_string(),
        nota: re.get_opt_f32("nota"),
        observaciones: re.get_opt_string("observaciones"),
        fecha_entrega: re.get_opt_datetime("fecha_entrega"),
        respuestas_preguntas: rps,
    }))
}

#[derive(Debug, Deserialize)]
pub struct ActualizarNotaQuery {
    pub nota: f32,
    pub observaciones: Option<String>,
}

/// `PUT /api/actividades/{id}/notas/{estudianteId}?nota=...&observaciones=...`
pub async fn actualizar_nota(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath((id, estudiante_id)): AppPath<(i64, i64)>,
    AppQuery(q): AppQuery<ActualizarNotaQuery>,
) -> AppResult<Json<Value>> {
    validar_profesor_actividad(&state.db, usuario.id, id).await?;
    let nota = validar_nota(Some(q.nota))?;

    let re = db_fetch_optional!(
        &state.db,
        "SELECT id, observaciones FROM respuestas_estudiante
         WHERE actividad_id = ? AND estudiante_id = ?
         ORDER BY entregado DESC, id DESC LIMIT 1",
        id,
        estudiante_id
    )?
    .ok_or_else(|| AppError::new(ErrorCode::RESPUESTA_NO_ENCONTRADA))?;
    let re_id = re.get_i64("id");
    let obs = q.observaciones.or_else(|| re.get_opt_string("observaciones"));
    let cal_por = if usuario.rol == Rol::PROFESOR {
        Some(usuario.id)
    } else {
        None
    };

    db_execute!(
        &state.db,
        "UPDATE respuestas_estudiante SET nota = ?, observaciones = ?, calificado_por = COALESCE(?, calificado_por) WHERE id = ?",
        nota as f64,
        obs.as_deref(),
        cal_por,
        re_id
    )?;

    Ok(Json(json!({
        "id": re_id,
        "actividadId": id,
        "estudianteId": estudiante_id,
        "nota": nota,
        "observaciones": obs
    })))
}

/// `GET /api/actividades/{id}/preguntas` (ESTUDIANTE, PROFESOR, ADMIN — sin N+1: 2 consultas SQL).
pub async fn obtener_preguntas(
    State(state): State<Arc<AppState>>,
    AuthUser(usuario): AuthUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<Response> {
    let tiene_permiso = match usuario.rol {
        Rol::PROFESOR => {
            db_fetch_optional!(
                &state.db,
                "SELECT a.id FROM actividades a
                 JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
                 WHERE a.id = ? AND pm.profesor_id = ?",
                id,
                usuario.id
            )?
            .is_some()
        }
        Rol::ESTUDIANTE => puede_realizar_actividad(&state.db, usuario.id, id).await,
        Rol::ADMIN => false,
    };

    if !tiene_permiso {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }

    let act = db_fetch_optional!(
        &state.db,
        "SELECT id, titulo, descripcion, duracion_minutos, fecha_entrega FROM actividades WHERE id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ACTIVIDAD_NO_ENCONTRADA, id))?;

    let pregs_rows = db_fetch_all!(
        &state.db,
        "SELECT id, enunciado, tipo, archivo_url, archivo_tipo, nombre_archivo
         FROM preguntas WHERE actividad_id = ? ORDER BY id ASC",
        id
    )?;

    let ops_rows = db_fetch_all!(
        &state.db,
        "SELECT o.id, o.pregunta_id, o.texto, o.es_correcta, o.archivo_url, o.nombre_archivo, o.tiene_archivo
         FROM opciones o
         JOIN preguntas p ON p.id = o.pregunta_id
         WHERE p.actividad_id = ?
         ORDER BY o.id ASC",
        id
    )?;

    let ocultar = usuario.rol == Rol::ESTUDIANTE;
    let mut ops_map: HashMap<i64, Vec<OpcionDto>> = HashMap::new();
    for o in ops_rows {
        let oid = o.get_i64("id");
        let pid = o.get_i64("pregunta_id");
        let tiene = o
            .get_opt_string("archivo_url")
            .is_some_and(|s| !s.trim().is_empty());
        ops_map.entry(pid).or_default().push(OpcionDto {
            id: oid,
            texto: o.get_string("texto"),
            es_correcta: if ocultar {
                None
            } else {
                Some(o.get_bool("es_correcta"))
            },
            archivo_disponible: tiene,
            nombre_archivo: o.get_opt_string("nombre_archivo"),
            archivo_url: tiene.then(|| format!("/api/preguntas/opciones/{oid}/archivo")),
        });
    }

    let preguntas: Vec<PreguntaConOpcionesDto> = pregs_rows
        .into_iter()
        .map(|p| {
            let pid = p.get_i64("id");
            let tipo =
                TipoPregunta::parse(&p.get_string("tipo")).unwrap_or(TipoPregunta::OpcionMultiple);
            let archivo_disp = p
                .get_opt_string("archivo_url")
                .is_some_and(|s| !s.trim().is_empty());
            let archivo_tipo = p.get_opt_string("archivo_tipo");
            let es_img = archivo_tipo
                .as_deref()
                .is_some_and(|t| t.starts_with("image/"));
            PreguntaConOpcionesDto {
                id: pid,
                enunciado: p.get_string("enunciado"),
                tipo,
                opciones: ops_map.remove(&pid).unwrap_or_default(),
                archivo_disponible: archivo_disp,
                nombre_archivo: p.get_opt_string("nombre_archivo"),
                archivo_url: archivo_disp.then(|| format!("/api/preguntas/{pid}/archivo")),
                archivo_tipo,
                archivo_es_imagen: es_img,
            }
        })
        .collect();

    Ok(Json(ActividadConPreguntasDto {
        id: act.get_i64("id"),
        titulo: act.get_string("titulo"),
        descripcion: act.get_opt_string("descripcion"),
        duracion_minutos: act.get_opt_i32("duracion_minutos"),
        fecha_entrega: act.get_opt_date("fecha_entrega"),
        preguntas,
    })
    .into_response())
}
