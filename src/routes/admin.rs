use crate::db::{DbPool, DbRow};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{
    AdminUser, AppJson, AppPath, AppQuery, cargar_usuario_por_id, resolve_auth_user,
    row_to_usuario,
};
use crate::security::maintenance::DrainResult;
use crate::models::{
    AuditLogJson, Curso, EstadoProfesor, Materia, ProfesorMateriaJson, Rol, UsuarioJson,
};
use crate::routes::auth::{RegistroUsuarioDto, crear_usuario_en_bd};
use crate::security::jwt::hash_password;
use crate::services::auditoria;
use crate::services::politica::validar_email_basico;
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_one, db_fetch_optional};
use axum::{
    Json,
    extract::{ConnectInfo, State},
    http::{Extensions, HeaderMap},
};
use std::net::SocketAddr;
use std::time::Duration;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

// =========================================================================
// Helpers de carga de entidades polimórficas (JOIN sin N+1)
// =========================================================================

const SELECT_USUARIOS_FULL: &str = r#"
SELECT u.id, u.nombre, u.apellido, u.correo, u.identificacion, u.tipo_identificacion,
       u."contraseña" AS contrasena_hash, u.rol, u.edad, u.creado_en, u.fecha_ingreso,
       u.activo, u.credenciales_actualizadas_en, u.debe_cambiar_contrasena, u.sexo,
       e.estado AS est_estado, c.grado AS cur_grado, c.grupo AS cur_grupo,
       p.estado AS prof_estado
FROM usuarios u
LEFT JOIN estudiantes e ON e.id = u.id
LEFT JOIN cursos c ON c.id = e.curso_id
LEFT JOIN profesores p ON p.id = u.id
"#;

pub fn row_to_usuario_json(r: DbRow) -> UsuarioJson {
    let est_estado = r.get_opt_string("est_estado");
    let prof_estado = r.get_opt_string("prof_estado");
    let curso_nombre = match (r.get_opt_i32("cur_grado"), r.get_opt_string("cur_grupo")) {
        (Some(g), Some(gr)) => Some(format!("{g}-{gr}")),
        _ => None,
    };
    let u = row_to_usuario(r);
    let estado = match u.rol {
        Rol::ESTUDIANTE => est_estado.or_else(|| Some("activo".into())),
        Rol::PROFESOR => prof_estado.or_else(|| Some("activo".into())),
        Rol::ADMIN => None,
    };
    UsuarioJson::from_db(&u, curso_nombre, estado)
}

pub async fn cargar_usuario_json_por_id(db: &DbPool, id: i64) -> AppResult<Option<UsuarioJson>> {
    let row = db_fetch_optional!(
        db,
        &format!("{SELECT_USUARIOS_FULL} WHERE u.id = ?"),
        id
    )?;
    Ok(row.map(row_to_usuario_json))
}

const SELECT_PM_FULL: &str = r#"
SELECT pm.id AS pm_id,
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
"#;

pub fn row_to_pm_json(r: DbRow) -> ProfesorMateriaJson {
    let pm_id = r.get_i64("pm_id");
    let materia = Materia {
        id: r.get_i64("m_id"),
        nombre: r.get_string("m_nombre"),
    };
    let curso = Curso::new(
        r.get_i64("c_id"),
        r.get_i32("c_grado"),
        r.get_string("c_grupo"),
    );
    let prof_estado = r.get_opt_string("prof_estado").or_else(|| Some("activo".into()));
    let u = row_to_usuario(r);
    let profesor = UsuarioJson::from_db(&u, None, prof_estado);
    ProfesorMateriaJson {
        id: pm_id,
        profesor,
        materia,
        curso,
    }
}

// =========================================================================
// 1. CURSOS
// =========================================================================

#[derive(Debug, Deserialize)]
pub struct CursoRequest {
    pub grado: Option<i32>,
    pub grupo: Option<String>,
}

fn validar_curso_req(req: &CursoRequest) -> AppResult<(i32, String)> {
    let grupo = req.grupo.as_deref().unwrap_or("").trim().to_uppercase();
    if grupo.is_empty() || grupo.chars().count() > 5 {
        return Err(AppError::field_error(
            "grupo",
            "Obligatorio, máximo 5 caracteres",
        ));
    }
    let Some(grado) = req.grado else {
        return Err(AppError::field_error("grado", "Debe estar entre 1 y 12"));
    };
    if !(1..=12).contains(&grado) {
        return Err(AppError::field_error("grado", "Debe estar entre 1 y 12"));
    }
    Ok((grado, grupo))
}

