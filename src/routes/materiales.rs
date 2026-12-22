use crate::db::DbRow;
use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{AppPath, AppQuery, AuthUser, ProfesorUser};
use crate::models::Rol;
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_one, db_fetch_optional};
use axum::{
    Json,
    extract::{Multipart, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::{Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialDto {
    pub id: i64,
    pub titulo: String,
    pub descripcion: Option<String>,
    pub nombre_archivo: Option<String>,
    pub tipo_contenido: Option<String>,
    pub tamano_bytes: Option<i64>,
    pub es_imagen: bool,
    pub archivo_url: String,
    pub materia_id: i64,
    pub materia_nombre: String,
    pub curso_id: i64,
    pub curso_nombre: String,
    pub profesor_id: i64,
    pub profesor_nombre: String,
    pub fecha_subida: Option<NaiveDateTime>,
}

const SELECT_MATERIALES: &str = r#"
SELECT r.id, r.nombre, r.descripcion, r.nombre_archivo, r.tipo, r.tamano_bytes, r.fecha_subida,
       pm.materia_id, m.nombre AS materia_nombre,
       pm.curso_id, c.grado, c.grupo,
       pm.profesor_id, u.nombre AS prof_nombre, u.apellido AS prof_apellido
FROM recursos r
JOIN profesor_materia pm ON pm.id = r.profesor_materia_id
JOIN materias m ON m.id = pm.materia_id
JOIN cursos c ON c.id = pm.curso_id
JOIN usuarios u ON u.id = pm.profesor_id
"#;

fn row_to_material_dto(r: DbRow) -> MaterialDto {
    let id = r.get_i64("id");
    let tipo = r.get_opt_string("tipo");
    let es_imagen = tipo.as_deref().is_some_and(|t| t.starts_with("image/"));
    MaterialDto {
        id,
        titulo: r.get_string("nombre"),
        descripcion: r.get_opt_string("descripcion"),
        nombre_archivo: r.get_opt_string("nombre_archivo"),
        tipo_contenido: tipo,
        tamano_bytes: r.get_opt_i64("tamano_bytes"),
        es_imagen,
        archivo_url: format!("/api/materiales/{id}/archivo"),
        materia_id: r.get_i64("materia_id"),
        materia_nombre: r.get_string("materia_nombre"),
        curso_id: r.get_i64("curso_id"),
        curso_nombre: format!("{}-{}", r.get_i32("grado"), r.get_string("grupo")),
        profesor_id: r.get_i64("profesor_id"),
        profesor_nombre: format!(
            "{} {}",
            r.get_string("prof_nombre"),
            r.get_string("prof_apellido")
        )
        .trim()
        .to_string(),
        fecha_subida: r.get_opt_datetime("fecha_subida"),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialFiltro {
    pub curso_id: Option<i64>,
    pub materia_id: Option<i64>,
}

/// `GET /api/materiales`
pub async fn listar(
    State(state): State<Arc<AppState>>,
    AuthUser(usuario): AuthUser,
    AppQuery(q): AppQuery<MaterialFiltro>,
) -> AppResult<Json<Vec<MaterialDto>>> {
    let (prof_filter, curso_filter) = match usuario.rol {
        Rol::ADMIN => (None, q.curso_id),
        Rol::PROFESOR => (Some(usuario.id), q.curso_id),
        Rol::ESTUDIANTE => {
            let est = db_fetch_optional!(
                &state.db,
                "SELECT curso_id FROM estudiantes WHERE id = ?",
                usuario.id
            )?
            .ok_or_else(|| AppError::new(ErrorCode::ESTUDIANTE_SIN_CURSO))?;
            let cid = est
                .get_opt_i64("curso_id")
                .ok_or_else(|| AppError::new(ErrorCode::ESTUDIANTE_SIN_CURSO))?;
            if let Some(req_cid) = q.curso_id
                && req_cid != cid {
                    return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
                }
            (None, Some(cid))
        }
    };

    let rows = match (prof_filter, curso_filter, q.materia_id) {
        (Some(p), Some(c), Some(m)) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_MATERIALES} WHERE pm.profesor_id = ? AND pm.curso_id = ? AND pm.materia_id = ? ORDER BY r.fecha_subida DESC, r.id DESC"),
            p,
            c,
            m
        )?,
        (Some(p), Some(c), None) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_MATERIALES} WHERE pm.profesor_id = ? AND pm.curso_id = ? ORDER BY r.fecha_subida DESC, r.id DESC"),
            p,
            c
        )?,
        (Some(p), None, Some(m)) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_MATERIALES} WHERE pm.profesor_id = ? AND pm.materia_id = ? ORDER BY r.fecha_subida DESC, r.id DESC"),
            p,
            m
        )?,
        (Some(p), None, None) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_MATERIALES} WHERE pm.profesor_id = ? ORDER BY r.fecha_subida DESC, r.id DESC"),
            p
        )?,
        (None, Some(c), Some(m)) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_MATERIALES} WHERE pm.curso_id = ? AND pm.materia_id = ? ORDER BY r.fecha_subida DESC, r.id DESC"),
            c,
            m
        )?,
        (None, Some(c), None) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_MATERIALES} WHERE pm.curso_id = ? ORDER BY r.fecha_subida DESC, r.id DESC"),
            c
        )?,
        (None, None, Some(m)) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_MATERIALES} WHERE pm.materia_id = ? ORDER BY r.fecha_subida DESC, r.id DESC"),
            m
        )?,
        (None, None, None) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_MATERIALES} ORDER BY r.fecha_subida DESC, r.id DESC")
        )?,
    };

    Ok(Json(rows.into_iter().map(row_to_material_dto).collect()))
}

