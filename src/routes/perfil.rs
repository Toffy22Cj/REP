use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{AppJson, AuthUser, cargar_usuario_por_id};
use crate::models::{Rol, Sexo};
use crate::security::jwt::{hash_password, verify_password};
use crate::services::auditoria;
use crate::services::politica::{validar_email_basico, validar_fortaleza_contrasena};
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_optional};
use axum::{Json, extract::State};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfilDto {
    pub id: i64,
    pub nombre: String,
    pub apellido: String,
    pub correo: String,
    pub identificacion: String,
    pub tipo_identificacion: Option<String>,
    pub rol: String,
    pub edad: Option<i32>,
    pub sexo: Option<String>,
    pub fecha_ingreso: Option<NaiveDate>,
    pub curso: Option<String>,
    pub asignaciones: Vec<String>,
    pub debe_cambiar_contrasena: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActualizarPerfilDto {
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub apellido: String,
    #[serde(default)]
    pub correo: String,
    pub sexo: Option<Sexo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CambiarContrasenaDto {
    #[serde(default)]
    pub actual: String,
    #[serde(default)]
    pub nueva: String,
}

async fn construir_perfil(state: &AppState, usuario_id: i64) -> AppResult<PerfilDto> {
    let u = cargar_usuario_por_id(&state.db, usuario_id)
        .await?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::USUARIO_NO_ENCONTRADO, usuario_id))?;

    let curso = if u.rol == Rol::ESTUDIANTE {
        db_fetch_optional!(
            &state.db,
            "SELECT c.grado, c.grupo FROM estudiantes e JOIN cursos c ON c.id = e.curso_id WHERE e.id = ?",
            u.id
        )?
        .map(|r| format!("{}-{}", r.get_i32("grado"), r.get_string("grupo")))
    } else {
        None
    };

    let asignaciones = if u.rol == Rol::PROFESOR {
        let rows = db_fetch_all!(
            &state.db,
            "SELECT m.nombre AS mat, c.grado, c.grupo
             FROM profesor_materia pm
             JOIN materias m ON m.id = pm.materia_id
             JOIN cursos c ON c.id = pm.curso_id
             WHERE pm.profesor_id = ?",
            u.id
        )?;
        let mut list: Vec<String> = rows
            .into_iter()
            .map(|r| {
                format!(
                    "{} · {}-{}",
                    r.get_string("mat"),
                    r.get_i32("grado"),
                    r.get_string("grupo")
                )
            })
            .collect();
        list.sort();
        list
    } else {
        Vec::new()
    };

    Ok(PerfilDto {
        id: u.id,
        nombre: u.nombre,
        apellido: u.apellido,
        correo: u.correo,
        identificacion: u.identificacion,
        tipo_identificacion: Some(u.tipo_identificacion.as_str().to_string()),
        rol: u.rol.as_str().to_string(),
        edad: u.edad,
        sexo: u.sexo.map(|s| s.as_str().to_string()),
        fecha_ingreso: u.fecha_ingreso,
        curso,
        asignaciones,
        debe_cambiar_contrasena: u.debe_cambiar_contrasena,
    })
}

/// `GET /api/perfil` y `GET /api/admin/perfil`
pub async fn obtener(
    State(state): State<Arc<AppState>>,
    AuthUser(usuario): AuthUser,
) -> AppResult<Json<PerfilDto>> {
    Ok(Json(construir_perfil(&state, usuario.id).await?))
}

