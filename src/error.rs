use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::Utc;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

/// Catálogo completo de códigos de error de la API REP (compatibilidad 1:1 con Java).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[allow(non_camel_case_types)]
pub enum ErrorCode {
    // Generales
    VALIDACION_FALLIDA,
    CAMPOS_INVALIDOS,
    JSON_MALFORMADO,
    PARAMETRO_FALTANTE,
    PARAMETRO_INVALIDO,
    RECURSO_NO_ENCONTRADO,
    RUTA_NO_ENCONTRADA,
    METODO_NO_PERMITIDO,
    CONFLICTO_DATOS,
    OPERACION_NO_PERMITIDA,
    LIMITE_EXCEDIDO,
    ARCHIVO_DEMASIADO_GRANDE,
    DEMASIADAS_SOLICITUDES,
    MANTENIMIENTO_EN_CURSO,
    ERROR_INTERNO,

    // Autenticación / autorización
    NO_AUTENTICADO,
    TOKEN_INVALIDO,
    CREDENCIALES_INVALIDAS,
    CUENTA_INACTIVA,
    ACCESO_DENEGADO,
    REGISTRO_ROL_NO_PERMITIDO,

    // Usuarios
    USUARIO_NO_ENCONTRADO,
    CONTRASENA_ACTUAL_INCORRECTA,
    CONTRASENA_DEBIL,
    CAMBIO_CONTRASENA_OBLIGATORIO,
    CONTRASENA_REPETIDA,
    USUARIO_IDENTIFICACION_DUPLICADA,
    USUARIO_CORREO_DUPLICADO,
    USUARIO_CAMBIO_ROL_NO_PERMITIDO,
    USUARIO_AUTOGESTION_NO_PERMITIDA,
    DOCUMENTO_CC_MENOR_DE_EDAD,
    DOCUMENTO_TI_MAYOR_DE_EDAD,
    DOCUMENTO_LONGITUD_INVALIDA,
    DOCUMENTO_FORMATO_INVALIDO,
    ESTUDIANTE_NO_ENCONTRADO,
    ESTUDIANTE_SIN_CURSO,
    ESTUDIANTE_SIN_EDAD,
    ESTUDIANTE_YA_EN_CURSO,
    PROFESOR_NO_ENCONTRADO,
    PROFESOR_CON_ASIGNACIONES,
    PROFESOR_ESTADO_INVALIDO,

    // Académico
    CURSO_NO_ENCONTRADO,
    CURSO_DUPLICADO,
    CURSO_CON_ESTUDIANTES,
    CURSO_CON_ASIGNACIONES,
    MATERIA_NO_ENCONTRADA,
    MATERIA_DUPLICADA,
    MATERIA_CON_ASIGNACIONES,
    ASIGNACION_NO_ENCONTRADA,
    ASIGNACION_DUPLICADA,
    HORARIO_BLOQUE_NO_ENCONTRADO,
    HORARIO_HORAS_INVALIDAS,
    HORARIO_CRUCE_CURSO,
    HORARIO_CRUCE_PROFESOR,
    PERIODO_NO_ENCONTRADO,
    PERIODO_FECHAS_INVALIDAS,
    PERIODO_SOLAPADO,
    PERIODO_DUPLICADO,
    PERIODO_PORCENTAJE_EXCEDIDO,

    // Actividades, evaluación y red
    ACTIVIDAD_NO_ENCONTRADA,
    ACTIVIDAD_NO_DISPONIBLE,
    PREGUNTA_NO_ENCONTRADA,
    OPCION_NO_PERTENECE_A_PREGUNTA,
    RESPUESTA_NO_ENCONTRADA,
    NOTA_FUERA_DE_ESCALA,
    FORMATO_EXPORTACION_NO_SOPORTADO,
    REPORTE_NO_GENERADO,
    HOTSPOT_NO_SOPORTADO,
    HOTSPOT_FALLO,
    PREGUNTA_OPCIONES_INVALIDAS,

    // Archivos y material de estudio
    ARCHIVO_VACIO,
    ARCHIVO_TIPO_NO_PERMITIDO,
    ARCHIVO_NO_ENCONTRADO,
    ARCHIVO_NO_GUARDADO,
    MATERIAL_NO_ENCONTRADO,
}