/// `POST /api/materiales` -> `201 Created` (solo `PROFESOR`)
pub async fn publicar(
    State(state): State<Arc<AppState>>,
    ProfesorUser(profesor): ProfesorUser,
    mut multipart: Multipart,
) -> AppResult<(StatusCode, Json<MaterialDto>)> {
    let mut file_name: Option<String> = None;
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut titulo: Option<String> = None;
    let mut descripcion: Option<String> = None;
    let mut materia_id: Option<i64> = None;
    let mut curso_id: Option<i64> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|_| AppError::new(ErrorCode::ARCHIVO_DEMASIADO_GRANDE))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "file" => {
                file_name = field.file_name().map(String::from);
                let b = field
                    .bytes()
                    .await
                    .map_err(|_| AppError::new(ErrorCode::ARCHIVO_DEMASIADO_GRANDE))?;
                file_bytes = Some(b.to_vec());
            }
            "titulo" => {
                titulo = field.text().await.ok();
            }
            "descripcion" => {
                descripcion = field.text().await.ok();
            }
            "materiaId" => {
                materia_id = field.text().await.ok().and_then(|s| s.trim().parse().ok());
            }
            "cursoId" => {
                curso_id = field.text().await.ok().and_then(|s| s.trim().parse().ok());
            }
            _ => {}
        }
    }

    let materia_id = materia_id.ok_or_else(|| {
        AppError::detail_kv(ErrorCode::PARAMETRO_FALTANTE, None, "parametro", "materiaId")
    })?;
    let curso_id = curso_id.ok_or_else(|| {
        AppError::detail_kv(ErrorCode::PARAMETRO_FALTANTE, None, "parametro", "cursoId")
    })?;
    let bytes = file_bytes.ok_or_else(|| AppError::new(ErrorCode::ARCHIVO_VACIO))?;

    let pm = db_fetch_optional!(
        &state.db,
        "SELECT id FROM profesor_materia WHERE profesor_id = ? AND materia_id = ? AND curso_id = ?",
        profesor.id,
        materia_id,
        curso_id
    )?
    .ok_or_else(|| AppError::new(ErrorCode::ACCESO_DENEGADO))?;
    let pm_id = pm.get_i64("id");

    let guardado = state
        .almacenamiento
        .guardar("material", file_name.as_deref(), &bytes)
        .await?;

    let titulo_final = titulo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&guardado.nombre_original)
        .to_string();
    if titulo_final.chars().count() > 150 {
        state.almacenamiento.eliminar(Some(&guardado.ruta_relativa)).await;
        return Err(AppError::field_error("titulo", "Máximo 150 caracteres"));
    }

    let desc_final = descripcion
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let ahora = Local::now().naive_local();

    let res = db_execute!(
        &state.db,
        "INSERT INTO recursos (nombre, descripcion, tipo, url, nombre_archivo, tamano_bytes, profesor_materia_id, fecha_subida)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        titulo_final.as_str(),
        desc_final.as_deref(),
        guardado.tipo_contenido.as_str(),
        guardado.ruta_relativa.as_str(),
        guardado.nombre_original.as_str(),
        guardado.tamano_bytes,
        pm_id,
        ahora
    )?;

    let row = db_fetch_one!(
        &state.db,
        &format!("{SELECT_MATERIALES} WHERE r.id = ?"),
        res.last_insert_id
    )?;
    Ok((StatusCode::CREATED, Json(row_to_material_dto(row))))
}

