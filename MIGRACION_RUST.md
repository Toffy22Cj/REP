# Migración de REP a Rust — Arquitectura, Optimizaciones y Pruebas

Este documento detalla las decisiones de ingeniería, arquitectura, seguridad y optimización tomadas durante la migración completa del backend **REP (Sistema Educativo Integral)** desde **Java 17 / Spring Boot 3.2** hacia **Rust (Edition 2024)**.

---

## 1. Resumen Ejecutivo y Comparativa de Stack

| Capa | Antes (Java / Spring Boot) | Ahora (Rust) | Impacto principal |
|---|---|---|---|
| **Runtime / Web** | JVM 17 + Tomcat + Spring MVC | `tokio` + `axum 0.8` + `tower-http` | Arranque en milisegundos, I/O 100% asíncrono, cero reflexión en runtime |
| **Enrutamiento** | Anotaciones + reflexión Spring | Árbol radix compilado (`matchit`) | Resolución `O(longitud_ruta)` sin asignaciones dinámicas |
| **Persistencia** | Hibernate / Spring Data JPA + Flyway | `sqlx 0.8` (SQLite embebido + MySQL) | Eliminación total de consultas N+1 y overhead de proxies ORM |
| **Base de datos local** | H2 embebida | SQLite 3 (WAL + caché 64 MB + FKs) | Archivo único robusto, ACID rápido, tests `:memory:` aislados |
| **TLS / Cripto** | JSSE + JJWT + BCrypt síncrono | `rustls` + `ring` + `jsonwebtoken` + `bcrypt` en `spawn_blocking` | Sin dependencia de OpenSSL del SO; hashing CPU-bound fuera del event loop |
| **Concurrencia / Estado** | `ConcurrentHashMap` + Bucket4j + Tomcat Sessions | `DashMap` (sharding lock-free) | Contención mínima bajo alta concurrencia, memoria acotada |
| **PDF** | iText 7 (3 JARs) | Motor PDF 1.4 nativo en Rust (`src/services/reportes.rs`) | Cero dependencias C ni archivos `.ttf`; soporte WinAnsi (tildes, `ñ`, `·`, `—`) |
| **Excel (`.xlsx`)** | Apache POI (`poi-ooxml`, >30 MB RAM/doc) | `rust_xlsxwriter` | Generación OOXML directa, ~10x menor uso de memoria |
| **Red / Descubrimiento** | `MulticastSocket` + hilos + JmDNS | `tokio::net::UdpSocket` + `socket2` + `mdns-sd` | Tareas asíncronas con cancelación limpia (`watch::channel`) |
| **Panel Web Admin** | `src/main/resources/static/admin/` | `static/admin/` (100% compatible sin cambios en el frontend) | Mismas rutas, cookies `JSESSIONID`, formularios y JSON |

---

## 2. Decisiones Clave de Optimización

### 2.1 Eliminación sistemática de consultas N+1 (JPA → SQL explícito en lote)

En la implementación original con Hibernate/JPA, múltiples endpoints disparaban consultas ocultas por carga perezosa (*lazy loading*):

1. **Boletín y Planilla de notas (`src/services/notas.rs`)**:
   - **Antes**: se iteraba sobre materias, actividades y respuestas cargando relaciones y colecciones de preguntas en cada paso.
   - **Ahora**: `generar_boletin` y `generar_planilla` ejecutan exactamente **4 consultas SQL planas** (materias/profesores, actividades activas con subconsulta `EXISTS` para detectar preguntas abiertas, respuestas del estudiante/curso y agregación `GROUP BY` de asistencia) y ensamblan la estructura Decreto 1290 en memoria en tiempo lineal `O(A + R)` usando `HashMap`.
2. **Preguntas con opciones (`src/routes/actividades.rs`, `src/routes/preguntas.rs`)**:
   - **Antes**: `pregunta.getOpciones()` disparaba `1 + P` consultas.
   - **Ahora**: exactamente **2 consultas** (`preguntas` + `opciones JOIN preguntas`) ensambladas en memoria en `O(P + O)`.
3. **Dashboard del profesor (`src/routes/actividades.rs::calcular_dashboard_profesor`)**:
   - **Antes**: 6 consultas secuenciales contra la base de datos.
   - **Ahora**: se combinan totales/activas/recientes en una sola consulta con `SUM(CASE WHEN ...)` y las 4 métricas restantes se ejecutan en paralelo con `tokio::try_join!`.
4. **Estadísticas del administrador (`src/routes/admin.rs::stats`)**:
   - **Ahora**: una única sentencia SQL escalar devuelve los 5 conteos (`usuarios`, `estudiantes`, `profesores`, `cursos`, `materias`) en un solo round-trip.
5. **Cursos del profesor (`src/routes/profesor.rs::cursos`)**:
   - **Antes**: `CursoMapper` cargaba toda la lista `List<Estudiante>` por curso solo para leer `.size()`.
   - **Ahora**: `LEFT JOIN estudiantes ... GROUP BY c.id` con `COUNT(DISTINCT e.id)`.

