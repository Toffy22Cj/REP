use crate::db::{DbPool, DbRow};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{AppJson, AppPath, AuthUser, ProfesorOAdmin};
use crate::models::{Rol, TipoPregunta};
use crate::routes::actividades::validar_profesor_actividad;
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_optional};
use axum::{
    Json,
    extract::{Multipart, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub const MAX_OPCIONES: usize = 5;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpcionRequest {
    #[serde(default)]
    pub texto: String,
    pub es_correcta: Option<bool>,
    #[serde(default)]
    pub tiene_archivo: Option<bool>,
    pub nombre_archivo: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreguntaRequest {
    pub actividad_id: Option<i64>,
    #[serde(default)]
    pub enunciado: String,
    pub tipo: Option<TipoPregunta>,
    pub opciones: Option<Vec<OpcionRequest>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpcionResponse {
    pub id: i64,
    pub texto: String,
    pub es_correcta: bool,
    pub archivo_disponible: bool,
    pub nombre_archivo: Option<String>,
    pub archivo_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreguntaResponse {
    pub id: i64,
    pub enunciado: String,
    pub tipo: TipoPregunta,
    pub opciones: Vec<OpcionResponse>,
    pub archivo_disponible: bool,
    pub archivo_url: Option<String>,
    pub archivo_tipo: Option<String>,
    pub nombre_archivo: Option<String>,
    pub archivo_es_imagen: bool,
}

fn row_to_opcion_resp(o: &DbRow) -> OpcionResponse {
    let oid = o.get_i64("id");
    let disp = o
        .get_opt_string("archivo_url")
        .is_some_and(|s| !s.trim().is_empty());
    OpcionResponse {
        id: oid,
        texto: o.get_string("texto"),
        es_correcta: o.get_bool("es_correcta"),
        archivo_disponible: disp,
        nombre_archivo: o.get_opt_string("nombre_archivo"),
        archivo_url: disp.then(|| format!("/api/preguntas/opciones/{oid}/archivo")),
    }
}

async fn cargar_pregunta_resp(db: &DbPool, id: i64) -> AppResult<PreguntaResponse> {
    let p = db_fetch_optional!(
        db,
        "SELECT id, enunciado, tipo, archivo_url, archivo_tipo, nombre_archivo FROM preguntas WHERE id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::PREGUNTA_NO_ENCONTRADA, id))?;

    let ops = db_fetch_all!(
        db,
        "SELECT id, texto, es_correcta, archivo_url, nombre_archivo FROM opciones WHERE pregunta_id = ? ORDER BY id ASC",
        id
    )?;

    let disp = p
        .get_opt_string("archivo_url")
        .is_some_and(|s| !s.trim().is_empty());
    let archivo_tipo = p.get_opt_string("archivo_tipo");
    let es_img = archivo_tipo
        .as_deref()
        .is_some_and(|t| t.starts_with("image/"));

    Ok(PreguntaResponse {
        id,
        enunciado: p.get_string("enunciado"),
        tipo: TipoPregunta::parse(&p.get_string("tipo")).unwrap_or(TipoPregunta::OpcionMultiple),
        opciones: ops.iter().map(row_to_opcion_resp).collect(),
        archivo_disponible: disp,
        archivo_url: disp.then(|| format!("/api/preguntas/{id}/archivo")),
        archivo_tipo,
        nombre_archivo: p.get_opt_string("nombre_archivo"),
        archivo_es_imagen: es_img,
    })
}

async fn validar_profesor_pregunta(
    db: &DbPool,
    usuario_id: i64,
    pregunta_id: i64,
) -> AppResult<DbRow> {
    let row = db_fetch_optional!(
        db,
        "SELECT p.id, p.actividad_id, p.tipo, p.archivo_url, pm.profesor_id, pm.curso_id
         FROM preguntas p
         JOIN actividades a ON a.id = p.actividad_id
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE p.id = ?",
        pregunta_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::PREGUNTA_NO_ENCONTRADA, pregunta_id))?;

    if row.get_i64("profesor_id") != usuario_id {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }
    Ok(row)
}

pub fn validar_opciones_por_tipo(
    tipo: TipoPregunta,
    opciones: Option<&[OpcionRequest]>,
) -> AppResult<()> {
    match tipo {
        TipoPregunta::RespuestaAbierta => Ok(()),
        TipoPregunta::VerdaderoFalso => {
            let ops = opciones.unwrap_or(&[]);
            if ops.len() != 2 {
                return Err(AppError::with_message(
                    ErrorCode::PREGUNTA_OPCIONES_INVALIDAS,
                    "Una pregunta de Verdadero/Falso debe tener exactamente 2 opciones",
                ));
            }
            if ops.iter().any(|o| o.texto.trim().is_empty()) {
                return Err(AppError::with_message(
                    ErrorCode::PREGUNTA_OPCIONES_INVALIDAS,
                    "Todas las opciones deben tener texto",
                ));
            }
            let correctas = ops.iter().filter(|o| o.es_correcta == Some(true)).count();
            if correctas != 1 {
                return Err(AppError::with_message(
                    ErrorCode::PREGUNTA_OPCIONES_INVALIDAS,
                    "Debe marcar exactamente una opción como correcta",
                ));
            }
            Ok(())
        }
        TipoPregunta::OpcionMultiple => {
            let ops = opciones.unwrap_or(&[]);
            if ops.len() < 2 || ops.len() > MAX_OPCIONES {
                return Err(AppError::with_message(
                    ErrorCode::PREGUNTA_OPCIONES_INVALIDAS,
                    format!("Una pregunta de opción múltiple debe tener entre 2 y {MAX_OPCIONES} opciones"),
                ));
            }
            if ops.iter().any(|o| o.texto.trim().is_empty()) {
                return Err(AppError::with_message(
                    ErrorCode::PREGUNTA_OPCIONES_INVALIDAS,
                    "Todas las opciones deben tener texto",
                ));
            }
            let correctas = ops.iter().filter(|o| o.es_correcta == Some(true)).count();
            if correctas != 1 {
                return Err(AppError::with_message(
                    ErrorCode::PREGUNTA_OPCIONES_INVALIDAS,
                    "Debe marcar exactamente una opción como correcta",
                ));
            }
            Ok(())
        }
    }
}

fn validar_pregunta_request(req: &PreguntaRequest) -> AppResult<(i64, String, TipoPregunta)> {
    let mut errs = BTreeMap::new();
    if req.actividad_id.is_none() {
        errs.insert("actividadId".into(), "Obligatoria".into());
    }
    let enun = req.enunciado.trim().to_string();
    if enun.is_empty() || enun.chars().count() > 500 {
        errs.insert("enunciado".into(), "Obligatorio, máximo 500 caracteres".into());
    }
    if req.tipo.is_none() {
        errs.insert("tipo".into(), "Obligatorio".into());
    }
    if !errs.is_empty() {
        return Err(AppError::fields_error(errs));
    }
    let tipo = req.tipo.unwrap();
    validar_opciones_por_tipo(tipo, req.opciones.as_deref())?;
    Ok((req.actividad_id.unwrap(), enun, tipo))
}

/// `POST /api/preguntas`
pub async fn crear(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppJson(req): AppJson<PreguntaRequest>,
) -> AppResult<Json<PreguntaResponse>> {
    let (actividad_id, enunciado, tipo) = validar_pregunta_request(&req)?;
    validar_profesor_actividad(&state.db, usuario.id, actividad_id).await?;

    let pr = db_execute!(
        &state.db,
        "INSERT INTO preguntas (actividad_id, enunciado, tipo) VALUES (?, ?, ?)",
        actividad_id,
        enunciado.as_str(),
        tipo.as_str()
    )?;
    let pid = pr.last_insert_id;

    if tipo != TipoPregunta::RespuestaAbierta
        && let Some(ops) = req.opciones {
            for o in ops {
                db_execute!(
                    &state.db,
                    "INSERT INTO opciones (pregunta_id, texto, es_correcta, tiene_archivo, nombre_archivo)
                     VALUES (?, ?, ?, ?, ?)",
                    pid,
                    o.texto.trim(),
                    o.es_correcta.unwrap_or(false),
                    o.tiene_archivo.unwrap_or(false),
                    o.nombre_archivo.as_deref()
                )?;
            }
        }

    Ok(Json(cargar_pregunta_resp(&state.db, pid).await?))
}

/// `GET /api/preguntas/{id}`
pub async fn obtener(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<PreguntaResponse>> {
    validar_profesor_pregunta(&state.db, usuario.id, id).await?;
    Ok(Json(cargar_pregunta_resp(&state.db, id).await?))
}

/// `GET /api/preguntas/actividad/{actividadId}` (2 consultas SQL, sin N+1)
pub async fn listar_por_actividad(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(actividad_id): AppPath<i64>,
) -> AppResult<Json<Vec<PreguntaResponse>>> {
    validar_profesor_actividad(&state.db, usuario.id, actividad_id).await?;

    let pregs = db_fetch_all!(
        &state.db,
        "SELECT id, enunciado, tipo, archivo_url, archivo_tipo, nombre_archivo
         FROM preguntas WHERE actividad_id = ? ORDER BY id ASC",
        actividad_id
    )?;
    let ops = db_fetch_all!(
        &state.db,
        "SELECT o.id, o.pregunta_id, o.texto, o.es_correcta, o.archivo_url, o.nombre_archivo
         FROM opciones o
         JOIN preguntas p ON p.id = o.pregunta_id
         WHERE p.actividad_id = ?
         ORDER BY o.id ASC",
        actividad_id
    )?;

    let mut ops_map: HashMap<i64, Vec<OpcionResponse>> = HashMap::new();
    for o in ops {
        ops_map
            .entry(o.get_i64("pregunta_id"))
            .or_default()
            .push(row_to_opcion_resp(&o));
    }

    let list = pregs
        .into_iter()
        .map(|p| {
            let pid = p.get_i64("id");
            let disp = p
                .get_opt_string("archivo_url")
                .is_some_and(|s| !s.trim().is_empty());
            let archivo_tipo = p.get_opt_string("archivo_tipo");
            let es_img = archivo_tipo
                .as_deref()
                .is_some_and(|t| t.starts_with("image/"));
            PreguntaResponse {
                id: pid,
                enunciado: p.get_string("enunciado"),
                tipo: TipoPregunta::parse(&p.get_string("tipo"))
                    .unwrap_or(TipoPregunta::OpcionMultiple),
                opciones: ops_map.remove(&pid).unwrap_or_default(),
                archivo_disponible: disp,
                archivo_url: disp.then(|| format!("/api/preguntas/{pid}/archivo")),
                archivo_tipo,
                nombre_archivo: p.get_opt_string("nombre_archivo"),
                archivo_es_imagen: es_img,
            }
        })
        .collect();
    Ok(Json(list))
}

/// `PUT /api/preguntas/{id}`
pub async fn actualizar(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
    AppJson(req): AppJson<PreguntaRequest>,
) -> AppResult<Json<PreguntaResponse>> {
    let existing = validar_profesor_pregunta(&state.db, usuario.id, id).await?;
    let (_, enunciado, tipo) = validar_pregunta_request(&req)?;

    let old_tipo =
        TipoPregunta::parse(&existing.get_string("tipo")).unwrap_or(TipoPregunta::OpcionMultiple);
    if old_tipo != tipo
        && db_fetch_optional!(
            &state.db,
            "SELECT id FROM respuestas_pregunta WHERE pregunta_id = ? LIMIT 1",
            id
        )?
        .is_some()
    {
        return Err(AppError::with_message(
            ErrorCode::OPERACION_NO_PERMITIDA,
            "No se puede cambiar el tipo de una pregunta que ya tiene respuestas",
        ));
    }

    db_execute!(
        &state.db,
        "UPDATE preguntas SET enunciado = ?, tipo = ? WHERE id = ?",
        enunciado.as_str(),
        tipo.as_str(),
        id
    )?;

    db_execute!(&state.db, "DELETE FROM opciones WHERE pregunta_id = ?", id)?;
    if tipo != TipoPregunta::RespuestaAbierta
        && let Some(ops) = req.opciones {
            for o in ops {
                db_execute!(
                    &state.db,
                    "INSERT INTO opciones (pregunta_id, texto, es_correcta, tiene_archivo, nombre_archivo)
                     VALUES (?, ?, ?, ?, ?)",
                    id,
                    o.texto.trim(),
                    o.es_correcta.unwrap_or(false),
                    o.tiene_archivo.unwrap_or(false),
                    o.nombre_archivo.as_deref()
                )?;
            }
        }

    Ok(Json(cargar_pregunta_resp(&state.db, id).await?))
}

/// `DELETE /api/preguntas/{id}` -> `204 No Content`
pub async fn eliminar(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<StatusCode> {
    let existing = validar_profesor_pregunta(&state.db, usuario.id, id).await?;
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM respuestas_pregunta WHERE pregunta_id = ? LIMIT 1",
        id
    )?
    .is_some()
    {
        return Err(AppError::with_message(
            ErrorCode::OPERACION_NO_PERMITIDA,
            "No se puede eliminar una pregunta con respuestas registradas",
        ));
    }

    let op_files = db_fetch_all!(
        &state.db,
        "SELECT archivo_url FROM opciones WHERE pregunta_id = ? AND archivo_url IS NOT NULL",
        id
    )?;
    for r in op_files {
        state
            .almacenamiento
            .eliminar(r.get_opt_string("archivo_url").as_deref())
            .await;
    }
    state
        .almacenamiento
        .eliminar(existing.get_opt_string("archivo_url").as_deref())
        .await;

    db_execute!(&state.db, "DELETE FROM preguntas WHERE id = ?", id)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/preguntas/{preguntaId}/opciones`
pub async fn agregar_opcion(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(pregunta_id): AppPath<i64>,
    AppJson(req): AppJson<OpcionRequest>,
) -> AppResult<Json<OpcionResponse>> {
    let existing = validar_profesor_pregunta(&state.db, usuario.id, pregunta_id).await?;
    let tipo =
        TipoPregunta::parse(&existing.get_string("tipo")).unwrap_or(TipoPregunta::OpcionMultiple);
    if tipo != TipoPregunta::OpcionMultiple {
        return Err(AppError::with_message(
            ErrorCode::OPERACION_NO_PERMITIDA,
            "Solo las preguntas de opción múltiple admiten agregar opciones",
        ));
    }

    let texto = req.texto.trim();
    if texto.is_empty() || texto.chars().count() > 255 {
        return Err(AppError::field_error("texto", "Obligatorio, máximo 255 caracteres"));
    }

    let count_rows = db_fetch_all!(
        &state.db,
        "SELECT id FROM opciones WHERE pregunta_id = ?",
        pregunta_id
    )?;
    if count_rows.len() >= MAX_OPCIONES {
        return Err(AppError::with_message(
            ErrorCode::LIMITE_EXCEDIDO,
            format!("Una pregunta no puede tener más de {MAX_OPCIONES} opciones"),
        ));
    }

    let res = db_execute!(
        &state.db,
        "INSERT INTO opciones (pregunta_id, texto, es_correcta, tiene_archivo, nombre_archivo)
         VALUES (?, ?, ?, ?, ?)",
        pregunta_id,
        texto,
        req.es_correcta.unwrap_or(false),
        req.tiene_archivo.unwrap_or(false),
        req.nombre_archivo.as_deref()
    )?;
    let row = db_fetch_optional!(
        &state.db,
        "SELECT id, texto, es_correcta, archivo_url, nombre_archivo FROM opciones WHERE id = ?",
        res.last_insert_id
    )?
    .ok_or_else(|| AppError::new(ErrorCode::ERROR_INTERNO))?;
    Ok(Json(row_to_opcion_resp(&row)))
}

async fn extraer_archivo_multipart(
    multipart: &mut Multipart,
) -> AppResult<(Option<String>, Vec<u8>, Option<usize>)> {
    let mut file_name: Option<String> = None;
    let mut data: Option<Vec<u8>> = None;
    let mut opcion_index: Option<usize> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|_| AppError::new(ErrorCode::ARCHIVO_DEMASIADO_GRANDE))?
    {
        let name = field.name().unwrap_or("").to_string();
        if name == "file" {
            file_name = field.file_name().map(String::from);
            let bytes = field
                .bytes()
                .await
                .map_err(|_| AppError::new(ErrorCode::ARCHIVO_DEMASIADO_GRANDE))?;
            data = Some(bytes.to_vec());
        } else if name == "opcionIndex"
            && let Ok(txt) = field.text().await {
                opcion_index = txt.trim().parse::<usize>().ok();
            }
    }

    let bytes = data.ok_or_else(|| AppError::new(ErrorCode::ARCHIVO_VACIO))?;
    Ok((file_name, bytes, opcion_index))
}

/// `POST /api/preguntas/{id}/archivo`
pub async fn subir_archivo_pregunta(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
    mut multipart: Multipart,
) -> AppResult<Json<PreguntaResponse>> {
    let existing = validar_profesor_pregunta(&state.db, usuario.id, id).await?;
    let (fname, bytes, _) = extraer_archivo_multipart(&mut multipart).await?;

    let guardado = state
        .almacenamiento
        .guardar("preguntas", fname.as_deref(), &bytes)
        .await?;

    state
        .almacenamiento
        .eliminar(existing.get_opt_string("archivo_url").as_deref())
        .await;

    db_execute!(
        &state.db,
        "UPDATE preguntas SET archivo_url = ?, archivo_tipo = ?, nombre_archivo = ? WHERE id = ?",
        guardado.ruta_relativa,
        guardado.tipo_contenido,
        guardado.nombre_original,
        id
    )?;
    Ok(Json(cargar_pregunta_resp(&state.db, id).await?))
}

/// `DELETE /api/preguntas/{id}/archivo` -> `204 No Content`
pub async fn eliminar_archivo_pregunta(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<StatusCode> {
    let existing = validar_profesor_pregunta(&state.db, usuario.id, id).await?;
    state
        .almacenamiento
        .eliminar(existing.get_opt_string("archivo_url").as_deref())
        .await;
    db_execute!(
        &state.db,
        "UPDATE preguntas SET archivo_url = NULL, archivo_tipo = NULL, nombre_archivo = NULL WHERE id = ?",
        id
    )?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/preguntas/{preguntaId}/opciones/{opcionId}/archivo`
pub async fn subir_archivo_opcion(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath((pregunta_id, opcion_id)): AppPath<(i64, i64)>,
    mut multipart: Multipart,
) -> AppResult<Json<OpcionResponse>> {
    validar_profesor_pregunta(&state.db, usuario.id, pregunta_id).await?;
    let op = db_fetch_optional!(
        &state.db,
        "SELECT id, pregunta_id, archivo_url FROM opciones WHERE id = ?",
        opcion_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::RECURSO_NO_ENCONTRADO, opcion_id))?;

    if op.get_i64("pregunta_id") != pregunta_id {
        return Err(AppError::new(ErrorCode::OPCION_NO_PERTENECE_A_PREGUNTA));
    }

    let (fname, bytes, _) = extraer_archivo_multipart(&mut multipart).await?;
    let guardado = state
        .almacenamiento
        .guardar("opciones", fname.as_deref(), &bytes)
        .await?;
    state
        .almacenamiento
        .eliminar(op.get_opt_string("archivo_url").as_deref())
        .await;

    db_execute!(
        &state.db,
        "UPDATE opciones SET archivo_url = ?, archivo_tipo = ?, nombre_archivo = ?, tiene_archivo = 1 WHERE id = ?",
        guardado.ruta_relativa,
        guardado.tipo_contenido,
        guardado.nombre_original,
        opcion_id
    )?;
    let updated = db_fetch_optional!(
        &state.db,
        "SELECT id, texto, es_correcta, archivo_url, nombre_archivo FROM opciones WHERE id = ?",
        opcion_id
    )?
    .ok_or_else(|| AppError::new(ErrorCode::ERROR_INTERNO))?;
    Ok(Json(row_to_opcion_resp(&updated)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpcionIndexQuery {
    pub opcion_index: Option<usize>,
}

/// `POST /api/preguntas/{preguntaId}/opciones/archivo`
pub async fn subir_archivo_opcion_por_indice(
    State(state): State<Arc<AppState>>,
    ProfesorOAdmin(usuario): ProfesorOAdmin,
    AppPath(pregunta_id): AppPath<i64>,
    axum::extract::Query(q): axum::extract::Query<OpcionIndexQuery>,
    mut multipart: Multipart,
) -> AppResult<Json<OpcionResponse>> {
    validar_profesor_pregunta(&state.db, usuario.id, pregunta_id).await?;
    let (fname, bytes, form_idx) = extraer_archivo_multipart(&mut multipart).await?;
    let idx = q
        .opcion_index
        .or(form_idx)
        .ok_or_else(|| AppError::new(ErrorCode::PARAMETRO_FALTANTE))?;

    let ops = db_fetch_all!(
        &state.db,
        "SELECT id, archivo_url FROM opciones WHERE pregunta_id = ? ORDER BY id ASC",
        pregunta_id
    )?;
    let op = ops
        .get(idx)
        .ok_or_else(|| AppError::new(ErrorCode::PARAMETRO_INVALIDO))?;
    let opcion_id = op.get_i64("id");

    let guardado = state
        .almacenamiento
        .guardar("opciones", fname.as_deref(), &bytes)
        .await?;
    state
        .almacenamiento
        .eliminar(op.get_opt_string("archivo_url").as_deref())
        .await;

    db_execute!(
        &state.db,
        "UPDATE opciones SET archivo_url = ?, archivo_tipo = ?, nombre_archivo = ?, tiene_archivo = 1 WHERE id = ?",
        guardado.ruta_relativa,
        guardado.tipo_contenido,
        guardado.nombre_original,
        opcion_id
    )?;
    let updated = db_fetch_optional!(
        &state.db,
        "SELECT id, texto, es_correcta, archivo_url, nombre_archivo FROM opciones WHERE id = ?",
        opcion_id
    )?
    .ok_or_else(|| AppError::new(ErrorCode::ERROR_INTERNO))?;
    Ok(Json(row_to_opcion_resp(&updated)))
}

async fn exigir_acceso_lectura_pregunta(
    db: &DbPool,
    usuario: &crate::models::UsuarioDb,
    profesor_id: i64,
    curso_id: i64,
) -> AppResult<()> {
    match usuario.rol {
        Rol::ADMIN => Ok(()),
        Rol::PROFESOR => {
            if profesor_id == usuario.id {
                Ok(())
            } else {
                Err(AppError::new(ErrorCode::ACCESO_DENEGADO))
            }
        }
        Rol::ESTUDIANTE => {
            let est = db_fetch_optional!(
                db,
                "SELECT curso_id FROM estudiantes WHERE id = ?",
                usuario.id
            )?;
            if est.and_then(|r| r.get_opt_i64("curso_id")) == Some(curso_id) {
                Ok(())
            } else {
                Err(AppError::new(ErrorCode::ACCESO_DENEGADO))
            }
        }
    }
}

/// `GET /api/preguntas/{id}/archivo`
pub async fn descargar_archivo_pregunta(
    State(state): State<Arc<AppState>>,
    AuthUser(usuario): AuthUser,
    AppPath(id): AppPath<i64>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let row = db_fetch_optional!(
        &state.db,
        "SELECT p.archivo_url, p.archivo_tipo, p.nombre_archivo, pm.profesor_id, pm.curso_id
         FROM preguntas p
         JOIN actividades a ON a.id = p.actividad_id
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE p.id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::PREGUNTA_NO_ENCONTRADA, id))?;

    exigir_acceso_lectura_pregunta(
        &state.db,
        &usuario,
        row.get_i64("profesor_id"),
        row.get_i64("curso_id"),
    )
    .await?;

    state
        .almacenamiento
        .descargar(
            row.get_opt_string("archivo_url").as_deref(),
            row.get_opt_string("nombre_archivo").as_deref(),
            row.get_opt_string("archivo_tipo").as_deref(),
            &headers,
        )
        .await
}

/// `GET /api/preguntas/opciones/{opcionId}/archivo`
pub async fn descargar_archivo_opcion(
    State(state): State<Arc<AppState>>,
    AuthUser(usuario): AuthUser,
    AppPath(opcion_id): AppPath<i64>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let row = db_fetch_optional!(
        &state.db,
        "SELECT o.archivo_url, o.archivo_tipo, o.nombre_archivo, pm.profesor_id, pm.curso_id
         FROM opciones o
         JOIN preguntas p ON p.id = o.pregunta_id
         JOIN actividades a ON a.id = p.actividad_id
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE o.id = ?",
        opcion_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ARCHIVO_NO_ENCONTRADO, opcion_id))?;

    exigir_acceso_lectura_pregunta(
        &state.db,
        &usuario,
        row.get_i64("profesor_id"),
        row.get_i64("curso_id"),
    )
    .await?;

    state
        .almacenamiento
        .descargar(
            row.get_opt_string("archivo_url").as_deref(),
            row.get_opt_string("nombre_archivo").as_deref(),
            row.get_opt_string("archivo_tipo").as_deref(),
            &headers,
        )
        .await
}
