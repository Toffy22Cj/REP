use crate::db::{DbPool, DbRow, parse_time_flexible};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{
    AdminUser, AppJson, AppPath, AppQuery, EstudianteOAdmin, ProfesorUser,
};
use crate::models::{Rol, format_time_short};
use crate::services::auditoria;
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_optional};
use axum::{Json, extract::State, http::StatusCode};
use chrono::NaiveTime;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloqueDto {
    pub id: i64,
    pub asignacion_id: i64,
    pub dia: i32,
    pub dia_nombre: String,
    pub hora_inicio: String,
    pub hora_fin: String,
    pub aula: Option<String>,
    pub materia_id: i64,
    pub materia: String,
    pub curso_id: i64,
    pub curso: String,
    pub profesor_id: i64,
    pub profesor: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardarBloqueDto {
    pub asignacion_id: Option<i64>,
    pub dia: Option<i32>,
    pub hora_inicio: Option<String>,
    pub hora_fin: Option<String>,
    pub aula: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HorarioFiltroQuery {
    pub curso_id: Option<i64>,
    pub profesor_id: Option<i64>,
}

pub fn dia_numero_a_db(dia: i32) -> Option<&'static str> {
    match dia {
        1 => Some("MONDAY"),
        2 => Some("TUESDAY"),
        3 => Some("WEDNESDAY"),
        4 => Some("THURSDAY"),
        5 => Some("FRIDAY"),
        6 => Some("SATURDAY"),
        7 => Some("SUNDAY"),
        _ => None,
    }
}

pub fn dia_db_a_numero_y_nombre(dia: &str) -> (i32, &'static str) {
    match dia.trim().to_ascii_uppercase().as_str() {
        "MONDAY" => (1, "Lunes"),
        "TUESDAY" => (2, "Martes"),
        "WEDNESDAY" => (3, "Miércoles"),
        "THURSDAY" => (4, "Jueves"),
        "FRIDAY" => (5, "Viernes"),
        "SATURDAY" => (6, "Sábado"),
        "SUNDAY" => (7, "Domingo"),
        _ => (1, "Lunes"),
    }
}

pub fn intervalos_se_cruzan(
    a_ini: NaiveTime,
    a_fin: NaiveTime,
    b_ini: NaiveTime,
    b_fin: NaiveTime,
) -> bool {
    a_ini < b_fin && b_ini < a_fin
}

fn row_to_bloque(r: DbRow) -> BloqueDto {
    let (dia_num, dia_nom) = dia_db_a_numero_y_nombre(&r.get_string("dia"));
    let h_ini = r.get_time("hora_inicio");
    let h_fin = r.get_time("hora_fin");
    BloqueDto {
        id: r.get_i64("id"),
        asignacion_id: r.get_i64("profesor_materia_id"),
        dia: dia_num,
        dia_nombre: dia_nom.to_string(),
        hora_inicio: format_time_short(h_ini),
        hora_fin: format_time_short(h_fin),
        aula: r.get_opt_string("aula"),
        materia_id: r.get_i64("materia_id"),
        materia: r.get_string("materia_nombre"),
        curso_id: r.get_i64("curso_id"),
        curso: format!("{}-{}", r.get_i32("grado"), r.get_string("grupo")),
        profesor_id: r.get_i64("profesor_id"),
        profesor: format!(
            "{} {}",
            r.get_string("prof_nombre"),
            r.get_string("prof_apellido")
        )
        .trim()
        .to_string(),
    }
}

const SELECT_BLOQUES_BASE: &str = r#"
SELECT b.id, b.profesor_materia_id, b.dia, b.hora_inicio, b.hora_fin, b.aula,
       pm.materia_id, m.nombre AS materia_nombre,
       pm.curso_id, c.grado, c.grupo,
       pm.profesor_id, u.nombre AS prof_nombre, u.apellido AS prof_apellido
FROM bloques_horario b
JOIN profesor_materia pm ON pm.id = b.profesor_materia_id
JOIN materias m ON m.id = pm.materia_id
JOIN cursos c ON c.id = pm.curso_id
JOIN usuarios u ON u.id = pm.profesor_id
"#;

async fn listar_bloques(
    db: &DbPool,
    curso_id: Option<i64>,
    profesor_id: Option<i64>,
) -> AppResult<Vec<BloqueDto>> {
    let rows = match (curso_id, profesor_id) {
        (Some(cid), Some(pid)) => db_fetch_all!(
            db,
            &format!("{SELECT_BLOQUES_BASE} WHERE pm.curso_id = ? AND pm.profesor_id = ?"),
            cid,
            pid
        )?,
        (Some(cid), None) => db_fetch_all!(
            db,
            &format!("{SELECT_BLOQUES_BASE} WHERE pm.curso_id = ?"),
            cid
        )?,
        (None, Some(pid)) => db_fetch_all!(
            db,
            &format!("{SELECT_BLOQUES_BASE} WHERE pm.profesor_id = ?"),
            pid
        )?,
        (None, None) => db_fetch_all!(db, SELECT_BLOQUES_BASE)?,
    };

    let mut list: Vec<BloqueDto> = rows.into_iter().map(row_to_bloque).collect();
    list.sort_by(|a, b| a.dia.cmp(&b.dia).then_with(|| a.hora_inicio.cmp(&b.hora_inicio)));
    Ok(list)
}

async fn cargar_bloque(db: &DbPool, id: i64) -> AppResult<BloqueDto> {
    let row = db_fetch_optional!(
        db,
        &format!("{SELECT_BLOQUES_BASE} WHERE b.id = ?"),
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::HORARIO_BLOQUE_NO_ENCONTRADO, id))?;
    Ok(row_to_bloque(row))
}