impl ErrorCode {
    pub const fn status(self) -> StatusCode {
        use ErrorCode::*;
        match self {
            VALIDACION_FALLIDA
            | CAMPOS_INVALIDOS
            | JSON_MALFORMADO
            | PARAMETRO_FALTANTE
            | PARAMETRO_INVALIDO
            | LIMITE_EXCEDIDO
            | CONTRASENA_ACTUAL_INCORRECTA
            | CONTRASENA_DEBIL
            | CONTRASENA_REPETIDA
            | DOCUMENTO_CC_MENOR_DE_EDAD
            | DOCUMENTO_TI_MAYOR_DE_EDAD
            | DOCUMENTO_LONGITUD_INVALIDA
            | DOCUMENTO_FORMATO_INVALIDO
            | ESTUDIANTE_SIN_CURSO
            | ESTUDIANTE_SIN_EDAD
            | PROFESOR_ESTADO_INVALIDO
            | HORARIO_HORAS_INVALIDAS
            | PERIODO_FECHAS_INVALIDAS
            | PERIODO_PORCENTAJE_EXCEDIDO
            | NOTA_FUERA_DE_ESCALA
            | FORMATO_EXPORTACION_NO_SOPORTADO
            | PREGUNTA_OPCIONES_INVALIDAS
            | ARCHIVO_VACIO
            | ARCHIVO_TIPO_NO_PERMITIDO => StatusCode::BAD_REQUEST,

            NO_AUTENTICADO | TOKEN_INVALIDO | CREDENCIALES_INVALIDAS => StatusCode::UNAUTHORIZED,

            CUENTA_INACTIVA
            | ACCESO_DENEGADO
            | REGISTRO_ROL_NO_PERMITIDO
            | CAMBIO_CONTRASENA_OBLIGATORIO
            | OPCION_NO_PERTENECE_A_PREGUNTA => StatusCode::FORBIDDEN,

            RECURSO_NO_ENCONTRADO
            | RUTA_NO_ENCONTRADA
            | USUARIO_NO_ENCONTRADO
            | ESTUDIANTE_NO_ENCONTRADO
            | PROFESOR_NO_ENCONTRADO
            | CURSO_NO_ENCONTRADO
            | MATERIA_NO_ENCONTRADA
            | ASIGNACION_NO_ENCONTRADA
            | HORARIO_BLOQUE_NO_ENCONTRADO
            | PERIODO_NO_ENCONTRADO
            | ACTIVIDAD_NO_ENCONTRADA
            | PREGUNTA_NO_ENCONTRADA
            | RESPUESTA_NO_ENCONTRADA
            | ARCHIVO_NO_ENCONTRADO
            | MATERIAL_NO_ENCONTRADO => StatusCode::NOT_FOUND,

            METODO_NO_PERMITIDO => StatusCode::METHOD_NOT_ALLOWED,

            CONFLICTO_DATOS
            | OPERACION_NO_PERMITIDA
            | USUARIO_IDENTIFICACION_DUPLICADA
            | USUARIO_CORREO_DUPLICADO
            | USUARIO_CAMBIO_ROL_NO_PERMITIDO
            | USUARIO_AUTOGESTION_NO_PERMITIDA
            | ESTUDIANTE_YA_EN_CURSO
            | PROFESOR_CON_ASIGNACIONES
            | CURSO_DUPLICADO
            | CURSO_CON_ESTUDIANTES
            | CURSO_CON_ASIGNACIONES
            | MATERIA_DUPLICADA
            | MATERIA_CON_ASIGNACIONES
            | ASIGNACION_DUPLICADA
            | HORARIO_CRUCE_CURSO
            | HORARIO_CRUCE_PROFESOR
            | PERIODO_SOLAPADO
            | PERIODO_DUPLICADO
            | ACTIVIDAD_NO_DISPONIBLE
            | HOTSPOT_NO_SOPORTADO => StatusCode::CONFLICT,

            ARCHIVO_DEMASIADO_GRANDE => StatusCode::PAYLOAD_TOO_LARGE,
            DEMASIADAS_SOLICITUDES => StatusCode::TOO_MANY_REQUESTS,
            MANTENIMIENTO_EN_CURSO => StatusCode::SERVICE_UNAVAILABLE,
            HOTSPOT_FALLO => StatusCode::BAD_GATEWAY,
            ERROR_INTERNO | REPORTE_NO_GENERADO | ARCHIVO_NO_GUARDADO => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }

    pub const fn default_message(self) -> &'static str {
        use ErrorCode::*;
        match self {
            VALIDACION_FALLIDA => "Los datos enviados no son válidos",
            CAMPOS_INVALIDOS => "Uno o más campos no son válidos",
            JSON_MALFORMADO => {
                "El cuerpo de la petición no es un JSON válido o tiene valores no admitidos"
            }
            PARAMETRO_FALTANTE => "Falta un parámetro obligatorio",
            PARAMETRO_INVALIDO => "Un parámetro tiene un formato no válido",
            RECURSO_NO_ENCONTRADO => "El recurso solicitado no existe",
            RUTA_NO_ENCONTRADA => "La ruta solicitada no existe",
            MANTENIMIENTO_EN_CURSO => {
                "El sistema está en mantenimiento programado. Intente nuevamente en unos momentos"
            }
            METODO_NO_PERMITIDO => "Método HTTP no permitido para esta ruta",
            CONFLICTO_DATOS => "La operación entra en conflicto con datos existentes",
            OPERACION_NO_PERMITIDA => "La operación no está permitida en el estado actual",
            LIMITE_EXCEDIDO => "Se ha superado un límite permitido",
            ARCHIVO_DEMASIADO_GRANDE => "El archivo excede el tamaño máximo permitido",
            DEMASIADAS_SOLICITUDES => "Demasiadas solicitudes. Intente más tarde",
            ERROR_INTERNO => "Se produjo un error interno. Contacte a soporte con el traceId",

            NO_AUTENTICADO => "Debe iniciar sesión para acceder a este recurso",
            TOKEN_INVALIDO => "La sesión no es válida o ha expirado",
            CREDENCIALES_INVALIDAS => "Identificación o contraseña incorrectas",
            CUENTA_INACTIVA => "La cuenta está inactiva. Contacte al administrador",
            ACCESO_DENEGADO => "No tiene permisos para realizar esta acción",
            REGISTRO_ROL_NO_PERMITIDO => "El registro público solo permite cuentas de estudiante",

            USUARIO_NO_ENCONTRADO => "El usuario no existe",
            CONTRASENA_ACTUAL_INCORRECTA => "La contraseña actual no es correcta",
            CONTRASENA_DEBIL => "La nueva contraseña no cumple los requisitos de seguridad",
            CAMBIO_CONTRASENA_OBLIGATORIO => {
                "Debe cambiar la contraseña provisional antes de continuar"
            }
            CONTRASENA_REPETIDA => "La nueva contraseña debe ser distinta de la actual",
            USUARIO_IDENTIFICACION_DUPLICADA => "Ya existe un usuario con esa identificación",
            USUARIO_CORREO_DUPLICADO => "Ya existe un usuario con ese correo",
            USUARIO_CAMBIO_ROL_NO_PERMITIDO => {
                "No se puede cambiar el rol de profesores o estudiantes"
            }
            USUARIO_AUTOGESTION_NO_PERMITIDA => {
                "Un administrador no puede desactivar ni eliminar su propia cuenta"
            }
            DOCUMENTO_CC_MENOR_DE_EDAD => {
                "La cédula de ciudadanía (CC) solo es válida para mayores de 18 años"
            }
            DOCUMENTO_TI_MAYOR_DE_EDAD => {
                "La tarjeta de identidad (TI) solo es válida para menores de 18 años"
            }
            DOCUMENTO_LONGITUD_INVALIDA => {
                "La identificación no tiene la longitud válida para su tipo de documento"
            }
            DOCUMENTO_FORMATO_INVALIDO => "La identificación solo puede contener dígitos",
            ESTUDIANTE_NO_ENCONTRADO => "El estudiante no existe",
            ESTUDIANTE_SIN_CURSO => "El curso es obligatorio para estudiantes",
            ESTUDIANTE_SIN_EDAD => "La edad es obligatoria para estudiantes",
            ESTUDIANTE_YA_EN_CURSO => "El estudiante ya pertenece a ese curso",
            PROFESOR_NO_ENCONTRADO => "El profesor no existe",
            PROFESOR_CON_ASIGNACIONES => "No se puede eliminar un profesor con materias asignadas",
            PROFESOR_ESTADO_INVALIDO => {
                "Estado de profesor no válido. Use 'activo' o 'retirado'"
            }

            CURSO_NO_ENCONTRADO => "El curso no existe",
            CURSO_DUPLICADO => "Ya existe un curso con ese grado y grupo",
            CURSO_CON_ESTUDIANTES => "No se puede eliminar un curso con estudiantes",
            CURSO_CON_ASIGNACIONES => "No se puede eliminar un curso con materias asignadas",
            MATERIA_NO_ENCONTRADA => "La materia no existe",
            MATERIA_DUPLICADA => "Ya existe una materia con ese nombre",
            MATERIA_CON_ASIGNACIONES => "No se puede eliminar una materia asignada a profesores",
            ASIGNACION_NO_ENCONTRADA => "La asignación no existe",
            ASIGNACION_DUPLICADA => "Esa asignación profesor-materia-curso ya existe",
            HORARIO_BLOQUE_NO_ENCONTRADO => "El bloque del horario no existe",
            HORARIO_HORAS_INVALIDAS => "La hora de inicio debe ser anterior a la de fin",
            HORARIO_CRUCE_CURSO => "El curso ya tiene otra clase en esa franja",
            HORARIO_CRUCE_PROFESOR => "El profesor ya tiene otra clase en esa franja",
            PERIODO_NO_ENCONTRADO => "El periodo académico no existe",
            PERIODO_FECHAS_INVALIDAS => {
                "La fecha de inicio del periodo debe ser anterior a la de fin"
            }
            PERIODO_SOLAPADO => "Las fechas se cruzan con otro periodo del mismo año",
            PERIODO_DUPLICADO => "Ya existe un periodo con ese número en el año",
            PERIODO_PORCENTAJE_EXCEDIDO => {
                "La suma de porcentajes del año no puede superar 100 %"
            }

            ACTIVIDAD_NO_ENCONTRADA => "La actividad no existe",
            ACTIVIDAD_NO_DISPONIBLE => "La actividad no está disponible para este estudiante",
            PREGUNTA_NO_ENCONTRADA => "La pregunta no existe",
            OPCION_NO_PERTENECE_A_PREGUNTA => "La opción no pertenece a esta pregunta",
            RESPUESTA_NO_ENCONTRADA => "La entrega no existe",
            NOTA_FUERA_DE_ESCALA => "La nota debe estar entre 0.0 y 5.0",
            FORMATO_EXPORTACION_NO_SOPORTADO => "Formato de exportación no soportado",
            REPORTE_NO_GENERADO => "No se pudo generar el reporte",
            HOTSPOT_NO_SOPORTADO => {
                "Este sistema no permite crear la red Wi-Fi desde REP; créela desde la configuración del sistema"
            }
            HOTSPOT_FALLO => "El sistema no pudo crear o detener la red Wi-Fi",
            PREGUNTA_OPCIONES_INVALIDAS => "Las opciones de la pregunta no son válidas",

            ARCHIVO_VACIO => "No se recibió ningún archivo o está vacío",
            ARCHIVO_TIPO_NO_PERMITIDO => "Tipo de archivo no permitido",
            ARCHIVO_NO_ENCONTRADO => "El archivo no existe",
            ARCHIVO_NO_GUARDADO => "No se pudo guardar el archivo",
            MATERIAL_NO_ENCONTRADO => "El material de estudio no existe",
        }
    }
}

