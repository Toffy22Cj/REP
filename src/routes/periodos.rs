use crate::error::{AppError, AppResult, ErrorCode};
use crate::extractors::{AdminUser, AppJson, AppPath, AppQuery, AuthUser};
use crate::models::PeriodoAcademico;
use crate::services::auditoria;
use crate::services::notas::{listar_todos_periodos, periodos_anio_vigente};
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_optional};
use axum::{Json, extract::State, http::StatusCode};
use chrono::{Local, NaiveDate};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub struct PeriodoQuery {
    pub anio: Option<i32>,
    #[serde(default, deserialize_with = "crate::models::de_bool_flexible")]
    pub todos: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodoDto {
    pub anio: Option<i32>,
    pub numero: Option<i32>,
    pub nombre: Option<String>,
    pub fecha_inicio: Option<NaiveDate>,
    pub fecha_fin: Option<NaiveDate>,
    pub porcentaje: Option<i32>,
}

/// `GET /api/periodos` (todos los roles autenticados)
pub async fn listar_publico(
    State(state): State<Arc<AppState>>,
    AuthUser(_): AuthUser,
    AppQuery(q): AppQuery<PeriodoQuery>,
) -> AppResult<Json<Vec<PeriodoAcademico>>> {
    listar_comun(&state, q).await
}

/// `GET /api/admin/periodos` (solo ADMIN)
pub async fn listar_admin(
    State(state): State<Arc<AppState>>,
    AdminUser(_): AdminUser,
    AppQuery(q): AppQuery<PeriodoQuery>,
) -> AppResult<Json<Vec<PeriodoAcademico>>> {
    listar_comun(&state, q).await
}

/// Cualquier método distinto de GET sobre `/api/periodos` devuelve `403 ACCESO_DENEGADO`.
pub async fn periodos_solo_lectura(AuthUser(_): AuthUser) -> AppError {
    AppError::new(ErrorCode::ACCESO_DENEGADO)
}

async fn listar_comun(
    state: &AppState,
    q: PeriodoQuery,
) -> AppResult<Json<Vec<PeriodoAcademico>>> {
    if q.todos {
        return Ok(Json(listar_todos_periodos(&state.db).await?));
    }
    if let Some(anio) = q.anio {
        let rows = db_fetch_all!(
            &state.db,
            "SELECT id, anio, numero, nombre, fecha_inicio, fecha_fin, porcentaje
             FROM periodos_academicos WHERE anio = ? ORDER BY numero ASC",
            anio
        )?;
        let list = rows
            .into_iter()
            .map(|r| PeriodoAcademico {
                id: r.get_i64("id"),
                anio: r.get_i32("anio"),
                numero: r.get_i32("numero"),
                nombre: r.get_string("nombre"),
                fecha_inicio: r.get_date("fecha_inicio"),
                fecha_fin: r.get_date("fecha_fin"),
                porcentaje: r.get_i32("porcentaje"),
            })
            .collect();
        return Ok(Json(list));
    }
    Ok(Json(
        periodos_anio_vigente(&state.db, Local::now().date_naive()).await?,
    ))
}

struct PeriodoValidado {
    anio: i32,
    numero: i32,
    nombre: String,
    fecha_inicio: NaiveDate,
    fecha_fin: NaiveDate,
    porcentaje: i32,
}

async fn validar_periodo(
    state: &AppState,
    dto: &PeriodoDto,
    excluir_id: Option<i64>,
) -> AppResult<PeriodoValidado> {
    let mut errs = BTreeMap::new();
    match dto.anio {
        Some(a) if (2000..=2100).contains(&a) => {}
        _ => {
            errs.insert("anio".into(), "Debe estar entre 2000 y 2100".into());
        }
    }
    match dto.numero {
        Some(n) if (1..=12).contains(&n) => {}
        _ => {
            errs.insert("numero".into(), "Debe estar entre 1 y 12".into());
        }
    }
    let nombre = dto.nombre.as_deref().unwrap_or("").trim().to_string();
    if nombre.is_empty() || nombre.chars().count() > 60 {
        errs.insert("nombre".into(), "Obligatorio, máximo 60 caracteres".into());
    }
    if dto.fecha_inicio.is_none() {
        errs.insert("fechaInicio".into(), "Obligatoria".into());
    }
    if dto.fecha_fin.is_none() {
        errs.insert("fechaFin".into(), "Obligatoria".into());
    }
    match dto.porcentaje {
        Some(p) if (1..=100).contains(&p) => {}
        _ => {
            errs.insert("porcentaje".into(), "Debe estar entre 1 y 100".into());
        }
    }
    if !errs.is_empty() {
        return Err(AppError::fields_error(errs));
    }

    let anio = dto.anio.unwrap();
    let numero = dto.numero.unwrap();
    let fecha_inicio = dto.fecha_inicio.unwrap();
    let fecha_fin = dto.fecha_fin.unwrap();
    let porcentaje = dto.porcentaje.unwrap();

    if fecha_inicio > fecha_fin {
        return Err(AppError::detail_kv(
            ErrorCode::PERIODO_FECHAS_INVALIDAS,
            None,
            "fechaFin",
            "Debe ser posterior a la fecha de inicio",
        ));
    }

    let otros = db_fetch_all!(
        &state.db,
        "SELECT id, numero, nombre, fecha_inicio, fecha_fin, porcentaje
         FROM periodos_academicos WHERE anio = ?",
        anio
    )?;

    let mut suma_otros = 0i32;
    for r in otros {
        let oid = r.get_i64("id");
        if excluir_id == Some(oid) {
            continue;
        }
        let onum = r.get_i32("numero");
        if onum == numero {
            return Err(AppError::detail_kv(
                ErrorCode::PERIODO_DUPLICADO,
                None,
                "numero",
                numero,
            ));
        }
        let oini = r.get_date("fecha_inicio");
        let ofin = r.get_date("fecha_fin");
        let onom = r.get_string("nombre");
        if fecha_inicio <= ofin && oini <= fecha_fin {
            return Err(AppError::with_message(
                ErrorCode::PERIODO_SOLAPADO,
                format!("Las fechas se cruzan con «{onom}» ({oini} a {ofin})"),
            ));
        }
        suma_otros += r.get_i32("porcentaje");
    }

    if suma_otros + porcentaje > 100 {
        return Err(AppError::detail_kv(
            ErrorCode::PERIODO_PORCENTAJE_EXCEDIDO,
            Some(format!(
                "Con este periodo el año suma {} %; el máximo es 100 %",
                suma_otros + porcentaje
            )),
            "porcentaje",
            format!("Disponible: {} %", (100 - suma_otros).max(0)),
        ));
    }

    Ok(PeriodoValidado {
        anio,
        numero,
        nombre,
        fecha_inicio,
        fecha_fin,
        porcentaje,
    })
}

/// `POST /api/admin/periodos`
pub async fn crear(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppJson(dto): AppJson<PeriodoDto>,
) -> AppResult<Json<PeriodoAcademico>> {
    let v = validar_periodo(&state, &dto, None).await?;
    let res = db_execute!(
        &state.db,
        "INSERT INTO periodos_academicos (anio, numero, nombre, fecha_inicio, fecha_fin, porcentaje)
         VALUES (?, ?, ?, ?, ?, ?)",
        v.anio,
        v.numero,
        v.nombre.as_str(),
        v.fecha_inicio,
        v.fecha_fin,
        v.porcentaje
    )?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "CREAR_PERIODO",
        &format!("{} · {}", v.anio, v.nombre),
    )
    .await;
    Ok(Json(PeriodoAcademico {
        id: res.last_insert_id,
        anio: v.anio,
        numero: v.numero,
        nombre: v.nombre,
        fecha_inicio: v.fecha_inicio,
        fecha_fin: v.fecha_fin,
        porcentaje: v.porcentaje,
    }))
}

