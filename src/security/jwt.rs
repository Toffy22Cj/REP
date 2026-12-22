use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::UsuarioDb;
use chrono::{Local, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Claims {
    pub sub: String,
    pub user_id: i64,
    pub authorities: Vec<String>,
    pub iat: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iat_ms: Option<i64>,
    pub exp: i64,
}

#[derive(Clone)]
pub struct JwtService {
    encoding_key: EncodingKey,
    decoding_key: DecodingKey,
    algorithm: Algorithm,
    expiration_ms: u64,
}

impl JwtService {
    /// Selecciona el algoritmo HMAC-SHA según la longitud del secreto en bytes,
    /// replicando exactamente `Keys.hmacShaKeyFor` de JJWT:
    /// 32..=47 -> HS256, 48..=63 -> HS384, >=64 -> HS512.
    pub fn new(secret: &str, expiration_ms: u64) -> Self {
        let bytes = secret.as_bytes();
        let algorithm = if bytes.len() >= 64 {
            Algorithm::HS512
        } else if bytes.len() >= 48 {
            Algorithm::HS384
        } else {
            Algorithm::HS256
        };
        Self {
            encoding_key: EncodingKey::from_secret(bytes),
            decoding_key: DecodingKey::from_secret(bytes),
            algorithm,
            expiration_ms,
        }
    }

    pub fn generate_token(&self, usuario: &UsuarioDb) -> AppResult<String> {
        let now = Utc::now();
        let iat = now.timestamp();
        let iat_ms = now.timestamp_millis();
        let exp = iat + (self.expiration_ms / 1000) as i64;
        let claims = Claims {
            sub: usuario.identificacion.clone(),
            user_id: usuario.id,
            authorities: vec![usuario.rol.as_str().to_string()],
            iat,
            iat_ms: Some(iat_ms),
            exp,
        };
        encode(&Header::new(self.algorithm), &claims, &self.encoding_key).map_err(|e| {
            tracing::error!("Error firmando JWT: {e}");
            AppError::with_message(ErrorCode::ERROR_INTERNO, e.to_string())
        })
    }

    /// Valida firma y expiración aceptando únicamente la familia HMAC (HS256/HS384/HS512).
    pub fn verify_token(&self, token: &str) -> AppResult<Claims> {
        let header = jsonwebtoken::decode_header(token)
            .map_err(|_| AppError::new(ErrorCode::TOKEN_INVALIDO))?;
        let alg = match header.alg {
            Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512 => header.alg,
            _ => return Err(AppError::new(ErrorCode::TOKEN_INVALIDO)),
        };
        let mut validation = Validation::new(alg);
        validation.leeway = 0;
        validation.validate_exp = true;

        decode::<Claims>(token, &self.decoding_key, &validation)
            .map(|data| data.claims)
            .map_err(|_| AppError::new(ErrorCode::TOKEN_INVALIDO))
    }

    /// Verifica si el token fue emitido antes del último cambio de contraseña.
    /// Usa precisión de milisegundos (`iatMs`) cuando está presente, con respaldo en segundos (`iat`).
    pub fn token_anterior_al_cambio(claims: &Claims, usuario: &UsuarioDb) -> bool {
        let Some(cambio_naive) = usuario.credenciales_actualizadas_en else {
            return false;
        };
        let Some(cambio_dt) = cambio_naive.and_local_timezone(Local).earliest() else {
            return false;
        };
        if let Some(iat_ms) = claims.iat_ms {
            iat_ms < cambio_dt.timestamp_millis()
        } else {
            claims.iat < cambio_dt.timestamp()
        }
    }
}

/// Coste BCrypt por defecto alineado con `BCryptPasswordEncoder` de Spring Security (10 = 1024 rondas).
pub const DEFAULT_BCRYPT_COST: u32 = 10;

/// Hash BCrypt ejecutado fuera del pool asíncrono (`spawn_blocking`) para no bloquear
/// los hilos de Tokio durante operaciones intensivas en CPU.
pub async fn hash_password(password: String, cost: u32) -> AppResult<String> {
    let safe_cost = cost.clamp(4, 14);
    tokio::task::spawn_blocking(move || bcrypt::hash(password, safe_cost))
        .await
        .map_err(|e| AppError::with_message(ErrorCode::ERROR_INTERNO, e.to_string()))?
        .map_err(|e| AppError::with_message(ErrorCode::ERROR_INTERNO, e.to_string()))
}

/// Verificación BCrypt ejecutada en `spawn_blocking` (compatible con hashes `$2a$`/`$2b$` de Spring).
pub async fn verify_password(password: String, hash: String) -> AppResult<bool> {
    tokio::task::spawn_blocking(move || bcrypt::verify(password, &hash).unwrap_or(false))
        .await
        .map_err(|e| AppError::with_message(ErrorCode::ERROR_INTERNO, e.to_string()))
}