/// Contrato JSON de error (`@JsonInclude(NON_EMPTY)`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub timestamp: String,
    pub status: u16,
    pub error: String,
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<BTreeMap<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
}

impl ApiError {
    pub fn new(
        code: ErrorCode,
        message: Option<String>,
        path: Option<String>,
        details: Option<BTreeMap<String, Value>>,
        trace_id: Option<String>,
    ) -> Self {
        let status = code.status();
        let is_5xx = status.is_server_error();
        let final_message = if is_5xx {
            code.default_message().to_string()
        } else {
            message
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| code.default_message().to_string())
        };
        let final_details = if is_5xx {
            None
        } else {
            details.filter(|m| !m.is_empty())
        };
        let final_trace = if is_5xx {
            Some(trace_id.unwrap_or_else(|| Uuid::new_v4().to_string()))
        } else {
            trace_id.filter(|t| !t.is_empty())
        };
        Self {
            timestamp: Utc::now().to_rfc3339(),
            status: status.as_u16(),
            error: status.canonical_reason().unwrap_or("Error").to_string(),
            code,
            message: final_message,
            path: path.filter(|p| !p.is_empty()),
            details: final_details,
            trace_id: final_trace,
        }
    }
}

/// Tipo de error de aplicación en Rust con propagación ergonómica (`?`).
#[derive(Debug)]
pub struct AppError {
    pub code: ErrorCode,
    pub message: Option<String>,
    pub details: Option<BTreeMap<String, Value>>,
    pub path: Option<String>,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            message: None,
            details: None,
            path: None,
        }
    }

    pub fn with_message(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: Some(message.into()),
            details: None,
            path: None,
        }
    }

    pub fn with_details(
        code: ErrorCode,
        message: Option<String>,
        details: BTreeMap<String, Value>,
    ) -> Self {
        Self {
            code,
            message,
            details: Some(details),
            path: None,
        }
    }

    pub fn not_found_id(code: ErrorCode, id: impl std::fmt::Display) -> Self {
        let mut details = BTreeMap::new();
        details.insert("id".to_string(), Value::String(id.to_string()));
        Self {
            code,
            message: Some(format!("{} (id {})", code.default_message(), id)),
            details: Some(details),
            path: None,
        }
    }

    pub fn field_error(field: impl Into<String>, msg: impl Into<String>) -> Self {
        let field = field.into();
        let msg = msg.into();
        let mut details = BTreeMap::new();
        let summary = format!("{field}: {msg}");
        details.insert(field, Value::String(msg));
        Self {
            code: ErrorCode::CAMPOS_INVALIDOS,
            message: Some(summary),
            details: Some(details),
            path: None,
        }
    }

    pub fn fields_error(fields: BTreeMap<String, String>) -> Self {
        let summary = fields
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("; ");
        let details = fields
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        Self {
            code: ErrorCode::CAMPOS_INVALIDOS,
            message: if summary.is_empty() {
                None
            } else {
                Some(summary)
            },
            details: Some(details),
            path: None,
        }
    }

    pub fn detail_kv(
        code: ErrorCode,
        message: Option<String>,
        key: impl Into<String>,
        val: impl Into<Value>,
    ) -> Self {
        let mut details = BTreeMap::new();
        details.insert(key.into(), val.into());
        Self {
            code,
            message,
            details: Some(details),
            path: None,
        }
    }

    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    pub fn into_response_with_path(self, path: &str) -> Response {
        let status = self.code.status();
        let trace_id = if status.is_server_error() {
            let tid = Uuid::new_v4().to_string();
            tracing::error!(
                trace_id = %tid,
                code = ?self.code,
                detail = ?self.message,
                path = %path,
                "Error interno en petición"
            );
            Some(tid)
        } else {
            None
        };
        let body = ApiError::new(
            self.code,
            self.message,
            Some(self.path.unwrap_or_else(|| path.to_string())),
            self.details,
            trace_id,
        );
        (status, Json(body)).into_response()
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let path = self.path.clone().unwrap_or_default();
        self.into_response_with_path(&path)
    }
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        match &err {
            sqlx::Error::RowNotFound => AppError::new(ErrorCode::RECURSO_NO_ENCONTRADO),
            sqlx::Error::Database(db_err) => {
                // Constraint / unique / FK violation -> 409 CONFLICTO_DATOS (nunca filtrar SQL)
                if db_err.is_unique_violation()
                    || db_err.is_foreign_key_violation()
                    || db_err.is_check_violation()
                {
                    tracing::warn!("Conflicto de integridad en BD: {}", db_err.message());
                    AppError::new(ErrorCode::CONFLICTO_DATOS)
                } else {
                    tracing::error!("Error de base de datos: {}", db_err.message());
                    AppError::with_message(ErrorCode::ERROR_INTERNO, db_err.message().to_string())
                }
            }
            _ => {
                tracing::error!("Error de sqlx: {err}");
                AppError::with_message(ErrorCode::ERROR_INTERNO, err.to_string())
            }
        }
    }
}
