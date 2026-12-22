use crate::error::{AppError, AppResult, ErrorCode};
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// 24 extensiones permitidas y sus tipos MIME exactos (compatibilidad 1:1 con Java).
pub fn mime_for_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "pdf" => Some("application/pdf"),
        "txt" => Some("text/plain"),
        "csv" => Some("text/csv"),
        "doc" => Some("application/msword"),
        "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "xls" => Some("application/vnd.ms-excel"),
        "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "ppt" => Some("application/vnd.ms-powerpoint"),
        "pptx" => Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
        "odt" => Some("application/vnd.oasis.opendocument.text"),
        "ods" => Some("application/vnd.oasis.opendocument.spreadsheet"),
        "odp" => Some("application/vnd.oasis.opendocument.presentation"),
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "ogg" => Some("audio/ogg"),
        "mp4" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "zip" => Some("application/zip"),
        _ => None,
    }
}

pub const EXTENSIONES_PERMITIDAS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "pdf", "txt", "csv", "doc", "docx", "xls", "xlsx",
    "ppt", "pptx", "odt", "ods", "odp", "mp3", "wav", "ogg", "mp4", "webm", "zip",
];

/// Tipos previsualizables en línea. `image/svg+xml` queda excluido intencionalmente
/// para evitar XSS almacenado (se descarga siempre como `attachment`).
pub fn es_previsualizable(mime: &str) -> bool {
    matches!(
        mime,
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "application/pdf"
            | "text/plain"
            | "audio/mpeg"
            | "audio/wav"
            | "audio/ogg"
            | "video/mp4"
            | "video/webm"
    )
}

#[derive(Debug, Clone)]
pub struct ArchivoGuardado {
    pub ruta_relativa: String,
    pub nombre_original: String,
    pub tipo_contenido: String,
    pub tamano_bytes: i64,
}

#[derive(Debug, Clone)]
pub struct AlmacenamientoArchivos {
    raiz: PathBuf,
    max_file_size: usize,
}

impl AlmacenamientoArchivos {
    pub fn new(raiz: PathBuf, max_file_size: usize) -> Self {
        let _ = std::fs::create_dir_all(&raiz);
        let canonical = std::fs::canonicalize(&raiz).unwrap_or(raiz);
        Self {
            raiz: canonical,
            max_file_size,
        }
    }

    pub fn raiz(&self) -> &Path {
        &self.raiz
    }

    pub fn max_file_size(&self) -> usize {
        self.max_file_size
    }