pub async fn listar_cursos(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
) -> AppResult<Json<Vec<Curso>>> {
    let rows = db_fetch_all!(
        &state.db,
        "SELECT id, grado, grupo FROM cursos ORDER BY grado ASC, grupo ASC"
    )?;
    Ok(Json(
        rows.into_iter()
            .map(|r| Curso::new(r.get_i64("id"), r.get_i32("grado"), r.get_string("grupo")))
            .collect(),
    ))
}

pub async fn obtener_curso(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Curso>> {
    let r = db_fetch_optional!(
        &state.db,
        "SELECT id, grado, grupo FROM cursos WHERE id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::CURSO_NO_ENCONTRADO, id))?;
    Ok(Json(Curso::new(
        r.get_i64("id"),
        r.get_i32("grado"),
        r.get_string("grupo"),
    )))
}

pub async fn crear_curso(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppJson(req): AppJson<CursoRequest>,
) -> AppResult<Json<Curso>> {
    let (grado, grupo) = validar_curso_req(&req)?;
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM cursos WHERE grado = ? AND UPPER(grupo) = ?",
        grado,
        grupo.as_str()
    )?
    .is_some()
    {
        let mut details = BTreeMap::new();
        details.insert("grado".into(), Value::Number(grado.into()));
        details.insert("grupo".into(), Value::String(grupo));
        return Err(AppError::with_details(ErrorCode::CURSO_DUPLICADO, None, details));
    }

    let res = db_execute!(
        &state.db,
        "INSERT INTO cursos (grado, grupo) VALUES (?, ?)",
        grado,
        grupo.as_str()
    )?;
    let curso = Curso::new(res.last_insert_id, grado, grupo);
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "CREAR_CURSO",
        &format!("ID: {}, {}", curso.id, curso.nombre),
    )
    .await;
    Ok(Json(curso))
}

pub async fn actualizar_curso(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
    AppJson(req): AppJson<CursoRequest>,
) -> AppResult<Json<Curso>> {
    if db_fetch_optional!(&state.db, "SELECT id FROM cursos WHERE id = ?", id)?.is_none() {
        return Err(AppError::not_found_id(ErrorCode::CURSO_NO_ENCONTRADO, id));
    }
    let (grado, grupo) = validar_curso_req(&req)?;
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM cursos WHERE grado = ? AND UPPER(grupo) = ? AND id <> ?",
        grado,
        grupo.as_str(),
        id
    )?
    .is_some()
    {
        let mut details = BTreeMap::new();
        details.insert("grado".into(), Value::Number(grado.into()));
        details.insert("grupo".into(), Value::String(grupo));
        return Err(AppError::with_details(ErrorCode::CURSO_DUPLICADO, None, details));
    }

    db_execute!(
        &state.db,
        "UPDATE cursos SET grado = ?, grupo = ? WHERE id = ?",
        grado,
        grupo.as_str(),
        id
    )?;
    let curso = Curso::new(id, grado, grupo);
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ACTUALIZAR_CURSO",
        &format!("ID: {}, {}", curso.id, curso.nombre),
    )
    .await;
    Ok(Json(curso))
}

pub async fn eliminar_curso(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<()> {
    let row = db_fetch_optional!(
        &state.db,
        "SELECT grado, grupo FROM cursos WHERE id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::CURSO_NO_ENCONTRADO, id))?;

    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM estudiantes WHERE curso_id = ? LIMIT 1",
        id
    )?
    .is_some()
    {
        return Err(AppError::new(ErrorCode::CURSO_CON_ESTUDIANTES));
    }
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM profesor_materia WHERE curso_id = ? LIMIT 1",
        id
    )?
    .is_some()
    {
        return Err(AppError::new(ErrorCode::CURSO_CON_ASIGNACIONES));
    }

    db_execute!(&state.db, "DELETE FROM cursos WHERE id = ?", id)?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ELIMINAR_CURSO",
        &format!(
            "ID: {}, {}-{}",
            id,
            row.get_i32("grado"),
            row.get_string("grupo")
        ),
    )
    .await;
    Ok(())
}