/// `GET /api/materiales/{id}/archivo`
pub async fn descargar(
    State(state): State<Arc<AppState>>,
    AuthUser(usuario): AuthUser,
    AppPath(id): AppPath<i64>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let row = db_fetch_optional!(
        &state.db,
        "SELECT r.url, r.nombre_archivo, r.tipo, pm.profesor_id, pm.curso_id
         FROM recursos r
         JOIN profesor_materia pm ON pm.id = r.profesor_materia_id
         WHERE r.id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::MATERIAL_NO_ENCONTRADO, id))?;

    let owner_id = row.get_i64("profesor_id");
    let curso_id = row.get_i64("curso_id");

    let permitido = match usuario.rol {
        Rol::ADMIN => true,
        Rol::PROFESOR => {
            owner_id == usuario.id
                || db_fetch_optional!(
                    &state.db,
                    "SELECT id FROM profesor_materia WHERE profesor_id = ? AND curso_id = ? LIMIT 1",
                    usuario.id,
                    curso_id
                )?
                .is_some()
        }
        Rol::ESTUDIANTE => {
            db_fetch_optional!(
                &state.db,
                "SELECT curso_id FROM estudiantes WHERE id = ?",
                usuario.id
            )?
            .and_then(|r| r.get_opt_i64("curso_id"))
                == Some(curso_id)
        }
    };

    if !permitido {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }

    state
        .almacenamiento
        .descargar(
            row.get_opt_string("url").as_deref(),
            row.get_opt_string("nombre_archivo").as_deref(),
            row.get_opt_string("tipo").as_deref(),
            &headers,
        )
        .await
}

/// `DELETE /api/materiales/{id}` -> `204 No Content`
pub async fn eliminar(
    State(state): State<Arc<AppState>>,
    AuthUser(usuario): AuthUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<StatusCode> {
    let row = db_fetch_optional!(
        &state.db,
        "SELECT r.url, pm.profesor_id
         FROM recursos r
         JOIN profesor_materia pm ON pm.id = r.profesor_materia_id
         WHERE r.id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::MATERIAL_NO_ENCONTRADO, id))?;

    let permitido = match usuario.rol {
        Rol::ADMIN => true,
        Rol::PROFESOR => row.get_i64("profesor_id") == usuario.id,
        Rol::ESTUDIANTE => false,
    };
    if !permitido {
        return Err(AppError::new(ErrorCode::ACCESO_DENEGADO));
    }

    state
        .almacenamiento
        .eliminar(row.get_opt_string("url").as_deref())
        .await;
    db_execute!(&state.db, "DELETE FROM recursos WHERE id = ?", id)?;
    Ok(StatusCode::NO_CONTENT)
}
