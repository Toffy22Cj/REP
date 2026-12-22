use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Deserializer, Serialize};

/// Deserializador flexible para aceptar números JSON o strings numéricos
/// (el panel web envía `edad` y `cursoId` como strings desde inputs HTML).
pub fn de_opt_i32_from_str_or_num<'de, D>(deserializer: D) -> Result<Option<i32>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumOrStr {
        Num(i32),
        Str(String),
    }
    match Option::<NumOrStr>::deserialize(deserializer)? {
        None => Ok(None),
        Some(NumOrStr::Num(n)) => Ok(Some(n)),
        Some(NumOrStr::Str(s)) => {
            let s = s.trim();
            if s.is_empty() {
                Ok(None)
            } else {
                s.parse::<i32>().map(Some).map_err(serde::de::Error::custom)
            }
        }
    }
}

pub fn de_opt_i64_from_str_or_num<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumOrStr {
        Num(i64),
        Str(String),
    }
    match Option::<NumOrStr>::deserialize(deserializer)? {
        None => Ok(None),
        Some(NumOrStr::Num(n)) => Ok(Some(n)),
        Some(NumOrStr::Str(s)) => {
            let s = s.trim();
            if s.is_empty() {
                Ok(None)
            } else {
                s.parse::<i64>().map(Some).map_err(serde::de::Error::custom)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rol {
    ADMIN,
    PROFESOR,
    ESTUDIANTE,
}

impl Rol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Rol::ADMIN => "ADMIN",
            Rol::PROFESOR => "PROFESOR",
            Rol::ESTUDIANTE => "ESTUDIANTE",
        }
    }

    pub fn from_str_exact(s: &str) -> Option<Self> {
        match s {
            "ADMIN" => Some(Rol::ADMIN),
            "PROFESOR" => Some(Rol::PROFESOR),
            "ESTUDIANTE" => Some(Rol::ESTUDIANTE),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TipoIdentificacion {
    CC,
    TI,
}

impl TipoIdentificacion {
    pub const fn as_str(self) -> &'static str {
        match self {
            TipoIdentificacion::CC => "CC",
            TipoIdentificacion::TI => "TI",
        }
    }

    pub fn from_str_exact(s: &str) -> Option<Self> {
        match s {
            "CC" => Some(TipoIdentificacion::CC),
            "TI" => Some(TipoIdentificacion::TI),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sexo {
    MASCULINO,
    FEMENINO,
    OTRO,
}

impl Sexo {
    pub const fn as_str(self) -> &'static str {
        match self {
            Sexo::MASCULINO => "MASCULINO",
            Sexo::FEMENINO => "FEMENINO",
            Sexo::OTRO => "OTRO",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s {
            "MASCULINO" => Some(Sexo::MASCULINO),
            "FEMENINO" => Some(Sexo::FEMENINO),
            "OTRO" => Some(Sexo::OTRO),
            _ => None,
        }
    }
}

/// `TipoActividad` serializa en minúsculas (`"examen"`, `"quiz"`, `"taller"`) en ActividadDTO
/// pero se deserializa de forma insensible a mayúsculas/minúsculas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TipoActividad {
    Examen,
    Quiz,
    Taller,
}

impl TipoActividad {
    pub const fn as_lower(self) -> &'static str {
        match self {
            TipoActividad::Examen => "examen",
            TipoActividad::Quiz => "quiz",
            TipoActividad::Taller => "taller",
        }
    }

    pub const fn as_upper(self) -> &'static str {
        match self {
            TipoActividad::Examen => "EXAMEN",
            TipoActividad::Quiz => "QUIZ",
            TipoActividad::Taller => "TALLER",
        }
    }

    pub fn parse_ci(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "examen" => Some(TipoActividad::Examen),
            "quiz" => Some(TipoActividad::Quiz),
            "taller" => Some(TipoActividad::Taller),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for TipoActividad {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        TipoActividad::parse_ci(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("Tipo de actividad no válido: {s}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TipoPregunta {
    OpcionMultiple,
    VerdaderoFalso,
    RespuestaAbierta,
}

impl TipoPregunta {
    pub const fn as_str(self) -> &'static str {
        match self {
            TipoPregunta::OpcionMultiple => "OPCION_MULTIPLE",
            TipoPregunta::VerdaderoFalso => "VERDADERO_FALSO",
            TipoPregunta::RespuestaAbierta => "RESPUESTA_ABIERTA",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "OPCION_MULTIPLE" => Some(TipoPregunta::OpcionMultiple),
            "VERDADERO_FALSO" => Some(TipoPregunta::VerdaderoFalso),
            "RESPUESTA_ABIERTA" => Some(TipoPregunta::RespuestaAbierta),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EstadoEstudiante {
    Activo,
    Retirado,
    Graduado,
    Suspendido,
}

impl EstadoEstudiante {
    pub const fn as_str(self) -> &'static str {
        match self {
            EstadoEstudiante::Activo => "activo",
            EstadoEstudiante::Retirado => "retirado",
            EstadoEstudiante::Graduado => "graduado",
            EstadoEstudiante::Suspendido => "suspendido",
        }
    }

    pub fn parse_exact(s: &str) -> Option<Self> {
        match s {
            "activo" => Some(EstadoEstudiante::Activo),
            "retirado" => Some(EstadoEstudiante::Retirado),
            "graduado" => Some(EstadoEstudiante::Graduado),
            "suspendido" => Some(EstadoEstudiante::Suspendido),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EstadoProfesor {
    Activo,
    Retirado,
}

impl EstadoProfesor {
    pub const fn as_str(self) -> &'static str {
        match self {
            EstadoProfesor::Activo => "activo",
            EstadoProfesor::Retirado => "retirado",
        }
    }

    pub fn parse_ci(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "activo" => Some(EstadoProfesor::Activo),
            "retirado" => Some(EstadoProfesor::Retirado),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for EstadoProfesor {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        EstadoProfesor::parse_ci(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("Estado de profesor no válido: {s}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EstadoAsistencia {
    Presente,
    NoIngreso,
    Excusa,
    Retardo,
}

impl EstadoAsistencia {
    pub const fn as_str(self) -> &'static str {
        match self {
            EstadoAsistencia::Presente => "PRESENTE",
            EstadoAsistencia::NoIngreso => "NO_INGRESO",
            EstadoAsistencia::Excusa => "EXCUSA",
            EstadoAsistencia::Retardo => "RETARDO",
        }
    }

    pub fn parse_ci(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "PRESENTE" => Some(EstadoAsistencia::Presente),
            "NO_INGRESO" => Some(EstadoAsistencia::NoIngreso),
            "EXCUSA" => Some(EstadoAsistencia::Excusa),
            "RETARDO" => Some(EstadoAsistencia::Retardo),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EstadoNota {
    Pendiente,
    EnCurso,
    Entregada,
    Calificada,
    Vencida,
}

/// Modelo interno de usuario autenticado (cargado desde BD en cada petición).
#[derive(Debug, Clone)]
pub struct UsuarioDb {
    pub id: i64,
    pub nombre: String,
    pub apellido: String,
    pub correo: String,
    pub identificacion: String,
    pub tipo_identificacion: TipoIdentificacion,
    pub contrasena_hash: String,
    pub rol: Rol,
    pub edad: Option<i32>,
    pub creado_en: Option<NaiveDateTime>,
    pub fecha_ingreso: Option<NaiveDate>,
    pub activo: bool,
    pub credenciales_actualizadas_en: Option<NaiveDateTime>,
    pub debe_cambiar_contrasena: bool,
    pub sexo: Option<Sexo>,
}

/// Representación JSON polimórfica de `Usuario` / `Estudiante` / `Profesor` (`@JsonInclude(NON_NULL)`).
/// Nunca expone `contraseña` ni `credencialesActualizadasEn`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsuarioJson {
    pub id: i64,
    pub nombre: String,
    pub apellido: String,
    pub correo: String,
    pub identificacion: String,
    pub tipo_identificacion: TipoIdentificacion,
    pub rol: Rol,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edad: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edad_calculada: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creado_en: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fecha_ingreso: Option<NaiveDate>,
    pub activo: bool,
    pub debe_cambiar_contrasena: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sexo: Option<Sexo>,
    pub username: String,
    pub enabled: bool,
    pub curso_nombre: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estado: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edad_estudiante: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edad_profesor: Option<i32>,
}

impl UsuarioJson {
    pub fn from_db(
        u: &UsuarioDb,
        curso_nombre: Option<String>,
        estado: Option<String>,
    ) -> Self {
        let creado_en = u
            .creado_en
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string());
        let (edad_estudiante, edad_profesor, final_curso_nombre) = match u.rol {
            Rol::ESTUDIANTE => (
                u.edad,
                None,
                curso_nombre.unwrap_or_else(|| "Sin Curso".to_string()),
            ),
            Rol::PROFESOR => (None, u.edad, "N/A".to_string()),
            Rol::ADMIN => (None, None, "N/A".to_string()),
        };
        Self {
            id: u.id,
            nombre: u.nombre.clone(),
            apellido: u.apellido.clone(),
            correo: u.correo.clone(),
            identificacion: u.identificacion.clone(),
            tipo_identificacion: u.tipo_identificacion,
            rol: u.rol,
            edad: u.edad,
            edad_calculada: u.edad,
            creado_en,
            fecha_ingreso: u.fecha_ingreso,
            activo: u.activo,
            debe_cambiar_contrasena: u.debe_cambiar_contrasena,
            sexo: u.sexo,
            username: u.identificacion.clone(),
            enabled: u.activo,
            curso_nombre: final_curso_nombre,
            estado,
            edad_estudiante,
            edad_profesor,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Curso {
    pub id: i64,
    pub grado: i32,
    pub grupo: String,
    pub nombre: String,
    pub nombre_completo: String,
}

impl Curso {
    pub fn new(id: i64, grado: i32, grupo: String) -> Self {
        let nombre = format!("{grado}-{grupo}");
        Self {
            id,
            grado,
            grupo,
            nombre_completo: nombre.clone(),
            nombre,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CursoDto {
    pub id: i64,
    pub nombre: String,
    pub grado: i32,
    pub grupo: String,
    pub cantidad_estudiantes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Materia {
    pub id: i64,
    pub nombre: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfesorMateriaJson {
    pub id: i64,
    pub profesor: UsuarioJson,
    pub materia: Materia,
    pub curso: Curso,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogJson {
    pub id: i64,
    pub username: String,
    pub action: String,
    pub details: String,
    pub timestamp: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodoAcademico {
    pub id: i64,
    pub anio: i32,
    pub numero: i32,
    pub nombre: String,
    pub fecha_inicio: NaiveDate,
    pub fecha_fin: NaiveDate,
    pub porcentaje: i32,
}

impl PeriodoAcademico {
    pub fn contiene(&self, fecha: Option<NaiveDate>) -> bool {
        match fecha {
            Some(f) => f >= self.fecha_inicio && f <= self.fecha_fin,
            None => false,
        }
    }
}

pub fn format_time_short(t: NaiveTime) -> String {
    if t.format("%S").to_string() == "00" {
        t.format("%H:%M").to_string()
    } else {
        t.format("%H:%M:%S").to_string()
    }
}

/// Deserializador flexible de booleanos en query strings (compatible con Spring MVC y `QString::arg(bool)` de Qt).
/// Acepta `true`/`false`, `1`/`0`, `yes`/`no`, `on`/`off` (sin distinguir mayúsculas).
pub fn de_bool_flexible<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    struct BoolVisitor;

    impl<'de> serde::de::Visitor<'de> for BoolVisitor {
        type Value = bool;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("un booleano (true/false/1/0/yes/no/on/off)")
        }

        fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
            Ok(v)
        }

        fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
            match v {
                0 => Ok(false),
                1 => Ok(true),
                _ => Err(E::custom(format!("booleano numérico inválido: {v}"))),
            }
        }

        fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
            match v {
                0 => Ok(false),
                1 => Ok(true),
                _ => Err(E::custom(format!("booleano numérico inválido: {v}"))),
            }
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            match v.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Ok(true),
                "false" | "0" | "no" | "off" => Ok(false),
                _ => Err(E::custom(format!("valor booleano inválido: {v}"))),
            }
        }
    }

    deserializer.deserialize_any(BoolVisitor)
}