pub async fn estudiantes_de_curso(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Vec<UsuarioJson>>> {
    if db_fetch_optional!(&state.db, "SELECT id FROM cursos WHERE id = ?", id)?.is_none() {
        return Err(AppError::not_found_id(ErrorCode::CURSO_NO_ENCONTRADO, id));
    }
    let rows = db_fetch_all!(
        &state.db,
        &format!("{SELECT_USUARIOS_FULL} WHERE e.curso_id = ?"),
        id
    )?;
    Ok(Json(rows.into_iter().map(row_to_usuario_json).collect()))
}

// =========================================================================
// 2. MATERIAS
// =========================================================================

#[derive(Debug, Deserialize)]
pub struct MateriaRequest {
    pub nombre: Option<String>,
}

fn validar_materia_nombre(req: &MateriaRequest) -> AppResult<String> {
    let nombre = req.nombre.as_deref().unwrap_or("").trim().to_string();
    let len = nombre.chars().count();
    if !(3..=100).contains(&len) {
        return Err(AppError::field_error("nombre", "Entre 3 y 100 caracteres"));
    }
    Ok(nombre)
}

pub async fn listar_materias(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
) -> AppResult<Json<Vec<Materia>>> {
    let rows = db_fetch_all!(&state.db, "SELECT id, nombre FROM materias")?;
    Ok(Json(
        rows.into_iter()
            .map(|r| Materia {
                id: r.get_i64("id"),
                nombre: r.get_string("nombre"),
            })
            .collect(),
    ))
}

pub async fn obtener_materia(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Materia>> {
    let r = db_fetch_optional!(&state.db, "SELECT id, nombre FROM materias WHERE id = ?", id)?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::MATERIA_NO_ENCONTRADA, id))?;
    Ok(Json(Materia {
        id: r.get_i64("id"),
        nombre: r.get_string("nombre"),
    }))
}

pub async fn crear_materia(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppJson(req): AppJson<MateriaRequest>,
) -> AppResult<Json<Materia>> {
    let nombre = validar_materia_nombre(&req)?;
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM materias WHERE nombre = ?",
        nombre.as_str()
    )?
    .is_some()
    {
        return Err(AppError::detail_kv(
            ErrorCode::MATERIA_DUPLICADA,
            None,
            "nombre",
            nombre.as_str(),
        ));
    }
    let res = db_execute!(
        &state.db,
        "INSERT INTO materias (nombre) VALUES (?)",
        nombre.as_str()
    )?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "CREAR_MATERIA",
        &format!("ID: {}, {}", res.last_insert_id, nombre),
    )
    .await;
    Ok(Json(Materia {
        id: res.last_insert_id,
        nombre,
    }))
}

pub async fn actualizar_materia(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
    AppJson(req): AppJson<MateriaRequest>,
) -> AppResult<Json<Materia>> {
    if db_fetch_optional!(&state.db, "SELECT id FROM materias WHERE id = ?", id)?.is_none() {
        return Err(AppError::not_found_id(ErrorCode::MATERIA_NO_ENCONTRADA, id));
    }
    let nombre = validar_materia_nombre(&req)?;
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM materias WHERE nombre = ? AND id <> ?",
        nombre.as_str(),
        id
    )?
    .is_some()
    {
        return Err(AppError::detail_kv(
            ErrorCode::MATERIA_DUPLICADA,
            None,
            "nombre",
            nombre.as_str(),
        ));
    }
    db_execute!(
        &state.db,
        "UPDATE materias SET nombre = ? WHERE id = ?",
        nombre.as_str(),
        id
    )?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ACTUALIZAR_MATERIA",
        &format!("ID: {}, {}", id, nombre),
    )
    .await;
    Ok(Json(Materia { id, nombre }))
}

pub async fn eliminar_materia(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<()> {
    if db_fetch_optional!(&state.db, "SELECT id FROM materias WHERE id = ?", id)?.is_none() {
        return Err(AppError::not_found_id(ErrorCode::MATERIA_NO_ENCONTRADA, id));
    }
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM profesor_materia WHERE materia_id = ? LIMIT 1",
        id
    )?
    .is_some()
    {
        return Err(AppError::new(ErrorCode::MATERIA_CON_ASIGNACIONES));
    }
    db_execute!(&state.db, "DELETE FROM materias WHERE id = ?", id)?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ELIMINAR_MATERIA",
        &format!("ID: {id}"),
    )
    .await;
    Ok(())
}

