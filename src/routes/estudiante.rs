use crate::db::DbPool;
use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{AppJson, AppPath, AppQuery, EstudianteOAdmin};
use crate::models::{Materia, Rol, TipoActividad, TipoPregunta};
use crate::routes::actividades::{
    ActividadDto, ResultadoActividadDto, ResultadoPreguntaDto, puede_realizar_actividad,
};
use crate::services::notas::{Boletin, generar_boletin};
use crate::services::reportes::{boletin_pdf, sanitize_filename_segment};
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_optional};
use axum::{
    Json,
    body::Body,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use chrono::{Local, NaiveDateTime, NaiveTime};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodoOptQuery {
    pub periodo_id: Option<i64>,
}

fn verificar_acceso(usuario: &crate::models::UsuarioDb, estudiante_id: i64) -> AppResult<()> {
    if usuario.id == estudiante_id || usuario.rol == Rol::ADMIN {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::ACCESO_DENEGADO))
    }
}

/// `GET /api/estudiante/{id}/notas`
pub async fn notas(
    State(state): State<Arc<AppState>>,
    EstudianteOAdmin(usuario): EstudianteOAdmin,
    AppPath(id): AppPath<i64>,
    AppQuery(q): AppQuery<PeriodoOptQuery>,
) -> AppResult<Json<Boletin>> {
    verificar_acceso(&usuario, id)?;
    let boletin = generar_boletin(
        &state.db,
        id,
        q.periodo_id,
        state.config.nota_minima_aprobatoria,
        state.config.vencidas_cuentan_cero,
    )
    .await?;
    Ok(Json(boletin))
}