/// `PUT /api/perfil` y `PUT /api/admin/perfil`
pub async fn actualizar(
    State(state): State<Arc<AppState>>,
    AuthUser(usuario): AuthUser,
    AppJson(dto): AppJson<ActualizarPerfilDto>,
) -> AppResult<Json<PerfilDto>> {
    let mut errs = BTreeMap::new();
    let nombre = dto.nombre.trim();
    let apellido = dto.apellido.trim();
    let correo = dto.correo.trim().to_lowercase();

    if nombre.is_empty() || !(2..=50).contains(&nombre.chars().count()) {
        errs.insert(
            "nombre".into(),
            "El nombre debe tener entre 2 y 50 caracteres".into(),
        );
    }
    if apellido.is_empty() || !(2..=50).contains(&apellido.chars().count()) {
        errs.insert(
            "apellido".into(),
            "El apellido debe tener entre 2 y 50 caracteres".into(),
        );
    }
    if !validar_email_basico(&correo) {
        errs.insert("correo".into(), "El correo no tiene un formato válido".into());
    }
    if !errs.is_empty() {
        return Err(AppError::fields_error(errs));
    }

    if !correo.eq_ignore_ascii_case(&usuario.correo)
        && db_fetch_optional!(
            &state.db,
            "SELECT id FROM usuarios WHERE LOWER(correo) = ? AND id <> ?",
            correo.as_str(),
            usuario.id
        )?
        .is_some()
    {
        return Err(AppError::detail_kv(
            ErrorCode::USUARIO_CORREO_DUPLICADO,
            None,
            "correo",
            correo.as_str(),
        ));
    }

    let sexo_str = dto.sexo.map(|s| s.as_str());
    db_execute!(
        &state.db,
        "UPDATE usuarios SET nombre = ?, apellido = ?, correo = ?, sexo = ? WHERE id = ?",
        nombre,
        apellido,
        correo.as_str(),
        sexo_str,
        usuario.id
    )?;

    auditoria::registrar(
        &state.db,
        &usuario.identificacion,
        "ACTUALIZAR_PERFIL",
        &format!("Usuario {}", usuario.id),
    )
    .await;

    Ok(Json(construir_perfil(&state, usuario.id).await?))
}

/// `PUT /api/perfil/contrasena` y `PUT /api/admin/perfil/contrasena`
pub async fn cambiar_contrasena(
    State(state): State<Arc<AppState>>,
    AuthUser(usuario): AuthUser,
    AppJson(dto): AppJson<CambiarContrasenaDto>,
) -> AppResult<Json<Value>> {
    let mut errs = BTreeMap::new();
    if dto.actual.trim().is_empty() {
        errs.insert("actual".into(), "Obligatoria".into());
    }
    if dto.nueva.trim().is_empty() || dto.nueva.len() > 100 {
        errs.insert("nueva".into(), "Obligatoria, máximo 100 caracteres".into());
    }
    if !errs.is_empty() {
        return Err(AppError::fields_error(errs));
    }

    if !verify_password(dto.actual, usuario.contrasena_hash.clone()).await? {
        return Err(AppError::detail_kv(
            ErrorCode::CONTRASENA_ACTUAL_INCORRECTA,
            None,
            "actual",
            "Incorrecta",
        ));
    }

    validar_fortaleza_contrasena(&dto.nueva, &usuario.identificacion)?;

    if verify_password(dto.nueva.clone(), usuario.contrasena_hash.clone()).await? {
        return Err(AppError::detail_kv(
            ErrorCode::CONTRASENA_REPETIDA,
            None,
            "nueva",
            "Igual a la actual",
        ));
    }

    let nuevo_hash = hash_password(dto.nueva, state.config.bcrypt_cost).await?;
    let ahora = Local::now().naive_local();
    db_execute!(
        &state.db,
        r#"UPDATE usuarios
           SET "contraseña" = ?, credenciales_actualizadas_en = ?, debe_cambiar_contrasena = 0
           WHERE id = ?"#,
        nuevo_hash,
        ahora,
        usuario.id
    )?;

    state.primer_acceso.olvidar(&usuario.identificacion);
    auditoria::registrar(
        &state.db,
        &usuario.identificacion,
        "CAMBIAR_CONTRASENA",
        &format!("Usuario {}", usuario.id),
    )
    .await;

    let actualizado = cargar_usuario_por_id(&state.db, usuario.id)
        .await?
        .ok_or_else(|| AppError::new(ErrorCode::ERROR_INTERNO))?;
    let token = state.jwt.generate_token(&actualizado)?;

    Ok(Json(json!({
        "token": token,
        "mensaje": "Contraseña actualizada"
    })))
}