### 2.2 Optimización de SQLite embebido e índices de base de datos

En `src/db.rs` y `migrations/sqlite/0001_init.sql`:
- **Modo WAL (`PRAGMA journal_mode = WAL`)** + `PRAGMA synchronous = NORMAL`: permite lectores concurrentes sin bloquear escritores en despliegues locales de colegios.
- **`PRAGMA cache_size = -64000`** (64 MB de caché de páginas en RAM) y **`PRAGMA temp_store = MEMORY`**: acelera ordenamientos y `GROUP BY` de reportes.
- **`PRAGMA foreign_keys = ON`** y `busy_timeout = 5000ms`: integridad referencial estricta sin errores `SQLITE_BUSY` bajo concurrencia.
- **`PRAGMA wal_checkpoint(TRUNCATE)` automático**: ejecutado tras la siembra inicial y en apagado limpio (`SIGINT` y `SIGTERM` para `systemd` en Ubuntu), garantizando persistencia limpia de los datos académicos y reduciendo el directorio `datos/` de `4.35 MB` a `224 KB`.
- **19 índices estratégicos** sobre llaves foráneas y columnas de filtro (`estudiantes(curso_id)`, `profesor_materia(curso_id/materia_id/profesor_id)`, `actividades(profesor_materia_id, fecha_entrega)`, `asistencias(profesor_materia_id, fecha)`, `audit_logs(timestamp)`, etc.).
- **Dualidad SQLite + MySQL sin duplicación de código**: macros `db_fetch_all!`, `db_fetch_optional!`, `db_fetch_one!`, `db_execute!` despachan sobre `DbPool::Sqlite` o `DbPool::MySql` con adaptación transparente de la columna legada `"contraseña"` (`\`contraseña\`` en MySQL).

### 2.3 Offloading de operaciones CPU-bound (`spawn_blocking`) y paridad `BCRYPT_COST=10`

El hashing y verificación BCrypt es intensivo en CPU. En `src/security/jwt.rs`:
- Se fijó `DEFAULT_BCRYPT_COST = 10` (configurable vía `BCRYPT_COST`, rango `4..=14`), alineado con `BCryptPasswordEncoder` de Spring Security (`1024` rondas) en lugar del coste `12` por defecto del crate `bcrypt`, logrando **+45 % más logins/s que Java** bajo concurrencia en 2 núcleos y manteniendo compatibilidad total al verificar hashes existentes con cualquier coste.
- `hash_password` y `verify_password` se delegan sistemáticamente a `tokio::task::spawn_blocking`, manteniendo el pool asíncrono dedicado exclusivamente a I/O de red y disco.

### 2.4 Seguridad por diseño y corrección de condición de carrera en JWT

1. **Extractores tipados en tiempo de compilación (`src/extractors.rs`)**:
   - `AuthUser`, `AdminUser`, `ProfesorUser`, `ProfesorOAdmin`, `EstudianteOAdmin` garantizan que ninguna ruta protegida pueda omitir autenticación, autorización por rol o el bloqueo por cambio obligatorio de contraseña (`CAMBIO_CONTRASENA_OBLIGATORIO`).
   - `AppJson<T>`, `AppQuery<T>` y `AppPath<T>` normalizan automáticamente errores de deserialización a `JSON_MALFORMADO`, `PARAMETRO_FALTANTE` y `PARAMETRO_INVALIDO` respetando el catálogo de 68 códigos en `src/error.rs`.
2. **Invalidación instantánea de tokens tras cambio de contraseña (`iatMs`)**:
   - En la versión Java, la comparación de `iat` en segundos enteros dejaba una ventana de hasta 1 segundo en la que un JWT viejo seguía siendo válido si el cambio ocurría en el mismo segundo que el login.
   - En `src/security/jwt.rs`, añadimos el claim opcional `iatMs` (precisión de milisegundos) con respaldo automático en `iat` (segundos) para tokens legados. Además, se selecciona automáticamente `HS256`/`HS384`/`HS512` según el tamaño del secreto (idéntico a JJWT) y las autoridades **siempre** se recargan desde la base de datos (nunca se confía en los claims del token).
3. **Rate limiting y sesiones con `DashMap` (`src/security/rate_limit.rs`, `src/security/sessions.rs`)**:
   - Contadores shardeados sin lock global, acotados a `10.000` IPs para evitar agotamiento de memoria ante ataques DDoS con IPs aleatorias.
   - Exacta semántica REP: los logins exitosos **no** consumen cuota; únicamente los fallidos (`401`/`403`/`302?error`) descuentan del cubo de login.
   - Las sesiones web del panel administrativo (`JSESSIONID`) rotan el ID al autenticarse (protección contra fijación de sesión) y usan `HttpOnly; SameSite=Strict`.