/// `GET /api/estudiante/{id}/notas/pdf`
pub async fn notas_pdf(
    State(state): State<Arc<AppState>>,
    EstudianteOAdmin(usuario): EstudianteOAdmin,
    AppPath(id): AppPath<i64>,
    AppQuery(q): AppQuery<PeriodoOptQuery>,
) -> AppResult<Response> {
    verificar_acceso(&usuario, id)?;
    let boletin = generar_boletin(
        &state.db,
        id,
        q.periodo_id,
        state.config.nota_minima_aprobatoria,
        state.config.vencidas_cuentan_cero,
    )
    .await?;
    let pdf = boletin_pdf(&boletin);
    let fname = format!(
        "boletin-{}.pdf",
        sanitize_filename_segment(&boletin.identificacion)
    );
    let mut resp = Response::new(Body::from(pdf));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{fname}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

/// `GET /api/estudiante/{id}/materias`
pub async fn materias(
    State(state): State<Arc<AppState>>,
    EstudianteOAdmin(usuario): EstudianteOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Vec<Materia>>> {
    verificar_acceso(&usuario, id)?;
    let est = db_fetch_optional!(
        &state.db,
        "SELECT curso_id FROM estudiantes WHERE id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ESTUDIANTE_NO_ENCONTRADO, id))?;

    let curso_id = est.get_opt_i64("curso_id").ok_or_else(|| {
        AppError::with_message(
            ErrorCode::OPERACION_NO_PERMITIDA,
            "El estudiante no tiene curso asignado",
        )
    })?;

    let rows = db_fetch_all!(
        &state.db,
        "SELECT DISTINCT m.id, m.nombre
         FROM profesor_materia pm
         JOIN materias m ON m.id = pm.materia_id
         WHERE pm.curso_id = ?",
        curso_id
    )?;
    if rows.is_empty() {
        return Err(AppError::with_message(
            ErrorCode::OPERACION_NO_PERMITIDA,
            "El curso no tiene materias asignadas",
        ));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for r in rows {
        let mid = r.get_i64("id");
        if seen.insert(mid) {
            out.push(Materia {
                id: mid,
                nombre: r.get_string("nombre"),
            });
        }
    }
    Ok(Json(out))
}

async fn listar_actividades_estudiante_enriquecidas(
    db: &DbPool,
    estudiante_id: i64,
    materia_id: Option<i64>,
) -> AppResult<Vec<ActividadDto>> {
    let est = db_fetch_optional!(
        db,
        "SELECT curso_id FROM estudiantes WHERE id = ?",
        estudiante_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ESTUDIANTE_NO_ENCONTRADO, estudiante_id))?;

    let Some(curso_id) = est.get_opt_i64("curso_id") else {
        return Ok(Vec::new());
    };

    let act_rows = match materia_id {
        Some(mid) => db_fetch_all!(
            db,
            "SELECT a.id, a.duracion_minutos, a.titulo, a.tipo, a.descripcion, a.fecha_entrega,
                    a.hora_entrega, a.fecha_creacion, a.activa, a.mostrar_respuestas,
                    pm.profesor_id, pm.materia_id, m.nombre AS materia_nombre,
                    pm.curso_id, c.grado, c.grupo
             FROM actividades a
             JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
             JOIN materias m ON m.id = pm.materia_id
             JOIN cursos c ON c.id = pm.curso_id
             WHERE pm.curso_id = ? AND pm.materia_id = ?",
            curso_id,
            mid
        )?,
        None => db_fetch_all!(
            db,
            "SELECT a.id, a.duracion_minutos, a.titulo, a.tipo, a.descripcion, a.fecha_entrega,
                    a.hora_entrega, a.fecha_creacion, a.activa, a.mostrar_respuestas,
                    pm.profesor_id, pm.materia_id, m.nombre AS materia_nombre,
                    pm.curso_id, c.grado, c.grupo
             FROM actividades a
             JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
             JOIN materias m ON m.id = pm.materia_id
             JOIN cursos c ON c.id = pm.curso_id
             WHERE pm.curso_id = ?",
            curso_id
        )?,
    };

    let resp_rows = db_fetch_all!(
        db,
        "SELECT actividad_id, entregado, nota FROM respuestas_estudiante WHERE estudiante_id = ?",
        estudiante_id
    )?;
    let mut resp_map: HashMap<i64, (bool, Option<f32>)> = HashMap::new();
    for r in resp_rows {
        let aid = r.get_i64("actividad_id");
        let ent = r.get_bool("entregado");
        let nota = r.get_opt_f32("nota");
        resp_map
            .entry(aid)
            .and_modify(|prev| {
                if !prev.0 && ent {
                    *prev = (ent, nota);
                }
            })
            .or_insert((ent, nota));
    }

    let now = Local::now().naive_local();
    let list = act_rows
        .into_iter()
        .map(|r| {
            let aid = r.get_i64("id");
            let fecha_entrega = r.get_opt_date("fecha_entrega");
            let hora_entrega = r
                .get_opt_time("hora_entrega")
                .unwrap_or_else(|| NaiveTime::from_hms_opt(23, 59, 0).unwrap());
            let (estado_entrega, nota) = match resp_map.get(&aid) {
                Some(&(true, n)) => ("ENTREGADA".to_string(), n),
                other => {
                    if fecha_entrega.is_some_and(|d| now > d.and_time(hora_entrega)) {
                        ("VENCIDA".to_string(), None)
                    } else if other.is_some() {
                        ("EN_CURSO".to_string(), None)
                    } else {
                        ("PENDIENTE".to_string(), None)
                    }
                }
            };
            ActividadDto {
                id: aid,
                duracion_minutos: r.get_opt_i32("duracion_minutos"),
                titulo: r.get_string("titulo"),
                tipo: TipoActividad::parse_ci(&r.get_string("tipo"))
                    .unwrap_or(TipoActividad::Taller),
                descripcion: r.get_opt_string("descripcion"),
                fecha_entrega,
                fecha_creacion: r.get_opt_datetime("fecha_creacion"),
                profesor_id: r.get_i64("profesor_id"),
                materia_id: r.get_i64("materia_id"),
                materia_nombre: r.get_string("materia_nombre"),
                curso_id: r.get_i64("curso_id"),
                curso_nombre: format!("{}-{}", r.get_i32("grado"), r.get_string("grupo")),
                activa: r.get_bool("activa"),
                mostrar_respuestas: r.get_opt_bool("mostrar_respuestas").unwrap_or(true),
                estado_entrega: Some(estado_entrega),
                nota,
            }
        })
        .collect();
    Ok(list)
}

/// `GET /api/estudiante/{id}/actividades`
pub async fn actividades(
    State(state): State<Arc<AppState>>,
    EstudianteOAdmin(usuario): EstudianteOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Vec<ActividadDto>>> {
    verificar_acceso(&usuario, id)?;
    Ok(Json(
        listar_actividades_estudiante_enriquecidas(&state.db, id, None).await?,
    ))
}

/// `GET /api/estudiante/{id}/materias/{materiaId}/actividades`
pub async fn actividades_por_materia(
    State(state): State<Arc<AppState>>,
    EstudianteOAdmin(usuario): EstudianteOAdmin,
    AppPath((id, materia_id)): AppPath<(i64, i64)>,
) -> AppResult<Json<Vec<ActividadDto>>> {
    verificar_acceso(&usuario, id)?;
    Ok(Json(
        listar_actividades_estudiante_enriquecidas(&state.db, id, Some(materia_id)).await?,
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RespuestaPreguntaInput {
    pub pregunta_id: i64,
    pub opcion_id: Option<i64>,
    pub respuesta_abierta: Option<String>,
    pub archivo_adjunto: Option<String>,
    pub nombre_archivo: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActividadResueltaInput {
    pub actividad_id: Option<i64>,
    pub estudiante_id: Option<i64>,
    pub fecha_envio: Option<NaiveDateTime>,
    pub respuestas: Option<Vec<RespuestaPreguntaInput>>,
    pub duracion_minutos: Option<i32>,
    pub observaciones: Option<String>,
}

/// `POST /api/estudiante/{id}/actividades/{actividadId}/resolver`
/// Solo el propio estudiante puede entregar (ni siquiera ADMIN).
pub async fn resolver_actividad(
    State(state): State<Arc<AppState>>,
    EstudianteOAdmin(usuario): EstudianteOAdmin,
    AppPath((estudiante_id, actividad_id)): AppPath<(i64, i64)>,
    AppJson(input): AppJson<ActividadResueltaInput>,
) -> AppResult<Json<ResultadoActividadDto>> {
    if usuario.id != estudiante_id {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }

    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM estudiantes WHERE id = ?",
        estudiante_id
    )?
    .is_none()
    {
        return Err(AppError::not_found_id(
            ErrorCode::ESTUDIANTE_NO_ENCONTRADO,
            estudiante_id,
        ));
    }
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM actividades WHERE id = ?",
        actividad_id
    )?
    .is_none()
    {
        return Err(AppError::not_found_id(
            ErrorCode::ACTIVIDAD_NO_ENCONTRADA,
            actividad_id,
        ));
    }

    if !puede_realizar_actividad(&state.db, estudiante_id, actividad_id).await {
        return Err(AppError::new(ErrorCode::ACTIVIDAD_NO_DISPONIBLE));
    }

    // Cargar preguntas y opciones de la actividad en 2 consultas
    let preg_rows = db_fetch_all!(
        &state.db,
        "SELECT id, enunciado, tipo FROM preguntas WHERE actividad_id = ? ORDER BY id ASC",
        actividad_id
    )?;
    let op_rows = db_fetch_all!(
        &state.db,
        "SELECT o.id, o.pregunta_id, o.texto, o.es_correcta
         FROM opciones o
         JOIN preguntas p ON p.id = o.pregunta_id
         WHERE p.actividad_id = ?",
        actividad_id
    )?;

    let mut preg_tipo_map: HashMap<i64, TipoPregunta> = HashMap::new();
    let mut total_objetivas = 0usize;
    for p in &preg_rows {
        let pid = p.get_i64("id");
        let tipo = TipoPregunta::parse(&p.get_string("tipo")).unwrap_or(TipoPregunta::OpcionMultiple);
        if tipo != TipoPregunta::RespuestaAbierta {
            total_objetivas += 1;
        }
        preg_tipo_map.insert(pid, tipo);
    }

    let mut ops_por_preg: HashMap<i64, HashMap<i64, bool>> = HashMap::new();
    for o in &op_rows {
        ops_por_preg
            .entry(o.get_i64("pregunta_id"))
            .or_default()
            .insert(o.get_i64("id"), o.get_bool("es_correcta"));
    }

    // Reutilizar RespuestaEstudiante existente en reintento (limpiando respuestas previas)
    let now = Local::now().naive_local();
    let re_id = if let Some(existing) = db_fetch_optional!(
        &state.db,
        "SELECT id FROM respuestas_estudiante WHERE estudiante_id = ? AND actividad_id = ? LIMIT 1",
        estudiante_id,
        actividad_id
    )? {
        let rid = existing.get_i64("id");
        db_execute!(
            &state.db,
            "DELETE FROM respuestas_pregunta WHERE respuesta_estudiante_id = ?",
            rid
        )?;
        rid
    } else {
        let ins = db_execute!(
            &state.db,
            "INSERT INTO respuestas_estudiante (estudiante_id, actividad_id, entregado, fecha_inicio)
             VALUES (?, ?, 0, ?)",
            estudiante_id,
            actividad_id,
            now
        )?;
        ins.last_insert_id
    };

    // Deduplicar respuestas por preguntaId (última gana), ignorando preguntas ajenas
    let mut orden_pids: Vec<i64> = Vec::new();
    let mut dedup: HashMap<i64, RespuestaPreguntaInput> = HashMap::new();
    for item in input.respuestas.unwrap_or_default() {
        if !preg_tipo_map.contains_key(&item.pregunta_id) {
            continue;
        }
        if !dedup.contains_key(&item.pregunta_id) {
            orden_pids.push(item.pregunta_id);
        }
        dedup.insert(item.pregunta_id, item);
    }

    let mut correctas = 0usize;
    for pid in orden_pids {
        let Some(item) = dedup.remove(&pid) else {
            continue;
        };
        let tipo = preg_tipo_map[&pid];
        match tipo {
            TipoPregunta::RespuestaAbierta => {
                db_execute!(
                    &state.db,
                    "INSERT INTO respuestas_pregunta (respuesta_estudiante_id, estudiante_id, pregunta_id, respuesta_abierta, archivo_adjunto, nombre_archivo, es_correcta)
                     VALUES (?, ?, ?, ?, ?, ?, NULL)",
                    re_id,
                    estudiante_id,
                    pid,
                    item.respuesta_abierta.as_deref(),
                    item.archivo_adjunto.as_deref(),
                    item.nombre_archivo.as_deref()
                )?;
            }
            TipoPregunta::OpcionMultiple | TipoPregunta::VerdaderoFalso => {
                let (opt_id, es_ok) = match item.opcion_id {
                    Some(oid) => match ops_por_preg.get(&pid).and_then(|m| m.get(&oid)) {
                        Some(&ok) => {
                            if ok {
                                correctas += 1;
                            }
                            (Some(oid), Some(ok))
                        }
                        None => (None, None),
                    },
                    None => (None, None),
                };
                db_execute!(
                    &state.db,
                    "INSERT INTO respuestas_pregunta (respuesta_estudiante_id, estudiante_id, pregunta_id, opcion_id, es_correcta)
                     VALUES (?, ?, ?, ?, ?)",
                    re_id,
                    estudiante_id,
                    pid,
                    opt_id,
                    es_ok
                )?;
            }
        }
    }

    let nota = if total_objetivas == 0 {
        0.0f32
    } else {
        let raw = (correctas as f64) * 5.0 / (total_objetivas as f64);
        let rounded = ((raw * 10.0 + 0.5).floor() / 10.0) as f32;
        rounded.min(5.0)
    };

    db_execute!(
        &state.db,
        "UPDATE respuestas_estudiante
         SET entregado = 1, fecha_entrega = ?, nota = ?, duracion_minutos = COALESCE(?, duracion_minutos), observaciones = COALESCE(?, observaciones)
         WHERE id = ?",
        now,
        nota as f64,
        input.duracion_minutos,
        input.observaciones.as_deref(),
        re_id
    )?;

    Ok(Json(
        construir_resultado_actividad(&state.db, estudiante_id, actividad_id).await?,
    ))
}

/// `GET /api/estudiante/{id}/actividades/{actividadId}/resultado`
pub async fn resultado_actividad(
    State(state): State<Arc<AppState>>,
    EstudianteOAdmin(usuario): EstudianteOAdmin,
    AppPath((estudiante_id, actividad_id)): AppPath<(i64, i64)>,
) -> AppResult<Json<ResultadoActividadDto>> {
    verificar_acceso(&usuario, estudiante_id)?;
    Ok(Json(
        construir_resultado_actividad(&state.db, estudiante_id, actividad_id).await?,
    ))
}

async fn construir_resultado_actividad(
    db: &DbPool,
    estudiante_id: i64,
    actividad_id: i64,
) -> AppResult<ResultadoActividadDto> {
    let re = db_fetch_optional!(
        db,
        "SELECT r.id, r.nota, r.observaciones, a.mostrar_respuestas
         FROM respuestas_estudiante r
         JOIN actividades a ON a.id = r.actividad_id
         WHERE r.estudiante_id = ? AND r.actividad_id = ?
         ORDER BY r.entregado DESC, r.id DESC LIMIT 1",
        estudiante_id,
        actividad_id
    )?
    .ok_or_else(|| AppError::new(ErrorCode::RESPUESTA_NO_ENCONTRADA))?;

    let visibles = re.get_opt_bool("mostrar_respuestas").unwrap_or(true);
    let nota = re.get_opt_f32("nota");
    let observaciones = re.get_opt_string("observaciones");

    if !visibles {
        return Ok(ResultadoActividadDto {
            actividad_id,
            estudiante_id,
            nota,
            resultados_preguntas: Some(Vec::new()),
            observaciones,
            nombre_estudiante: None,
            fecha_entrega: None,
            respuestas_visibles: false,
        });
    }

    let re_id = re.get_i64("id");
    let rp_rows = db_fetch_all!(
        db,
        "SELECT rp.pregunta_id, p.enunciado, p.tipo, rp.opcion_id, o.texto AS opcion_texto,
                rp.respuesta_abierta, rp.es_correcta
         FROM respuestas_pregunta rp
         JOIN preguntas p ON p.id = rp.pregunta_id
         LEFT JOIN opciones o ON o.id = rp.opcion_id
         WHERE rp.respuesta_estudiante_id = ?
         ORDER BY rp.id ASC",
        re_id
    )?;

    let correctas_rows = db_fetch_all!(
        db,
        "SELECT o.pregunta_id, o.texto
         FROM opciones o
         JOIN preguntas p ON p.id = o.pregunta_id
         WHERE p.actividad_id = ? AND o.es_correcta = 1",
        actividad_id
    )?;
    let mut correcta_por_preg: HashMap<i64, String> = HashMap::new();
    for r in correctas_rows {
        correcta_por_preg
            .entry(r.get_i64("pregunta_id"))
            .or_insert_with(|| r.get_string("texto"));
    }

    let mut vistos = HashSet::new();
    let mut resultados = Vec::new();
    for r in rp_rows {
        let pid = r.get_i64("pregunta_id");
        if !vistos.insert(pid) {
            continue;
        }
        let tipo = TipoPregunta::parse(&r.get_string("tipo")).unwrap_or(TipoPregunta::OpcionMultiple);
        let es_ok = r.get_opt_bool("es_correcta").unwrap_or(false);
        let (resp_est, resp_corr, retro) = match tipo {
            TipoPregunta::RespuestaAbierta => {
                let txt = r.get_opt_string("respuesta_abierta");
                let shown = txt.as_deref().unwrap_or("[Vacía]");
                (
                    txt.clone(),
                    None,
                    format!("Respuesta enviada: {shown}\n(Requiere revisión manual)"),
                )
            }
            TipoPregunta::OpcionMultiple | TipoPregunta::VerdaderoFalso => {
                let op_txt = r.get_opt_string("opcion_texto");
                let corr_txt = correcta_por_preg.get(&pid).cloned();
                let feedback = if r.get_opt_i64("opcion_id").is_none() {
                    "No se seleccionó ninguna opción".to_string()
                } else if es_ok {
                    "Respuesta correcta".to_string()
                } else {
                    format!(
                        "Respuesta incorrecta. La opción correcta era: {}",
                        corr_txt.as_deref().unwrap_or("No definida")
                    )
                };
                (op_txt, corr_txt, feedback)
            }
        };

        resultados.push(ResultadoPreguntaDto {
            pregunta_id: pid,
            es_correcta: es_ok,
            retroalimentacion: Some(retro),
            enunciado: Some(r.get_string("enunciado")),
            respuesta_estudiante: resp_est,
            respuesta_correcta: resp_corr,
        });
    }

    Ok(ResultadoActividadDto {
        actividad_id,
        estudiante_id,
        nota,
        resultados_preguntas: Some(resultados),
        observaciones,
        nombre_estudiante: None,
        fecha_entrega: None,
        respuestas_visibles: true,
    })
}