    pub fn nombre_seguro(original: Option<&str>) -> String {
        let raw = original.unwrap_or("archivo");
        let normalized = raw.replace('\\', "/");
        let base = normalized.rsplit('/').next().unwrap_or("archivo");
        let cleaned: String = base
            .chars()
            .map(|c| {
                if c == '\r' || c == '\n' || c == '"' {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            "archivo".to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn extraer_extension(nombre: &str) -> String {
        match nombre.rsplit_once('.') {
            Some((_, ext)) if !ext.is_empty() => ext.to_ascii_lowercase(),
            _ => String::new(),
        }
    }

    pub async fn guardar(
        &self,
        categoria: &str,
        nombre_original: Option<&str>,
        contenido: &[u8],
    ) -> AppResult<ArchivoGuardado> {
        if contenido.is_empty() {
            return Err(AppError::new(ErrorCode::ARCHIVO_VACIO));
        }
        if contenido.len() > self.max_file_size {
            return Err(AppError::new(ErrorCode::ARCHIVO_DEMASIADO_GRANDE));
        }

        let nombre_seguro = Self::nombre_seguro(nombre_original);
        let ext = Self::extraer_extension(&nombre_seguro);
        let Some(mime) = mime_for_extension(&ext) else {
            let mut details = BTreeMap::new();
            details.insert("extension".to_string(), Value::String(ext));
            details.insert(
                "permitidas".to_string(),
                Value::String(EXTENSIONES_PERMITIDAS.join(", ")),
            );
            return Err(AppError::with_details(
                ErrorCode::ARCHIVO_TIPO_NO_PERMITIDO,
                None,
                details,
            ));
        };

        let dir_cat = self.raiz.join(categoria);
        tokio::fs::create_dir_all(&dir_cat).await.map_err(|e| {
            AppError::with_message(ErrorCode::ARCHIVO_NO_GUARDADO, format!("mkdir: {e}"))
        })?;

        let filename = format!("{}.{ext}", Uuid::new_v4());
        let ruta_relativa = format!("{categoria}/{filename}");
        let destino = dir_cat.join(&filename);

        tokio::fs::write(&destino, contenido).await.map_err(|e| {
            AppError::with_message(ErrorCode::ARCHIVO_NO_GUARDADO, format!("write: {e}"))
        })?;

        Ok(ArchivoGuardado {
            ruta_relativa,
            nombre_original: nombre_seguro,
            tipo_contenido: mime.to_string(),
            tamano_bytes: contenido.len() as i64,
        })
    }

    /// Resuelve la ruta verificando estrictamente contra path traversal (`..`).
    pub fn resolver(&self, ruta: &str) -> AppResult<PathBuf> {
        let p = Path::new(ruta);
        if p.is_absolute() {
            return Ok(p.to_path_buf());
        }
        let joined = self.raiz.join(p);
        let normalized = normalize_lexically(&joined);
        if !normalized.starts_with(&self.raiz) {
            return Err(AppError::with_message(
                ErrorCode::VALIDACION_FALLIDA,
                "Ruta de archivo fuera del directorio permitido",
            ));
        }
        Ok(normalized)
    }

    pub async fn eliminar(&self, ruta: Option<&str>) {
        let Some(r) = ruta.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        if let Ok(path) = self.resolver(r) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }

    /// Sirve el archivo con soporte ETag / `If-None-Match` (304 Not Modified),
    /// `X-Content-Type-Options: nosniff` y `Content-Disposition` seguro.
    pub async fn descargar(
        &self,
        ruta: Option<&str>,
        nombre_descarga: Option<&str>,
        tipo_contenido: Option<&str>,
        req_headers: &HeaderMap,
    ) -> AppResult<Response> {
        let ruta = ruta
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| AppError::new(ErrorCode::ARCHIVO_NO_ENCONTRADO))?;
        let path = self.resolver(ruta)?;
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|_| AppError::new(ErrorCode::ARCHIVO_NO_ENCONTRADO))?;
        if !meta.is_file() {
            return Err(AppError::new(ErrorCode::ARCHIVO_NO_ENCONTRADO));
        }

        let etag = format!("\"{:x}-{}\"", java_string_hash(ruta), meta.len());
        if let Some(inm) = req_headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            && inm.trim() == etag {
                let mut resp = StatusCode::NOT_MODIFIED.into_response();
                let h = resp.headers_mut();
                if let Ok(v) = HeaderValue::from_str(&etag) {
                    h.insert(header::ETAG, v);
                }
                h.insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("no-cache, private"),
                );
                return Ok(resp);
            }

        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|_| AppError::new(ErrorCode::ARCHIVO_NO_ENCONTRADO))?;

        let nombre = Self::nombre_seguro(
            nombre_descarga.or_else(|| path.file_name().and_then(|n| n.to_str())),
        );
        let mime = tipo_contenido
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .or_else(|| mime_for_extension(&Self::extraer_extension(&nombre)).map(String::from))
            .unwrap_or_else(|| "application/octet-stream".to_string());

        let disp_type = if es_previsualizable(&mime) {
            "inline"
        } else {
            "attachment"
        };
        let encoded_name = utf8_percent_encode(&nombre, NON_ALPHANUMERIC).to_string();
        let content_disp = format!("{disp_type}; filename=\"{nombre}\"; filename*=UTF-8''{encoded_name}");

        let mut resp = Response::new(Body::from(bytes));
        *resp.status_mut() = StatusCode::OK;
        let h = resp.headers_mut();
        if let Ok(v) = HeaderValue::from_str(&etag) {
            h.insert(header::ETAG, v);
        }
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache, private"),
        );
        if let Ok(v) = HeaderValue::from_str(&mime) {
            h.insert(header::CONTENT_TYPE, v);
        }
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        if let Ok(v) = HeaderValue::from_str(&content_disp) {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
        Ok(resp)
    }
}

fn normalize_lexically(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn java_string_hash(s: &str) -> i32 {
    let mut h: i32 = 0;
    for ch in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(ch as i32);
    }
    h
}