struct BloqueValidado {
    asignacion_id: i64,
    dia_db: &'static str,
    hora_inicio: NaiveTime,
    hora_fin: NaiveTime,
    aula: Option<String>,
    materia_nombre: String,
    curso_nombre: String,
}

async fn validar_bloque(
    db: &DbPool,
    dto: &GuardarBloqueDto,
    excluir_id: Option<i64>,
) -> AppResult<BloqueValidado> {
    let mut errs = BTreeMap::new();
    if dto.asignacion_id.is_none() {
        errs.insert("asignacionId".into(), "Obligatoria".into());
    }
    let dia_db = match dto.dia.and_then(dia_numero_a_db) {
        Some(d) => Some(d),
        None => {
            errs.insert("dia".into(), "Use 1 (lunes) a 7 (domingo)".into());
            None
        }
    };
    let h_ini = dto
        .hora_inicio
        .as_deref()
        .and_then(parse_time_flexible);
    if h_ini.is_none() {
        errs.insert("horaInicio".into(), "Obligatoria (HH:mm)".into());
    }
    let h_fin = dto.hora_fin.as_deref().and_then(parse_time_flexible);
    if h_fin.is_none() {
        errs.insert("horaFin".into(), "Obligatoria (HH:mm)".into());
    }
    let aula = dto
        .aula
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    if let Some(ref a) = aula
        && a.chars().count() > 40 {
            errs.insert("aula".into(), "Máximo 40 caracteres".into());
        }
    if !errs.is_empty() {
        return Err(AppError::fields_error(errs));
    }

    let asignacion_id = dto.asignacion_id.unwrap();
    let dia_db = dia_db.unwrap();
    let hora_inicio = h_ini.unwrap();
    let hora_fin = h_fin.unwrap();

    let pm_row = db_fetch_optional!(
        db,
        "SELECT pm.id, pm.curso_id, pm.profesor_id, m.nombre AS mat, c.grado, c.grupo
         FROM profesor_materia pm
         JOIN materias m ON m.id = pm.materia_id
         JOIN cursos c ON c.id = pm.curso_id
         WHERE pm.id = ?",
        asignacion_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ASIGNACION_NO_ENCONTRADA, asignacion_id))?;

    if hora_inicio >= hora_fin {
        return Err(AppError::detail_kv(
            ErrorCode::HORARIO_HORAS_INVALIDAS,
            None,
            "horaFin",
            "Debe ser posterior a la hora de inicio",
        ));
    }

    let curso_id = pm_row.get_i64("curso_id");
    let profesor_id = pm_row.get_i64("profesor_id");
    let materia_nombre = pm_row.get_string("mat");
    let curso_nombre = format!("{}-{}", pm_row.get_i32("grado"), pm_row.get_string("grupo"));

    let candidatos = db_fetch_all!(
        db,
        "SELECT b.id, b.hora_inicio, b.hora_fin, pm.curso_id, pm.profesor_id,
                m.nombre AS mat, c.grado, c.grupo
         FROM bloques_horario b
         JOIN profesor_materia pm ON pm.id = b.profesor_materia_id
         JOIN materias m ON m.id = pm.materia_id
         JOIN cursos c ON c.id = pm.curso_id
         WHERE b.dia = ? AND (pm.curso_id = ? OR pm.profesor_id = ?)",
        dia_db,
        curso_id,
        profesor_id
    )?;

    for o in candidatos {
        let oid = o.get_i64("id");
        if excluir_id == Some(oid) {
            continue;
        }
        let o_ini = o.get_time("hora_inicio");
        let o_fin = o.get_time("hora_fin");
        if intervalos_se_cruzan(hora_inicio, hora_fin, o_ini, o_fin) {
            let o_mat = o.get_string("mat");
            let o_cur = format!("{}-{}", o.get_i32("grado"), o.get_string("grupo"));
            let o_ini_s = format_time_short(o_ini);
            let o_fin_s = format_time_short(o_fin);
            if o.get_i64("curso_id") == curso_id {
                return Err(AppError::with_message(
                    ErrorCode::HORARIO_CRUCE_CURSO,
                    format!("El curso {curso_nombre} ya tiene {o_mat} de {o_ini_s}–{o_fin_s}"),
                ));
            } else {
                return Err(AppError::with_message(
                    ErrorCode::HORARIO_CRUCE_PROFESOR,
                    format!("El profesor ya tiene {o_mat} en {o_cur} de {o_ini_s}–{o_fin_s}"),
                ));
            }
        }
    }

    Ok(BloqueValidado {
        asignacion_id,
        dia_db,
        hora_inicio,
        hora_fin,
        aula,
        materia_nombre,
        curso_nombre,
    })
}