// =========================================================================
// 3. ASIGNACIONES
// =========================================================================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsignacionesFiltro {
    pub curso_id: Option<i64>,
    pub materia_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursoMateriaReqQuery {
    pub curso_id: i64,
    pub materia_id: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrearAsignacionReq {
    pub profesor_id: Option<i64>,
    pub materia_id: Option<i64>,
    pub curso_id: Option<i64>,
}

pub async fn listar_asignaciones(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppQuery(q): AppQuery<AsignacionesFiltro>,
) -> AppResult<Json<Vec<ProfesorMateriaJson>>> {
    let rows = match (q.curso_id, q.materia_id) {
        (Some(cid), Some(mid)) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_PM_FULL} WHERE pm.curso_id = ? AND pm.materia_id = ?"),
            cid,
            mid
        )?,
        (Some(cid), None) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_PM_FULL} WHERE pm.curso_id = ?"),
            cid
        )?,
        (None, Some(mid)) => db_fetch_all!(
            &state.db,
            &format!("{SELECT_PM_FULL} WHERE pm.materia_id = ?"),
            mid
        )?,
        (None, None) => db_fetch_all!(&state.db, SELECT_PM_FULL)?,
    };
    Ok(Json(rows.into_iter().map(row_to_pm_json).collect()))
}

pub async fn asignaciones_curso_materia(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppQuery(q): AppQuery<CursoMateriaReqQuery>,
) -> AppResult<Json<Vec<ProfesorMateriaJson>>> {
    let rows = db_fetch_all!(
        &state.db,
        &format!("{SELECT_PM_FULL} WHERE pm.curso_id = ? AND pm.materia_id = ?"),
        q.curso_id,
        q.materia_id
    )?;
    Ok(Json(rows.into_iter().map(row_to_pm_json).collect()))
}

pub async fn crear_asignacion(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppJson(req): AppJson<CrearAsignacionReq>,
) -> AppResult<Json<ProfesorMateriaJson>> {
    let (Some(pid), Some(mid), Some(cid)) = (req.profesor_id, req.materia_id, req.curso_id) else {
        return Err(AppError::with_message(
            ErrorCode::CAMPOS_INVALIDOS,
            "profesorId, materiaId y cursoId son obligatorios",
        ));
    };

    if db_fetch_optional!(&state.db, "SELECT id FROM profesores WHERE id = ?", pid)?.is_none() {
        return Err(AppError::not_found_id(ErrorCode::PROFESOR_NO_ENCONTRADO, pid));
    }
    let mrow = db_fetch_optional!(&state.db, "SELECT nombre FROM materias WHERE id = ?", mid)?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::MATERIA_NO_ENCONTRADA, mid))?;
    let crow = db_fetch_optional!(&state.db, "SELECT grado, grupo FROM cursos WHERE id = ?", cid)?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::CURSO_NO_ENCONTRADO, cid))?;

    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM profesor_materia WHERE profesor_id = ? AND materia_id = ? AND curso_id = ?",
        pid,
        mid,
        cid
    )?
    .is_some()
    {
        return Err(AppError::new(ErrorCode::ASIGNACION_DUPLICADA));
    }

    let res = db_execute!(
        &state.db,
        "INSERT INTO profesor_materia (profesor_id, materia_id, curso_id) VALUES (?, ?, ?)",
        pid,
        mid,
        cid
    )?;
    let pm_row = db_fetch_one!(
        &state.db,
        &format!("{SELECT_PM_FULL} WHERE pm.id = ?"),
        res.last_insert_id
    )?;

    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "CREAR_ASIGNACION",
        &format!(
            "Profesor: {}, Materia: {}, Curso: {}-{}",
            pid,
            mrow.get_string("nombre"),
            crow.get_i32("grado"),
            crow.get_string("grupo")
        ),
    )
    .await;

    Ok(Json(row_to_pm_json(pm_row)))
}

pub async fn eliminar_asignacion(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<()> {
    if db_fetch_optional!(&state.db, "SELECT id FROM profesor_materia WHERE id = ?", id)?
        .is_none()
    {
        return Err(AppError::not_found_id(
            ErrorCode::ASIGNACION_NO_ENCONTRADA,
            id,
        ));
    }
    db_execute!(
        &state.db,
        "DELETE FROM bloques_horario WHERE profesor_materia_id = ?",
        id
    )?;
    db_execute!(&state.db, "DELETE FROM profesor_materia WHERE id = ?", id)?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ELIMINAR_ASIGNACION",
        &format!("ID: {id}"),
    )
    .await;
    Ok(())
}

// =========================================================================
// 4. USUARIOS, ESTUDIANTES Y PROFESORES
// =========================================================================

#[derive(Debug, Deserialize)]
pub struct UsuariosFiltro {
    pub rol: Option<String>,
}

