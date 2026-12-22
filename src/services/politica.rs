use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::TipoPregunta;
use serde_json::Value;
use std::collections::BTreeMap;

// =========================================================================
// DocumentoIdentidadPolicy (Colombia: CC y TI)
// =========================================================================

pub const MAYORIA_EDAD: i32 = 18;
pub const CC_MIN_DIGITOS: usize = 6;
pub const CC_MAX_DIGITOS: usize = 10;
pub const TI_DIGITOS: usize = 10;

pub fn validar_documento_identidad(
    tipo: &str,
    identificacion: &str,
    edad: Option<i32>,
) -> AppResult<()> {
    let mut details = BTreeMap::new();
    details.insert(
        "tipoIdentificacion".to_string(),
        Value::String(tipo.to_string()),
    );
    details.insert(
        "identificacion".to_string(),
        Value::String(identificacion.to_string()),
    );
    details.insert(
        "longitud".to_string(),
        Value::Number((identificacion.len() as u64).into()),
    );

    if !identificacion.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::with_details(
            ErrorCode::DOCUMENTO_FORMATO_INVALIDO,
            None,
            details,
        ));
    }

    match tipo {
        "CC" => {
            if let Some(e) = edad
                && e < MAYORIA_EDAD {
                    return Err(AppError::with_details(
                        ErrorCode::DOCUMENTO_CC_MENOR_DE_EDAD,
                        Some(format!(
                            "La cédula (CC) solo es válida para mayores de 18 años; para {e} años use tarjeta de identidad (TI)"
                        )),
                        details,
                    ));
                }
            if identificacion.len() < CC_MIN_DIGITOS || identificacion.len() > CC_MAX_DIGITOS {
                return Err(AppError::with_details(
                    ErrorCode::DOCUMENTO_LONGITUD_INVALIDA,
                    Some(format!(
                        "La cédula (CC) debe tener entre {CC_MIN_DIGITOS} y {CC_MAX_DIGITOS} dígitos (tiene {})",
                        identificacion.len()
                    )),
                    details,
                ));
            }
        }
        "TI" => {
            if let Some(e) = edad
                && e >= MAYORIA_EDAD {
                    return Err(AppError::with_details(
                        ErrorCode::DOCUMENTO_TI_MAYOR_DE_EDAD,
                        Some(format!(
                            "La tarjeta de identidad (TI) solo es válida para menores de 18 años; para {e} años use cédula (CC)"
                        )),
                        details,
                    ));
                }
            if identificacion.len() != TI_DIGITOS {
                return Err(AppError::with_details(
                    ErrorCode::DOCUMENTO_LONGITUD_INVALIDA,
                    Some(format!(
                        "La tarjeta de identidad (TI) debe tener exactamente {TI_DIGITOS} dígitos (tiene {})",
                        identificacion.len()
                    )),
                    details,
                ));
            }
        }
        _ => {}
    }

    Ok(())
}

// =========================================================================
// Fortaleza de contraseñas (PerfilService)
// =========================================================================

pub const PASSWORD_MIN: usize = 8;

pub fn validar_fortaleza_contrasena(nueva: &str, identificacion: &str) -> AppResult<()> {
    let motivo = if nueva.len() < PASSWORD_MIN {
        Some(format!("Debe tener al menos {PASSWORD_MIN} caracteres"))
    } else if !nueva.chars().any(|c| c.is_alphabetic())
        || !nueva.chars().any(|c| c.is_numeric())
    {
        Some("Debe combinar letras y números".to_string())
    } else if nueva.eq_ignore_ascii_case(identificacion) {
        Some("No puede ser igual a su número de identificación".to_string())
    } else {
        None
    };

    if let Some(m) = motivo {
        let mut details = BTreeMap::new();
        details.insert("nueva".to_string(), Value::String(m.clone()));
        return Err(AppError::with_details(
            ErrorCode::CONTRASENA_DEBIL,
            Some(m),
            details,
        ));
    }
    Ok(())
}

// =========================================================================
// EscalaCalificacion (Decreto 1290 - Escala colombiana 0.0 a 5.0)
// =========================================================================

pub const NOTA_MINIMA: f32 = 0.0;
pub const NOTA_MAXIMA: f32 = 5.0;

pub fn validar_nota(nota: Option<f32>) -> AppResult<f32> {
    match nota {
        Some(n) if !n.is_nan() && (NOTA_MINIMA..=NOTA_MAXIMA).contains(&n) => Ok(n),
        _ => Err(AppError::new(ErrorCode::NOTA_FUERA_DE_ESCALA)),
    }
}

/// Redondeo a 1 decimal replicando exactamente `Math.round(valor * 10) / 10f` de Java
/// (`floor(x + 0.5)`, redondeo half-up hacia +∞).
pub fn redondear_nota(valor: Option<f64>) -> Option<f32> {
    valor.map(|v| ((v * 10.0 + 0.5).floor() / 10.0) as f32)
}

pub fn desempeno_decreto_1290(nota: Option<f32>, minima_aprobatoria: f32) -> Option<&'static str> {
    let n = nota?;
    if n >= 4.6 {
        Some("SUPERIOR")
    } else if n >= 4.0 {
        Some("ALTO")
    } else if n >= minima_aprobatoria {
        Some("BASICO")
    } else {
        Some("BAJO")
    }
}

// =========================================================================
// CorreccionService (calificación objetiva y retroalimentación)
// =========================================================================

pub fn es_opcion_correcta(es_correcta: Option<bool>) -> bool {
    matches!(es_correcta, Some(true))
}

pub fn calcular_puntuacion_pregunta(tipo: TipoPregunta, opcion_es_correcta: Option<bool>) -> f32 {
    match tipo {
        TipoPregunta::OpcionMultiple | TipoPregunta::VerdaderoFalso => {
            if es_opcion_correcta(opcion_es_correcta) {
                1.0
            } else {
                0.0
            }
        }
        TipoPregunta::RespuestaAbierta => 0.0,
    }
}

pub fn generar_retroalimentacion_correccion(
    tipo: Option<TipoPregunta>,
    respondio: bool,
    opcion_seleccionada_texto: Option<&str>,
    opcion_es_correcta: Option<bool>,
    opcion_correcta_texto: Option<&str>,
    respuesta_abierta: Option<&str>,
) -> String {
    let Some(tipo) = tipo else {
        return "Pregunta no disponible".to_string();
    };
    if !respondio {
        return "No respondió esta pregunta".to_string();
    }
    match tipo {
        TipoPregunta::OpcionMultiple | TipoPregunta::VerdaderoFalso => {
            let Some(texto_sel) = opcion_seleccionada_texto else {
                return "No seleccionó ninguna opción".to_string();
            };
            if es_opcion_correcta(opcion_es_correcta) {
                format!("¡Correcto! {texto_sel}")
            } else {
                format!(
                    "Incorrecto. La respuesta correcta era: {}",
                    opcion_correcta_texto.unwrap_or("No definida")
                )
            }
        }
        TipoPregunta::RespuestaAbierta => {
            let txt = respuesta_abierta.unwrap_or("[Vacía]");
            format!("Respuesta enviada: {txt}\n(Requiere revisión del profesor)")
        }
    }
}

pub fn validar_email_basico(correo: &str) -> bool {
    let c = correo.trim();
    if c.is_empty() || c.len() > 100 || c.contains(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = c.split_once('@') else {
        return false;
    };
    !local.is_empty() && !domain.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
}
