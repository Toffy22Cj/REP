use crate::db::DbPool;
use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{AppJson, cargar_usuario_por_id, cargar_usuario_por_identificacion};
use crate::models::{
    Curso, Rol, Sexo, TipoIdentificacion, UsuarioDb, UsuarioJson, de_opt_i32_from_str_or_num,
    de_opt_i64_from_str_or_num,
};
use crate::security::jwt::{hash_password, verify_password};
use crate::security::sessions::SessionStore;
use crate::services::politica::{validar_documento_identidad, validar_email_basico};
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_optional};
use axum::{
    Form, Json,
    extract::{ConnectInfo, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    #[serde(default)]
    pub identificacion: String,
    #[serde(default)]
    pub password: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthUsuarioDto {
    pub id: i64,
    pub nombre: String,
    pub apellido: String,
    pub correo: String,
    pub identificacion: String,
    pub rol: Rol,
    pub debe_cambiar_contrasena: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    pub usuario: AuthUsuarioDto,
    pub token: String,
    pub mensaje: String,
    pub success: bool,
}

/// `POST /api/auth/login`
pub async fn login(
    State(state): State<Arc<AppState>>,
    AppJson(req): AppJson<LoginRequest>,
) -> AppResult<Json<LoginResponse>> {
    let mut errs = BTreeMap::new();
    let ident = req.identificacion.trim();
    if ident.is_empty() {
        errs.insert(
            "identificacion".to_string(),
            "La identificación es obligatoria".to_string(),
        );
    } else if ident.len() > 50 {
        errs.insert(
            "identificacion".to_string(),
            "La identificación no puede superar 50 caracteres".to_string(),
        );
    }
    if req.password.trim().is_empty() {
        errs.insert(
            "password".to_string(),
            "La contraseña es obligatoria".to_string(),
        );
    } else if req.password.len() > 100 {
        errs.insert(
            "password".to_string(),
            "La contraseña no puede superar 100 caracteres".to_string(),
        );
    }
    if !errs.is_empty() {
        return Err(AppError::fields_error(errs));
    }

    let usuario = cargar_usuario_por_identificacion(&state.db, ident)
        .await?
        .ok_or_else(|| {
            AppError::with_message(ErrorCode::CREDENCIALES_INVALIDAS, "Credenciales inválidas")
        })?;

    let ok = verify_password(req.password, usuario.contrasena_hash.clone()).await?;
    if !ok {
        return Err(AppError::with_message(
            ErrorCode::CREDENCIALES_INVALIDAS,
            "Credenciales inválidas",
        ));
    }

    if !usuario.activo {
        return Err(AppError::with_message(
            ErrorCode::CUENTA_INACTIVA,
            "La cuenta está inactiva. Si acaba de solicitarla, espere a que la administración la active",
        ));
    }

    let token = state.jwt.generate_token(&usuario)?;
    Ok(Json(LoginResponse {
        usuario: AuthUsuarioDto {
            id: usuario.id,
            nombre: usuario.nombre,
            apellido: usuario.apellido,
            correo: usuario.correo,
            identificacion: usuario.identificacion,
            rol: usuario.rol,
            debe_cambiar_contrasena: usuario.debe_cambiar_contrasena,
        },
        token,
        mensaje: "Autenticación exitosa".to_string(),
        success: true,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistroUsuarioDto {
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub apellido: String,
    #[serde(default)]
    pub correo: String,
    #[serde(default)]
    pub identificacion: String,
    #[serde(default)]
    pub tipo_identificacion: String,
    #[serde(default, rename = "contraseña")]
    pub contrasena: String,
    #[serde(default)]
    pub rol: String,
    #[serde(default)]
    pub activo: bool,
    pub fecha_ingreso: Option<NaiveDate>,
    pub sexo: Option<Sexo>,
    #[serde(default, deserialize_with = "de_opt_i32_from_str_or_num")]
    pub edad: Option<i32>,
    #[serde(default, deserialize_with = "de_opt_i64_from_str_or_num")]
    pub curso_id: Option<i64>,
}

/// Lógica compartida de validación y alta de usuarios (usada por `POST /api/registro` y `POST /api/admin/usuarios`).
pub async fn crear_usuario_en_bd(
    db: &DbPool,
    dto: &RegistroUsuarioDto,
    forzar_inactivo: bool,
    bcrypt_cost: u32,
) -> AppResult<(UsuarioDb, UsuarioJson)> {
    let mut errs = BTreeMap::new();
    let nombre = dto.nombre.trim();
    if nombre.is_empty() {
        errs.insert("nombre".into(), "El nombre es obligatorio".into());
    } else if nombre.chars().count() < 2 || nombre.chars().count() > 50 {
        errs.insert(
            "nombre".into(),
            "El nombre debe tener entre 2 y 50 caracteres".into(),
        );
    }

    let apellido = dto.apellido.trim();
    if apellido.is_empty() {
        errs.insert("apellido".into(), "El apellido es obligatorio".into());
    } else if apellido.chars().count() < 2 || apellido.chars().count() > 50 {
        errs.insert(
            "apellido".into(),
            "El apellido debe tener entre 2 y 50 caracteres".into(),
        );
    }

    let correo_trim = dto.correo.trim();
    if correo_trim.is_empty() {
        errs.insert("correo".into(), "El correo es obligatorio".into());
    } else if !validar_email_basico(correo_trim) {
        errs.insert("correo".into(), "El correo no tiene un formato válido".into());
    }

    let ident = dto.identificacion.trim();
    if ident.is_empty() {
        errs.insert("identificacion".into(), "La identificación es obligatoria".into());
    } else if !(5..=20).contains(&ident.len()) || !ident.chars().all(|c| c.is_ascii_digit()) {
        errs.insert(
            "identificacion".into(),
            "La identificación debe tener entre 5 y 20 dígitos (solo números)".into(),
        );
    }

    let tipo = dto.tipo_identificacion.trim();
    if tipo.is_empty() {
        errs.insert(
            "tipoIdentificacion".into(),
            "El tipo de identificación es obligatorio".into(),
        );
    } else if TipoIdentificacion::from_str_exact(tipo).is_none() {
        errs.insert(
            "tipoIdentificacion".into(),
            "El tipo de identificación debe ser CC o TI".into(),
        );
    }

    if dto.contrasena.trim().is_empty() {
        errs.insert("contraseña".into(), "La contraseña es obligatoria".into());
    } else if dto.contrasena.len() < 8 || dto.contrasena.len() > 100 {
        errs.insert(
            "contraseña".into(),
            "La contraseña debe tener al menos 8 caracteres".into(),
        );
    }

    let rol_str = dto.rol.trim();
    if rol_str.is_empty() {
        errs.insert("rol".into(), "El rol es obligatorio".into());
    } else if Rol::from_str_exact(rol_str).is_none() {
        errs.insert(
            "rol".into(),
            "El rol debe ser ADMIN, PROFESOR o ESTUDIANTE".into(),
        );
    }

    if let Some(e) = dto.edad
        && !(5..=120).contains(&e) {
            errs.insert("edad".into(), "La edad debe estar entre 5 y 120 años".into());
        }

    if !errs.is_empty() {
        return Err(AppError::fields_error(errs));
    }

    let rol = Rol::from_str_exact(rol_str).unwrap();
    let correo = correo_trim.to_lowercase();

    // Unicidad antes de política de documento (orden exacto de Java)
    if db_fetch_optional!(
        db,
        "SELECT id FROM usuarios WHERE identificacion = ?",
        ident
    )?
    .is_some()
    {
        return Err(AppError::detail_kv(
            ErrorCode::USUARIO_IDENTIFICACION_DUPLICADA,
            None,
            "identificacion",
            ident,
        ));
    }
    if db_fetch_optional!(
        db,
        "SELECT id FROM usuarios WHERE LOWER(correo) = ?",
        correo.as_str()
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

    // Reglas colombianas de documento según edad
    validar_documento_identidad(tipo, ident, dto.edad)?;

    // Validación de subtipo (ESTUDIANTE exige edad y curso válido)
    let mut curso_nombre_opt: Option<String> = None;
    if rol == Rol::ESTUDIANTE {
        if dto.edad.is_none() {
            return Err(AppError::new(ErrorCode::ESTUDIANTE_SIN_EDAD));
        }
        let cid = dto
            .curso_id
            .ok_or_else(|| AppError::new(ErrorCode::ESTUDIANTE_SIN_CURSO))?;
        let crow = db_fetch_optional!(db, "SELECT grado, grupo FROM cursos WHERE id = ?", cid)?
            .ok_or_else(|| AppError::not_found_id(ErrorCode::CURSO_NO_ENCONTRADO, cid))?;
        curso_nombre_opt = Some(format!(
            "{}-{}",
            crow.get_i32("grado"),
            crow.get_string("grupo")
        ));
    }

    let activo = if forzar_inactivo { false } else { dto.activo };
    let hash = hash_password(dto.contrasena.clone(), bcrypt_cost).await?;
    let now = Local::now().naive_local();
    let sexo_str = dto.sexo.map(|s| s.as_str());

    let res = db_execute!(
        db,
        r#"INSERT INTO usuarios (nombre, apellido, correo, identificacion, tipo_identificacion, "contraseña", rol, edad, creado_en, fecha_ingreso, activo, debe_cambiar_contrasena, sexo)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?)"#,
        nombre,
        apellido,
        correo.as_str(),
        ident,
        tipo,
        hash,
        rol.as_str(),
        dto.edad,
        now,
        dto.fecha_ingreso,
        activo,
        sexo_str
    )?;
    let new_id = res.last_insert_id;

    let estado_opt = match rol {
        Rol::ESTUDIANTE => {
            let cid = dto.curso_id.unwrap();
            let edad = dto.edad.unwrap();
            db_execute!(
                db,
                "INSERT INTO estudiantes (id, curso_id, estado, edad) VALUES (?, ?, 'activo', ?)",
                new_id,
                cid,
                edad
            )?;
            Some("activo".to_string())
        }
        Rol::PROFESOR => {
            db_execute!(
                db,
                "INSERT INTO profesores (id, edad, fecha_ingreso, estado) VALUES (?, ?, ?, 'activo')",
                new_id,
                dto.edad,
                dto.fecha_ingreso
            )?;
            Some("activo".to_string())
        }
        Rol::ADMIN => None,
    };

    let u = cargar_usuario_por_id(db, new_id)
        .await?
        .ok_or_else(|| AppError::new(ErrorCode::ERROR_INTERNO))?;
    let json = UsuarioJson::from_db(&u, curso_nombre_opt, estado_opt);
    Ok((u, json))
}

/// `POST /api/registro` — registro público (solo `ESTUDIANTE`, siempre queda inactivo).
pub async fn registro_publico(
    State(state): State<Arc<AppState>>,
    AppJson(dto): AppJson<RegistroUsuarioDto>,
) -> AppResult<(StatusCode, Json<UsuarioJson>)> {
    if dto.rol.trim() != "ESTUDIANTE" {
        return Err(AppError::new(ErrorCode::REGISTRO_ROL_NO_PERMITIDO));
    }
    let (_, user_json) =
        crear_usuario_en_bd(&state.db, &dto, true, state.config.bcrypt_cost).await?;
    Ok((StatusCode::CREATED, Json(user_json)))
}

/// `GET /api/public/cursos`
pub async fn public_cursos(State(state): State<Arc<AppState>>) -> AppResult<Json<Vec<Curso>>> {
    let rows = db_fetch_all!(
        &state.db,
        "SELECT id, grado, grupo FROM cursos ORDER BY grado ASC, grupo ASC"
    )?;
    let list = rows
        .into_iter()
        .map(|r| Curso::new(r.get_i64("id"), r.get_i32("grado"), r.get_string("grupo")))
        .collect();
    Ok(Json(list))
}

/// `GET /api/public/servidor`
pub async fn public_servidor(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(state.red.identidad_publica())
}

// =========================================================================
// Panel Web Admin: Form Login, Logout y Primer Acceso
// =========================================================================

#[derive(Debug, Deserialize)]
pub struct AdminLoginForm {
    #[serde(default)]
    pub identificacion: String,
    #[serde(default)]
    pub password: String,
}

/// `POST /admin/login` (`application/x-www-form-urlencoded`)
pub async fn admin_form_login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(form): Form<AdminLoginForm>,
) -> Response {
    // Rotación contra fijación de sesión: invalidar cookie previa si existía
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok())
        && let Some(old_sid) = SessionStore::extract_cookie(cookie_hdr) {
            state.sessions.remove(&old_sid);
        }

    let ident = form.identificacion.trim();
    let ok_user = match cargar_usuario_por_identificacion(&state.db, ident).await {
        Ok(Some(u)) if u.activo && u.rol == Rol::ADMIN => {
            match verify_password(form.password, u.contrasena_hash.clone()).await {
                Ok(true) => Some(u),
                _ => None,
            }
        }
        _ => None,
    };

    if let Some(u) = ok_user {
        let sid = state.sessions.create(u.id, u.identificacion);
        let mut resp = Redirect::to("/admin/index.html").into_response();
        if let Ok(val) = HeaderValue::from_str(&SessionStore::build_set_cookie(&sid)) {
            resp.headers_mut().insert(header::SET_COOKIE, val);
        }
        resp
    } else {
        Redirect::to("/admin/login.html?error").into_response()
    }
}

/// `GET /admin/logout` y `POST /admin/logout`
pub async fn admin_logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok())
        && let Some(sid) = SessionStore::extract_cookie(cookie_hdr) {
            state.sessions.remove(&sid);
        }
    let mut resp = Redirect::to("/admin/login.html").into_response();
    if let Ok(val) = HeaderValue::from_str(&SessionStore::build_clear_cookie()) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

/// `GET /admin/primer-acceso` — muestra la contraseña provisional una sola vez solo en loopback.
pub async fn primer_acceso(
    State(state): State<Arc<AppState>>,
    extensions: axum::http::Extensions,
) -> Json<Value> {
    let ip: IpAddr = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip())
        .unwrap_or_else(|| IpAddr::from([127, 0, 0, 1]));
    let local = ip.is_loopback();
    let pendiente = state.primer_acceso.pendiente();

    if !local {
        return Json(json!({
            "pendiente": pendiente,
            "mostrar": false,
            "motivo": "Abra el panel en el equipo servidor para ver la contraseña inicial"
        }));
    }

    if let Some(cred) = state.primer_acceso.revelar_una_vez() {
        Json(json!({
            "pendiente": pendiente,
            "mostrar": true,
            "identificacion": cred.identificacion,
            "contrasena": cred.contrasena
        }))
    } else if state.primer_acceso.ya_mostrada() {
        Json(json!({
            "pendiente": pendiente,
            "mostrar": false,
            "motivo": "La contraseña inicial ya se mostró. Si no la guardó, reinicie el servidor para generar otra."
        }))
    } else {
        Json(json!({
            "pendiente": pendiente,
            "mostrar": false
        }))
    }
}