pub async fn listar_usuarios(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppQuery(q): AppQuery<UsuariosFiltro>,
) -> AppResult<Json<Vec<UsuarioJson>>> {
    let rows = if let Some(rol_raw) = q.rol.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Some(rol) = Rol::from_str_exact(rol_raw) else {
            return Err(AppError::with_message(
                ErrorCode::PARAMETRO_INVALIDO,
                format!("Rol no válido: {rol_raw}"),
            ));
        };
        db_fetch_all!(
            &state.db,
            &format!("{SELECT_USUARIOS_FULL} WHERE u.rol = ?"),
            rol.as_str()
        )?
    } else {
        db_fetch_all!(&state.db, SELECT_USUARIOS_FULL)?
    };
    Ok(Json(rows.into_iter().map(row_to_usuario_json).collect()))
}

pub async fn crear_usuario(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppJson(dto): AppJson<RegistroUsuarioDto>,
) -> AppResult<Json<UsuarioJson>> {
    let (u, json) =
        crear_usuario_en_bd(&state.db, &dto, false, state.config.bcrypt_cost).await?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "CREAR_USUARIO",
        &format!("ID: {}, ROL: {}", u.id, u.rol.as_str()),
    )
    .await;
    Ok(Json(json))
}

pub async fn obtener_usuario(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Value>> {
    let u = cargar_usuario_por_id(&state.db, id)
        .await?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::USUARIO_NO_ENCONTRADO, id))?;
    Ok(Json(json!({
        "id": u.id,
        "nombre": u.nombre,
        "apellido": u.apellido,
        "correo": u.correo,
        "rol": u.rol.as_str()
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActualizarUsuarioDto {
    pub nombre: Option<String>,
    pub apellido: Option<String>,
    pub correo: Option<String>,
    #[serde(rename = "contraseña")]
    pub contrasena: Option<String>,
    pub rol: Option<String>,
    pub activo: Option<bool>,
}

pub async fn actualizar_usuario(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
    AppJson(dto): AppJson<ActualizarUsuarioDto>,
) -> AppResult<Json<UsuarioJson>> {
    let existente = cargar_usuario_por_id(&state.db, id)
        .await?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::USUARIO_NO_ENCONTRADO, id))?;

    let mut errs = BTreeMap::new();
    let nombre = match dto.nombre {
        Some(n) => {
            let t = n.trim().to_string();
            if !(2..=50).contains(&t.chars().count()) {
                errs.insert("nombre".into(), "Entre 2 y 50 caracteres".into());
            }
            t
        }
        None => existente.nombre.clone(),
    };
    let apellido = match dto.apellido {
        Some(a) => {
            let t = a.trim().to_string();
            if !(2..=50).contains(&t.chars().count()) {
                errs.insert("apellido".into(), "Entre 2 y 50 caracteres".into());
            }
            t
        }
        None => existente.apellido.clone(),
    };
    let correo = match dto.correo {
        Some(c) => {
            let t = c.trim().to_lowercase();
            if !validar_email_basico(&t) {
                errs.insert("correo".into(), "Correo no válido".into());
            }
            t
        }
        None => existente.correo.clone(),
    };

    if let Some(ref c) = dto.contrasena
        && !c.trim().is_empty() && (c.len() < 8 || c.len() > 100) {
            errs.insert("contraseña".into(), "Mínimo 8 caracteres".into());
        }

    if let Some(ref r) = dto.rol
        && Rol::from_str_exact(r.trim()).is_none() {
            errs.insert("rol".into(), "Rol no válido".into());
        }

    if !errs.is_empty() {
        return Err(AppError::fields_error(errs));
    }

    if !correo.eq_ignore_ascii_case(&existente.correo)
        && db_fetch_optional!(
            &state.db,
            "SELECT id FROM usuarios WHERE LOWER(correo) = ? AND id <> ?",
            correo.as_str(),
            id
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

    let mut nuevo_rol = existente.rol;
    if let Some(ref rol_str) = dto.rol {
        let parsed = Rol::from_str_exact(rol_str.trim()).unwrap();
        if parsed != existente.rol {
            if existente.rol != Rol::ADMIN || parsed != Rol::ADMIN {
                return Err(AppError::new(ErrorCode::USUARIO_CAMBIO_ROL_NO_PERMITIDO));
            }
            nuevo_rol = parsed;
        }
    }

    let nuevo_activo = match dto.activo {
        Some(false) => {
            if id == admin.id {
                return Err(AppError::new(ErrorCode::USUARIO_AUTOGESTION_NO_PERMITIDA));
            }
            false
        }
        Some(true) => true,
        None => existente.activo,
    };

    let nuevo_hash = match dto.contrasena.filter(|c| !c.trim().is_empty()) {
        Some(c) => hash_password(c, state.config.bcrypt_cost).await?,
        None => existente.contrasena_hash.clone(),
    };

    db_execute!(
        &state.db,
        r#"UPDATE usuarios
           SET nombre = ?, apellido = ?, correo = ?, "contraseña" = ?, rol = ?, activo = ?
           WHERE id = ?"#,
        nombre.as_str(),
        apellido.as_str(),
        correo.as_str(),
        nuevo_hash.as_str(),
        nuevo_rol.as_str(),
        nuevo_activo,
        id
    )?;

    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ACTUALIZAR_USUARIO",
        &format!("ID: {id}, Nombre: {nombre} {apellido}"),
    )
    .await;

    let out = cargar_usuario_json_por_id(&state.db, id)
        .await?
        .ok_or_else(|| AppError::new(ErrorCode::ERROR_INTERNO))?;
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct EstadoActivoQuery {
    #[serde(deserialize_with = "crate::models::de_bool_flexible")]
    pub activo: bool,
}

pub async fn cambiar_estado_usuario(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
    AppQuery(q): AppQuery<EstadoActivoQuery>,
) -> AppResult<Json<UsuarioJson>> {
    if cargar_usuario_por_id(&state.db, id).await?.is_none() {
        return Err(AppError::not_found_id(ErrorCode::USUARIO_NO_ENCONTRADO, id));
    }
    if !q.activo && id == admin.id {
        return Err(AppError::new(ErrorCode::USUARIO_AUTOGESTION_NO_PERMITIDA));
    }
    db_execute!(
        &state.db,
        "UPDATE usuarios SET activo = ? WHERE id = ?",
        q.activo,
        id
    )?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "CAMBIAR_ESTADO_USUARIO",
        &format!("ID: {id}, Activo: {}", q.activo),
    )
    .await;
    let out = cargar_usuario_json_por_id(&state.db, id)
        .await?
        .ok_or_else(|| AppError::new(ErrorCode::ERROR_INTERNO))?;
    Ok(Json(out))
}

pub async fn eliminar_usuario(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<()> {
    let u = cargar_usuario_por_id(&state.db, id)
        .await?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::USUARIO_NO_ENCONTRADO, id))?;
    if id == admin.id {
        return Err(AppError::new(ErrorCode::USUARIO_AUTOGESTION_NO_PERMITIDA));
    }
    if u.rol == Rol::PROFESOR
        && db_fetch_optional!(
            &state.db,
            "SELECT id FROM profesor_materia WHERE profesor_id = ? LIMIT 1",
            id
        )?
        .is_some()
    {
        return Err(AppError::new(ErrorCode::PROFESOR_CON_ASIGNACIONES));
    }

    match u.rol {
        Rol::ESTUDIANTE => {
            db_execute!(&state.db, "DELETE FROM estudiantes WHERE id = ?", id)?;
        }
        Rol::PROFESOR => {
            db_execute!(&state.db, "DELETE FROM profesores WHERE id = ?", id)?;
        }
        Rol::ADMIN => {}
    }
    db_execute!(&state.db, "DELETE FROM usuarios WHERE id = ?", id)?;

    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ELIMINAR_USUARIO",
        &format!("ID: {id}, Rol: {}", u.rol.as_str()),
    )
    .await;
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsignarCursoQuery {
    pub curso_id: i64,
}

pub async fn asignar_curso_estudiante(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
    AppQuery(q): AppQuery<AsignarCursoQuery>,
) -> AppResult<Json<UsuarioJson>> {
    let est = db_fetch_optional!(
        &state.db,
        "SELECT curso_id FROM estudiantes WHERE id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ESTUDIANTE_NO_ENCONTRADO, id))?;
    let crow = db_fetch_optional!(
        &state.db,
        "SELECT grado, grupo FROM cursos WHERE id = ?",
        q.curso_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::CURSO_NO_ENCONTRADO, q.curso_id))?;

    if est.get_opt_i64("curso_id") == Some(q.curso_id) {
        return Err(AppError::new(ErrorCode::ESTUDIANTE_YA_EN_CURSO));
    }
    db_execute!(
        &state.db,
        "UPDATE estudiantes SET curso_id = ? WHERE id = ?",
        q.curso_id,
        id
    )?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ASIGNAR_CURSO_ESTUDIANTE",
        &format!(
            "Estudiante: {id}, Curso: {}-{}",
            crow.get_i32("grado"),
            crow.get_string("grupo")
        ),
    )
    .await;
    let out = cargar_usuario_json_por_id(&state.db, id)
        .await?
        .ok_or_else(|| AppError::new(ErrorCode::ERROR_INTERNO))?;
    Ok(Json(out))
}