/// `PUT /api/admin/periodos/{id}`
pub async fn actualizar(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
    AppJson(dto): AppJson<PeriodoDto>,
) -> AppResult<Json<PeriodoAcademico>> {
    if db_fetch_optional!(
        &state.db,
        "SELECT id FROM periodos_academicos WHERE id = ?",
        id
    )?
    .is_none()
    {
        return Err(AppError::not_found_id(ErrorCode::PERIODO_NO_ENCONTRADO, id));
    }
    let v = validar_periodo(&state, &dto, Some(id)).await?;
    db_execute!(
        &state.db,
        "UPDATE periodos_academicos
         SET anio = ?, numero = ?, nombre = ?, fecha_inicio = ?, fecha_fin = ?, porcentaje = ?
         WHERE id = ?",
        v.anio,
        v.numero,
        v.nombre.as_str(),
        v.fecha_inicio,
        v.fecha_fin,
        v.porcentaje,
        id
    )?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ACTUALIZAR_PERIODO",
        &format!("{} · {}", v.anio, v.nombre),
    )
    .await;
    Ok(Json(PeriodoAcademico {
        id,
        anio: v.anio,
        numero: v.numero,
        nombre: v.nombre,
        fecha_inicio: v.fecha_inicio,
        fecha_fin: v.fecha_fin,
        porcentaje: v.porcentaje,
    }))
}

/// `DELETE /api/admin/periodos/{id}` -> `204 No Content`
pub async fn eliminar(
    State(state): State<Arc<AppState>>,
    AdminUser(admin): AdminUser,
    AppPath(id): AppPath<i64>,
) -> AppResult<StatusCode> {
    let row = db_fetch_optional!(
        &state.db,
        "SELECT anio, nombre FROM periodos_academicos WHERE id = ?",
        id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::PERIODO_NO_ENCONTRADO, id))?;
    db_execute!(&state.db, "DELETE FROM periodos_academicos WHERE id = ?", id)?;
    auditoria::registrar(
        &state.db,
        &admin.identificacion,
        "ELIMINAR_PERIODO",
        &format!("{} · {}", row.get_i32("anio"), row.get_string("nombre")),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}