/// `GET /api/admin/horario`
pub async fn listar_admin(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppQuery(q): AppQuery<HorarioFiltroQuery>,
) -> AppResult<Json<Vec<BloqueDto>>> {
    Ok(Json(listar_bloques(&state.db, q.curso_id, q.profesor_id).await?))
}

/// `POST /api/admin/horario`
pub async fn crear(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppJson(dto): AppJson<GuardarBloqueDto>,
) -> AppResult<Json<BloqueDto>> {
    let v = validar_bloque(&state.db, &dto, None).await?;
    let res = db_execute!(
        &state.db,
        "INSERT INTO bloques_horario (profesor_materia_id, dia, hora_inicio, hora_fin, aula)
         VALUES (?, ?, ?, ?, ?)",
        v.asignacion_id,
        v.dia_db,
        v.hora_inicio,
        v.hora_fin,
        v.aula.as_deref()
    )?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "CREAR_BLOQUE_HORARIO",
        &format!(
            "{} · {} · {} {}-{}",
            v.materia_nombre,
            v.curso_nombre,
            v.dia_db,
            format_time_short(v.hora_inicio),
            format_time_short(v.hora_fin)
        ),
    )
    .await;
    Ok(Json(cargar_bloque(&state.db, res.last_insert_id).await?))
}

/// `PUT /api/admin/horario/{id}`
pub async fn actualizar(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
    AppJson(dto): AppJson<GuardarBloqueDto>,
) -> AppResult<Json<BloqueDto>> {
    if db_fetch_optional!(&state.db, "SELECT id FROM bloques_horario WHERE id = ?", id)?.is_none()
    {
        return Err(AppError::not_found_id(
            ErrorCode::HORARIO_BLOQUE_NO_ENCONTRADO,
            id,
        ));
    }
    let v = validar_bloque(&state.db, &dto, Some(id)).await?;
    db_execute!(
        &state.db,
        "UPDATE bloques_horario
         SET profesor_materia_id = ?, dia = ?, hora_inicio = ?, hora_fin = ?, aula = ?
         WHERE id = ?",
        v.asignacion_id,
        v.dia_db,
        v.hora_inicio,
        v.hora_fin,
        v.aula.as_deref(),
        id
    )?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ACTUALIZAR_BLOQUE_HORARIO",
        &format!(
            "{} · {} · {} {}-{}",
            v.materia_nombre,
            v.curso_nombre,
            v.dia_db,
            format_time_short(v.hora_inicio),
            format_time_short(v.hora_fin)
        ),
    )
    .await;
    Ok(Json(cargar_bloque(&state.db, id).await?))
}

/// `DELETE /api/admin/horario/{id}` -> `204 No Content`
pub async fn eliminar(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<StatusCode> {
    let b = cargar_bloque(&state.db, id).await?;
    db_execute!(&state.db, "DELETE FROM bloques_horario WHERE id = ?", id)?;
    let dia_db = dia_numero_a_db(b.dia).unwrap_or("MONDAY");
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ELIMINAR_BLOQUE_HORARIO",
        &format!(
            "{} · {} · {} {}-{}",
            b.materia, b.curso, dia_db, b.hora_inicio, b.hora_fin
        ),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/estudiante/{id}/horario`
pub async fn horario_estudiante(
    State(state): State<Arc<AppState>>,
    EstudianteOAdmin(usuario): EstudianteOAdmin,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Vec<BloqueDto>>> {
    if usuario.id != id && usuario.rol != Rol::ADMIN {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }
    let row = db_fetch_optional!(
        &state.db,
        "SELECT curso_id FROM estudiantes WHERE id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ESTUDIANTE_NO_ENCONTRADO, id))?;
    let Some(curso_id) = row.get_opt_i64("curso_id") else {
        return Ok(Json(Vec::new()));
    };
    Ok(Json(listar_bloques(&state.db, Some(curso_id), None).await?))
}

/// `GET /api/profesor/horario`
pub async fn horario_profesor(
    State(state): State<Arc<AppState>>,
    ProfesorUser(profesor): ProfesorUser,
) -> AppResult<Json<Vec<BloqueDto>>> {
    Ok(Json(
        listar_bloques(&state.db, None, Some(profesor.id)).await?,
    ))
}