pub async fn obtener_profesor(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<UsuarioJson>> {
    if db_fetch_optional!(&state.db, "SELECT id FROM profesores WHERE id = ?", id)?.is_none() {
        return Err(AppError::not_found_id(ErrorCode::PROFESOR_NO_ENCONTRADO, id));
    }
    let out = cargar_usuario_json_por_id(&state.db, id)
        .await?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::PROFESOR_NO_ENCONTRADO, id))?;
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct EstadoProfesorBody {
    pub estado: Option<String>,
}

pub async fn cambiar_estado_profesor(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
    AppJson(body): AppJson<EstadoProfesorBody>,
) -> AppResult<Json<UsuarioJson>> {
    if db_fetch_optional!(&state.db, "SELECT id FROM profesores WHERE id = ?", id)?.is_none() {
        return Err(AppError::not_found_id(ErrorCode::PROFESOR_NO_ENCONTRADO, id));
    }
    let estado = body
        .estado
        .as_deref()
        .and_then(EstadoProfesor::parse_ci)
        .ok_or_else(|| AppError::new(ErrorCode::PROFESOR_ESTADO_INVALIDO))?;

    db_execute!(
        &state.db,
        "UPDATE profesores SET estado = ? WHERE id = ?",
        estado.as_str(),
        id
    )?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "CAMBIAR_ESTADO_PROFESOR",
        &format!("ID: {id}, Estado: {}", estado.as_str()),
    )
    .await;
    let out = cargar_usuario_json_por_id(&state.db, id)
        .await?
        .ok_or_else(|| AppError::new(ErrorCode::ERROR_INTERNO))?;
    Ok(Json(out))
}