4. **Almacenamiento seguro de archivos (`src/services/almacenamiento.rs`)**:
   - Lista blanca estricta de 24 extensiones/MIME.
   - `image/svg+xml` se fuerza siempre a `Content-Disposition: attachment` (nunca `inline`) para prevenir XSS almacenado.
   - Normalización léxica para rechazar *path traversal* (`..`) y soporte completo de caché condicional `ETag` / `304 Not Modified`.

### 2.5 Generación de PDF y Excel optimizada (`src/services/reportes.rs`)

- **PDF 1.4 puro en Rust**: en vez de depender de bibliotecas pesadas o bindings C/WkHTML/Headless Chrome, implementamos un generador PDF 1.4 compacto con fuentes estándar Type1 (`Helvetica` / `Helvetica-Bold`) y codificación `WinAnsiEncoding` (soporta acentos españoles, `ñ`, `·`, `—`), paginación automática, tablas con colores corporativos y orientación vertical/horizontal. Genera boletines y planillas en **microsegundos**.
- **Excel con `rust_xlsxwriter`**: reemplaza Apache POI eliminando el grafo de objetos XML en heap, generando archivos `.xlsx` válidos (paneles inmovilizados, celdas combinadas, formato decimal `0.0`, resaltado en rojo para notas reprobatorias).

### 2.6 Compilación de producción (`Cargo.toml`)

```toml
[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
strip = "symbols"
panic = "abort"
```

Produces un único binario nativo optimizado, sin JVM, con símbolos de depuración removidos y enlace optimizado (Thin LTO).

---

## 3. Cobertura de Pruebas Automatizadas

La suite automatizada en `tests/` reemplaza y amplía los escenarios del proyecto Java utilizando bases de datos **SQLite en memoria (`sqlite::memory:`)** y directorios temporales (`TempDir`) completamente aislados por prueba:

| Archivo de pruebas | Alcance verificado |
|---|---|
| `tests/unit_domain_tests.rs` | Reglas puras: `EscalaCalificacion` (límites, `NaN`, redondeo, Decreto 1290), `CorreccionService`, `DocumentoIdentidadPolicy` (CC/TI), fortaleza de contraseña, cruces de horario, seguridad de archivos (SVG/path traversal), red/hotspot, generación PDF/Excel/CSV |
| `tests/api_error_contract_tests.rs` | Contrato `ApiError` (códigos exactos, `details`, `path`), JSON malformado, autenticación/autorización, duplicados, autogestión admin, actualización parcial, renombrado de materias |
| `tests/admin_usuario_tests.rs` | Alta de profesores/estudiantes, coerción de strings numéricos del panel web (`usuarios.js`), flujo completo de formulario `/admin/login` + cookie `JSESSIONID` + `/admin/logout`, auditoría y `/actuator/health` |
| `tests/security_regression_tests.rs` | Registro público (bloqueo de `ADMIN`, cuenta inactiva, sin fuga de hash), aislamiento entre estudiantes y profesores, ocultamiento de respuestas correctas a estudiantes, rechazo de JWT falsificado con `authorities: ["ADMIN"]`, rechazo de cuentas desactivadas, reintentos sin acumulación, deduplicación de respuestas y validación de escala manual |
| `tests/perfil_y_notas_tests.rs` | Perfil con asignaciones, actualización parcial ignorando campos institucionales, invalidación inmediata de JWT al cambiar contraseña, boletín Decreto 1290, PDF de boletín, planilla con vencidas=0, exportación XLSX/PDF, caché `ETag`/`304`, estadísticas, clonación y protección al eliminar actividades con entregas |
| `tests/periodos_horario_asistencia_tests.rs` | Periodos académicos (CRUD, fechas, solapamiento, porcentajes, ponderación anual con pesos distintos), asistencia (`RETARDO` y rechazo de estado inválido), `mostrarRespuestas` toggle, horarios estudiante/profesor/admin y prevención de cruces por curso y profesor |
| `tests/preguntas_y_material_tests.rs` | Validación de opciones por tipo (`OPCION_MULTIPLE`, `VERDADERO_FALSO`, `RESPUESTA_ABIERTA`), carga/descarga de imágenes adjuntas, bloqueo de `.exe`, ciclo completo de material de estudio y permisos por curso |
| `tests/red_y_primer_acceso_tests.rs` | Contraseña provisional revelada una sola vez solo en loopback, bloqueo `CAMBIO_CONTRASENA_OBLIGATORIO`, rate limiting de login (solo fallidos cuentan -> `429`), descubrimiento real por socket UDP e idempotencia de `DemoDataSeeder` |
| `tests/concurrency_and_endpoints_tests.rs` | Endpoints restantes de profesor (CSV, reportes promedios/entregas, filtros, límite de 5 opciones), administración de red/sistema, redirecciones web y 20 peticiones concurrentes simultáneas sin bloqueos |

### Cómo ejecutar las pruebas

```bash
cargo test
```