pub async fn asignaciones_profesor(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Vec<ProfesorMateriaJson>>> {
    let rows = db_fetch_all!(
        &state.db,
        &format!("{SELECT_PM_FULL} WHERE pm.profesor_id = ?"),
        id
    )?;
    Ok(Json(rows.into_iter().map(row_to_pm_json).collect()))
}

pub async fn materias_profesor(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<Json<Vec<Materia>>> {
    let rows = db_fetch_all!(
        &state.db,
        "SELECT DISTINCT m.id, m.nombre
         FROM profesor_materia pm
         JOIN materias m ON m.id = pm.materia_id
         WHERE pm.profesor_id = ?",
        id
    )?;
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

// =========================================================================
// 5. ESTADÍSTICAS, AUDITORÍA, SISTEMA Y RED
// =========================================================================

/// `GET /api/admin/stats` — una sola consulta SQL escalar en lugar de 5 `COUNT(*)`.
pub async fn stats(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
) -> AppResult<Json<Value>> {
    let row = db_fetch_one!(
        &state.db,
        "SELECT (SELECT COUNT(*) FROM usuarios) AS usuarios,
                (SELECT COUNT(*) FROM estudiantes) AS estudiantes,
                (SELECT COUNT(*) FROM profesores) AS profesores,
                (SELECT COUNT(*) FROM cursos) AS cursos,
                (SELECT COUNT(*) FROM materias) AS materias"
    )?;
    Ok(Json(json!({
        "usuarios": row.get_i64("usuarios"),
        "estudiantes": row.get_i64("estudiantes"),
        "profesores": row.get_i64("profesores"),
        "cursos": row.get_i64("cursos"),
        "materias": row.get_i64("materias")
    })))
}

#[derive(Debug, Deserialize)]
pub struct AuditoriaQuery {
    pub limite: Option<i32>,
}

pub async fn listar_auditoria(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppQuery(q): AppQuery<AuditoriaQuery>,
) -> AppResult<Json<Vec<AuditLogJson>>> {
    Ok(Json(
        auditoria::listar(&state.db, q.limite.unwrap_or(500)).await?,
    ))
}

pub async fn system_status(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
) -> Json<Value> {
    Json(json!({
        "uptime": state.started_at.elapsed().as_millis() as u64,
        "memory": 0u64,
        "status": "RUNNING"
    }))
}

pub async fn system_shutdown(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
) -> Json<Value> {
    let tx = state.shutdown_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let _ = tx.send(true);
    });
    Json(json!({
        "message": "El servidor se apagará en un momento.",
        "status": "SHUTDOWN_INITIATED"
    }))
}

async fn authorize_maintenance_control(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    peer_ip: Option<std::net::IpAddr>,
) -> AppResult<()> {
    // 1. Token local efímero de mantenimiento (restringido estrictamente a loopback)
    if peer_ip.is_some_and(|ip| ip.is_loopback())
        && let Some(tok) = headers
            .get("x-rep-maintenance-token")
            .and_then(|v| v.to_str().ok())
        && state.maintenance.verify_local_token(tok)
    {
        return Ok(());
    }

    // 2. Alternativa: administrador autenticado (JWT o sesión web) sin cambio de contraseña pendiente
    match resolve_auth_user(state, headers, "/api/admin/system/maintenance", true).await? {
        Some(u) if u.debe_cambiar_contrasena => {
            Err(AppError::new(ErrorCode::CAMBIO_CONTRASENA_OBLIGATORIO))
        }
        Some(u) if u.rol == Rol::ADMIN => Ok(()),
        Some(_) => Err(AppError::new(ErrorCode::ACCESO_DENEGADO)),
        None => Err(AppError::new(ErrorCode::NO_AUTENTICADO)),
    }
}

fn maintenance_status_json(state: &Arc<AppState>) -> Value {
    let maintenance = state.maintenance.is_maintenance();
    let in_flight = state.maintenance.in_flight();
    json!({
        "maintenance": maintenance,
        "markerPresent": state.maintenance.marker_present(),
        "inFlightRequests": in_flight,
        "activeAdminWebSessions": state.sessions.active_count(),
        "lastAuthenticatedActivitySec": state.maintenance.seconds_since_last_auth_activity(),
        "safeToStop": maintenance && in_flight == 0
    })
}

pub async fn system_maintenance_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    extensions: Extensions,
) -> AppResult<Json<Value>> {
    let peer_ip = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    authorize_maintenance_control(&state, &headers, peer_ip).await?;
    Ok(Json(maintenance_status_json(&state)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceToggleDto {
    pub enabled: bool,
    pub drain_timeout_ms: Option<u64>,
}

pub async fn system_maintenance_set(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    extensions: Extensions,
    AppJson(dto): AppJson<MaintenanceToggleDto>,
) -> AppResult<Json<Value>> {
    let peer_ip = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    authorize_maintenance_control(&state, &headers, peer_ip).await?;
    if dto.enabled {
        let timeout = Duration::from_millis(dto.drain_timeout_ms.unwrap_or(15_000).clamp(100, 120_000));
        let drain = state.maintenance.enter_and_drain(timeout).await;
        let drained = matches!(drain, DrainResult::Drained);
        let mut out = maintenance_status_json(&state);
        if let Some(obj) = out.as_object_mut() {
            obj.insert("drained".into(), json!(drained));
        }
        Ok(Json(out))
    } else {
        state.maintenance.exit_maintenance();
        let mut out = maintenance_status_json(&state);
        if let Some(obj) = out.as_object_mut() {
            obj.insert("drained".into(), json!(true));
        }
        Ok(Json(out))
    }
}

pub async fn red_estado(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
) -> Json<Value> {
    Json(state.red.estado_completo().await)
}

#[derive(Debug, Deserialize)]
pub struct ActualizarRedDto {
    pub nombre: Option<String>,
    pub descubrimiento: Option<bool>,
}

pub async fn red_actualizar(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppJson(dto): AppJson<ActualizarRedDto>,
) -> AppResult<Json<Value>> {
    if let Some(ref n) = dto.nombre
        && n.chars().count() > 60 {
            return Err(AppError::field_error("nombre", "Máximo 60 caracteres"));
        }
    let cambio_disc = state
        .red
        .actualizar(dto.nombre.as_deref(), dto.descubrimiento)?;
    if cambio_disc {
        state.red.reconfigurar();
    }
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "CONFIGURAR_RED",
        &format!(
            "nombre={}, descubrimiento={}",
            state.red.nombre(),
            state.red.descubrimiento_activo()
        ),
    )
    .await;
    Ok(Json(state.red.estado_completo().await))
}

#[derive(Debug, Deserialize)]
pub struct HotspotDto {
    pub ssid: Option<String>,
    pub clave: Option<String>,
}

pub async fn red_hotspot_activar(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppJson(dto): AppJson<HotspotDto>,
) -> AppResult<Json<Value>> {
    state
        .red
        .activar_hotspot(dto.ssid.as_deref(), dto.clave.as_deref())
        .await?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ACTIVAR_HOTSPOT",
        &format!("ssid={}", dto.ssid.as_deref().unwrap_or("")),
    )
    .await;
    Ok(Json(state.red.estado_completo().await))
}

pub async fn red_hotspot_desactivar(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
) -> AppResult<Json<Value>> {
    state.red.desactivar_hotspot().await?;
    auditoria::registrar(&state.db, &admin.identificacion, "DESACTIVAR_HOTSPOT", "").await;
    Ok(Json(state.red.estado_completo().await))
}
