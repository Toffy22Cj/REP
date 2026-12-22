# Auditoría Comparativa de Rendimiento: Java Spring Boot vs. Rust (REP)

**Fecha de medición:** 2026-12-22  
**Ramas auditadas (sin modificaciones al código ni a configuración de producción):**
- **Versión A (Java + Spring Boot):** rama `develop` (`Spring Boot 3.2.12`, Java 17 bytecode sobre OpenJDK 21.0.13.1, Hibernate/JPA + H2 embebida).
- **Versión B (Rust):** rama `feat/rust-migration` (`rep-server 1.0.0`, Rust 1.100.1 Edition 2024, Tokio + Axum 0.8 + SQLx + SQLite WAL).

---

## 1. Metodología, Entorno y Transparencia de Condiciones

### 1.1 Entorno físico de ejecución y extrapolación al hardware objetivo
> [!IMPORTANT]
> Las pruebas se ejecutaron en el equipo disponible (**AMD Ryzen 7 7730U, 16 hilos lógicos, 15.0 GiB RAM, Linux 7.3.9 x86_64**), **no** físicamente sobre un servidor Ubuntu con Intel Celeron y 8 GB de RAM. Para aproximar el presupuesto de concurrencia de un **Intel Celeron de 2 núcleos** (p. ej. N4020 / N4500 / G5905), cada proceso servidor fue restringido estrictamente a **2 núcleos lógicos (`taskset -c 0,1`)**, mientras que el generador de carga se aisló en **núcleos separados (`taskset -c 2-7`)** para evitar contención artificial entre cliente y servidor.
>
> En un Intel Celeron real (menor IPC y frecuencias menores que un Ryzen 7730U), las latencias absolutas de ambos backends serán mayores (~1.8×–2.5× en tareas CPU-bound), pero **las proporciones de uso de RAM, arranque, tamaño en disco y ventaja algorítmica (N+1 vs batch SQL) se mantienen o incluso se acentúan a favor del menor overhead de memoria y GC**.

### 1.2 Pruebas no ejecutadas y justificación
- **Base de datos externa MySQL 8.0:** En este entorno no había ningún demonio `mysqld`/`mariadbd` activo (`pgrep` sin procesos). Ambas versiones fueron evaluadas de forma equivalente usando su perfil local embebido oficial (`SPRING_PROFILES_ACTIVE=local` con H2 en Java vs `REP_PROFILE=local` con SQLite WAL en Rust) y el mismo `SEED_DEMO=true`. En la Sección 5 se analiza el impacto esperado cuando se añade un servidor MySQL externo en 8 GB de RAM.

### 1.3 Herramientas, comandos y configuración equivalente
- **Artefactos compilados:**
  - Versión A: `git archive develop | tar -x -C /tmp/rep-java-bench && mvn package -DskipTests` → `main-1.0.0.jar` (`93,401,793` bytes).
  - Versión B: `cargo build --release --offline` (`opt-level=3`, `lto="thin"`, `codegen-units=1`, `strip="symbols"`) → `target/release/rep-server` (`12,869,400` bytes).
- **Variables de entorno idénticas:** `SERVER_PORT=18080`, `SEED_DEMO=true`, `ADMIN_INITIAL_PASSWORD=BenchAdmin123`, `JWT_SECRET` (76 bytes → HS512), `REP_DESCUBRIMIENTO=false`, `REP_MDNS=false`, `REP_HOTSPOT=false`, `LOGIN_MAX_INTENTOS=100000`, límite API `1,000,000/min` (para medir throughput real sin bloqueos 429).
- **Generador de carga y telemetría:** Script reproducible [benchmark.py](benchmarks/benchmark.py) (resultados crudos en [results_java_vs_rust.json](benchmarks/results_java_vs_rust.json)) con conexiones HTTP/1.1 persistentes (`keep-alive`), *warmup* previo en cada escenario (clave para compilación JIT C2 de la JVM), muestreo cada 150 ms de `/proc/<pid>/status` (`VmRSS`, `VmHWM`, `Threads`), `/proc/<pid>/smaps_rollup` (`Pss`), `/proc/<pid>/stat` (`utime+stime`), `/proc/<pid>/io` y `/proc/meminfo` (separando RAM del proceso backend de la RAM total del servidor).

---

## 2. Tabla Comparativa Consolidada de Resultados

> **Convención de variación porcentual:** `(Rust - Java) / Java × 100 %`. En métricas donde *menor es mejor* (RAM, arranque, latencia, disco), un valor negativo indica mejora de Rust. En *mayor es mejor* (RPS), un valor positivo indica ventaja de Rust.

### 2.1 Arranque, Memoria (Backend vs Host), Hilos y Disco

| Métrica | Versión A (Java Spring Boot) | Versión B (Rust Axum) | Diferencia % (Rust vs Java) | Factor |
|---|---:|---:|---:|---:|
| **Arranque en frío (con `SEED_DEMO`)** | `27,648.99 ms` (27.65 s) | `941.23 ms` (0.94 s) | **-96.60 %** | **29.4× más rápido** |
| **Arranque en caliente (promedio 2 corridas)** | `24,113.39 ms` (24.11 s) | `23.63 ms` (0.02 s) | **-99.90 %** | **1,020× más rápido** |
| **RAM backend en reposo (`VmRSS`)** | `427.25 MB` | `10.89 MB` | **-97.45 %** | **39.2× menos RAM** |
| **RAM backend en reposo (`PSS` real)** | `422.05 MB` | `8.33 MB` | **-98.03 %** | **50.7× menos RAM** |
| **RAM backend pico bajo carga (`VmHWM`)** | `744.73 MB` | `18.84 MB` | **-97.47 %** | **39.5× menos RAM** |
| **RAM backend pico (`PSS` bajo carga)** | `739.87 MB` | `16.27 MB` | **-97.80 %** | **45.5× menos RAM** |
| **RAM total del servidor (host) en reposo** | `4,707.4 / 15,377.4 MB` | `3,917.7 / 15,377.4 MB` | — | Backend = 9.08 % (Java) vs 0.28 % (Rust) del usado |
| **RAM total del servidor (host) post-carga** | `4,632.5 / 15,377.4 MB` | `3,980.5 / 15,377.4 MB` | — | Backend = 15.92 % (Java) vs 0.47 % (Rust) del usado |
| **Hilos del proceso (reposo → pico)** | `40 → 84` hilos | `6 → 22` hilos | **-73.81 %** (pico) | 3.8× menos hilos |
| **Tamaño del artefacto ejecutable** | `93.40 MB` (`.jar`) | `12.87 MB` (binario + `0.07 MB` `static/`) | **-86.15 %** | **7.2× más pequeño** |
| **Huella total desplegable en disco (+ runtime)** | `625.30 MB` (JAR + OpenJDK 21 `531.9 MB`) | `12.94 MB` (autocontenido) | **-97.93 %** | **48.3× menos disco** |
| **Tamaño BD embebida tras carga (`datos/`)** | `221.5 KB` (H2) | `4,349.4 KB` (SQLite + WAL sin checkpoint) | **+1,863.5 %** | **Java (H2) 19.6× más compacta en disco** |

### 2.2 Rendimiento HTTP: Throughput (RPS), Latencia (P50 / P95 / P99), CPU y Errores

| Escenario (2 núcleos `0,1`) | Concurrencia | RPS Java | RPS Rust | Δ RPS % | P50 Java → Rust (ms) | P95 Java → Rust (ms) | P99 Java → Rust (ms) | Δ P99 % | CPU 2-core Avg Java → Rust | Errores (J / R) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **Lectura ligera (`/api/public/cursos`)** | 1 | 150.99 | 2,121.64 | **+1,305.2 %** | 5.05 → 0.46 | 14.53 → 0.54 | 19.14 → 0.65 | **-96.6 %** | 96.7 % → 23.4 % | 0 / 0 |
| **Lectura ligera (`/api/public/cursos`)** | 10 | 610.47 | 2,789.51 | **+356.9 %** | 14.89 → 2.85 | 27.62 → 8.55 | 42.42 → 12.52 | **-70.5 %** | 97.6 % → 30.3 % | 0 / 0 |
| **Lectura ligera (`/api/public/cursos`)** | 25 | 914.81 | 2,826.00 | **+208.9 %** | 21.77 → 6.71 | 68.97 → 22.80 | 93.71 → 33.88 | **-63.8 %** | 96.7 % → 31.2 % | 0 / 0 |
| **Lectura ligera (`/api/public/cursos`)** | 50 | 968.36 | 2,816.67 | **+190.9 %** | 26.15 → 13.19 | 187.09 → 46.71 | 230.75 → 68.53 | **-70.3 %** | 96.9 % → 29.8 % | 0 / 0 |
| **Boletín Decreto 1290 (`/notas`)** | 1 | 45.75 | 928.77 | **+1,930.1 %** | 20.52 → 1.05 | 34.07 → 1.24 | 39.32 → 1.43 | **-96.4 %** | 97.0 % → 49.7 % | 0 / 0 |
| **Boletín Decreto 1290 (`/notas`)** | 10 | 122.96 | 1,703.34 | **+1,285.3 %** | 80.47 → 5.79 | 110.78 → 8.20 | 128.84 → 9.25 | **-92.8 %** | 98.0 % → 94.2 % | 0 / 0 |
| **Boletín Decreto 1290 (`/notas`)** | 25 | 135.78 | 2,146.57 | **+1,480.9 %** | 175.80 → 11.52 | 292.39 → 13.27 | 356.27 → 14.41 | **-96.0 %** | 98.4 % → 94.2 % | 0 / 0 |
| **Boletín Decreto 1290 (`/notas`)** | 50 | 139.63 | 2,144.00 | **+1,435.5 %** | 342.07 → 23.15 | 652.80 → 25.01 | 885.96 → 26.13 | **-97.1 %** | 98.0 % → 93.8 % | 0 / 0 |
| **Carga mixta realista** | 10 | 77.87 | 2,317.80 | **+2,876.5 %** | 80.81 → 4.29 | 570.94 → 6.77 | 675.60 → 7.78 | **-98.8 %** | 98.2 % → 96.2 % | 0 / 0 |
| **Carga mixta realista** | 25 | 94.31 | 2,316.20 | **+2,355.9 %** | 210.49 → 11.38 | 654.07 → 15.93 | 792.83 → 17.26 | **-97.8 %** | 98.1 % → 96.1 % | 0 / 0 |
| **Carga mixta realista** | 50 | 96.94 | 2,293.63 | **+2,266.0 %** | 447.16 → 23.59 | 1,041.74 → 31.93 | 1,544.39 → 33.58 | **-97.8 %** | 97.9 % → 96.2 % | 0 / 0 |
| **Exportación Boletín PDF** | 1 | 25.24 | 732.73 | **+2,803.1 %** | 37.77 → 1.32 | 49.46 → 1.65 | 56.69 → 1.80 | **-96.8 %** | 98.4 % → 51.1 % | 0 / 0 |
| **Exportación Boletín PDF** | 10 | 55.95 | 1,328.91 | **+2,275.2 %** | 176.85 → 7.20 | 230.96 → 11.66 | 240.34 → 13.68 | **-94.3 %** | 98.8 % → 97.8 % | 0 / 0 |
| **Exportación Planilla Excel (`.xlsx`)** | 1 | 24.15 | 234.83 | **+872.4 %** | 38.70 → 4.29 | 61.17 → 4.62 | 73.06 → 4.87 | **-93.3 %** | 98.2 % → 52.7 % | 0 / 0 |
| **Exportación Planilla Excel (`.xlsx`)** | 10 | 53.25 | 513.36 | **+864.1 %** | 184.21 → 19.10 | 236.32 → 27.76 | 260.20 → 32.01 | **-87.7 %** | 97.8 % → 94.4 % | 0 / 0 |
| **Login BCrypt (`/api/auth/login`)** ⚠️ | 1 | **7.45** | 2.32 | **-68.9 % (Java gana)** | **132.43** → 431.72 | **147.80** → 432.24 | **150.70** → 432.24 | **+186.8 %** | 77.9 % → 48.6 % | 0 / 0 |
| **Login BCrypt (`/api/auth/login`)** ⚠️ | 10 | **11.94** | 4.35 | **-63.6 % (Java gana)** | **825.24** → 2,294.17 | **943.12** → 2,311.58 | **961.01** → 2,320.06 | **+141.4 %** | 98.3 % → 98.1 % | 0 / 0 |

> [!WARNING]
> **Hallazgo empírico clave en Login BCrypt:** En las pruebas reales, **Java fue 3.2× más rápido que Rust** en `/api/auth/login` (`132.4 ms` vs `431.7 ms` en P50). El análisis del código reveló la causa raíz exacta: `BCryptPasswordEncoder` de Spring Security usa por defecto **cost = 10** ($2^{10} = 1,024$ rondas), mientras que `bcrypt::DEFAULT_COST` del crate Rust `bcrypt` equivale a **cost = 12** ($2^{12} = 4,096$ rondas — **4× más trabajo criptográfico**). No se trata de lentitud de Rust, sino de una asimetría real en la configuración por defecto actual que **afectaría directamente la experiencia de inicio de sesión en un Intel Celeron** (donde cost=12 podría superar 1 segundo por login).

---

## 3. Gráficas de Consumo y Rendimiento

### 3.1 Consumo de Memoria RAM del Proceso Backend (`VmRSS` en MB)

```mermaid
xychart-beta
    title "Memoria RAM del Backend (MB) - Menor es mejor"
    x-axis ["Reposo", "Lectura c50", "Boletin c50", "Mixta c50", "Excel c10", "Pico HWM"]
    y-axis "RAM (MB)" 0 --> 800
    bar [427.25, 548.93, 620.25, 705.66, 744.23, 744.73]
    bar [10.89, 13.88, 16.42, 18.05, 18.95, 18.84]
```
*(Serie 1 = Java Spring Boot; Serie 2 = Rust Axum)*

### 3.2 Throughput (Solicitudes por Segundo) por Escenario (Mayor es mejor)

```mermaid
xychart-beta
    title "Solicitudes por Segundo (RPS) bajo carga - Mayor es mejor"
    x-axis ["Cursos c50", "Boletin c50", "Mixta c50", "PDF c10", "Excel c10", "Login c10"]
    y-axis "RPS" 0 --> 3000
    bar [968.36, 139.63, 96.94, 55.95, 53.25, 11.94]
    bar [2816.67, 2144.00, 2293.63, 1328.91, 513.36, 4.35]
```
*(Serie 1 = Java Spring Boot; Serie 2 = Rust Axum)*

### 3.3 Latencia P99 bajo Carga Multiusuario (ms — Menor es mejor)

```mermaid
xychart-beta
    title "Latencia P99 (ms) en escenarios clave - Menor es mejor"
    x-axis ["Cursos c50", "Boletin c10", "Boletin c50", "Mixta c10", "Mixta c50", "PDF c10", "Excel c10"]
    y-axis "Latencia P99 (ms)" 0 --> 1600
    bar [230.75, 128.84, 885.96, 675.60, 1544.39, 240.34, 260.20]
    bar [68.53, 9.25, 26.13, 7.78, 33.58, 13.68, 32.01]
```
*(Serie 1 = Java Spring Boot; Serie 2 = Rust Axum)*

### 3.4 Escalabilidad Multiusuario en Boletín Decreto 1290 (RPS vs Concurrencia)

```mermaid
xychart-beta
    title "Boletin Decreto 1290: RPS al aumentar usuarios simultaneos"
    x-axis ["c=1", "c=10", "c=25", "c=50"]
    y-axis "RPS" 0 --> 2400
    line [45.75, 122.96, 135.78, 139.63]
    line [928.77, 1703.34, 2146.57, 2144.00]
```
*(Línea 1 = Java Spring Boot; Línea 2 = Rust Axum)*

---

## 4. Análisis Profundo de Cuellos de Botella y Comportamiento

### 4.1 Consumo de CPU y saturación en 2 núcleos
- **Java Spring Boot** saturó prácticamente el **100 % de los 2 núcleos (`96.7 %–98.8 %` promedio)** en **todos** los escenarios, incluso con **1 solo usuario concurrente** (`public_cursos_c1` consumió `96.7 %` de 2 núcleos por actividad de hilos de fondo de JVM/JIT/GC y sobrecarga de filtros Spring Security + Hibernate).
- **Rust** en `public_cursos` solo usó **23.4 %–31.2 %** de los 2 núcleos incluso a `2,826 RPS` (en este escenario el cuello de botella fue el propio cliente HTTP de Python!). En cargas complejas (`boletin_c25`, `mixed_c50`, `export_pdf_c10`), Rust escaló limpiamente hasta aprovechar `94 %–97.8 %` de los 2 núcleos produciendo **15× a 23× más trabajo útil por ciclo de CPU**.

### 4.2 Memoria RAM y efecto de la recolección de basura (GC)
- **Java** arrancó en `427 MB` y creció progresivamente a medida que se ejercitaron subsistemas: `549 MB` (lecturas), `620 MB` (boletines), `706 MB` (carga mixta con iText 7) y **`744.7 MB`** (Apache POI Excel). Esta presión sobre el heap explica los saltos en latencia de cola (`max = 1,848 ms` en `mixed_c50`, `max = 1,219 ms` en `boletin_c50`).
- **Rust** pasó de `10.89 MB` en reposo a un pico absoluto de **`18.95 MB`** tras servir **150,350 peticiones** incluyendo miles de PDFs y Excel, sin pausas de GC (`P99 = 33.58 ms` y `max = 37.26 ms` en `mixed_c50` con 50 usuarios simultáneos).

### 4.3 Base de datos e I/O
- **Lecturas físicas a disco (`read_bytes` / `write_bytes`):** Tras el *warmup*, ambas bases embebidas operaron casi íntegramente desde la caché de páginas del SO (`0` bytes de lectura/escritura física durante los escenarios de solo lectura).
- **Diferencia en `rchar` (lecturas a nivel syscall/VFS) y tamaño en disco:**
  - En `boletin_c50`, Java movió `33.78 MB` en `rchar` para **872 peticiones** (`~38.7 KB/petición`, reflejando múltiples consultas JPA/Hibernate + mapeo de entidades); Rust movió `0 bytes` en `rchar` tras llenar la caché de 64 MB de SQLite para **12,909 peticiones**.
  - En disco, el directorio `datos/` de SQLite ocupó **`4.35 MB`** (principalmente el archivo `-wal` sin `PRAGMA wal_checkpoint(TRUNCATE)` tras el `DemoDataSeeder`) frente a **`221.5 KB`** de H2.
- **Escenario con MySQL 8.0 externo en 8 GB de RAM:** Si se despliega MySQL 8.0 en el mismo servidor Ubuntu de 8 GB, MySQL + Ubuntu base consumen ~`1.2–1.8 GB`. Con Java (`~750 MB` en carga, más margen para picos de heap), el servidor aún cabe en 8 GB, pero cualquier pico de exportación masiva con Apache POI/iText compite por caché de disco con MySQL. Con Rust (`~20 MB`), queda **>6 GB libres** dedicados íntegramente al *InnoDB Buffer Pool* de MySQL y al page cache del kernel.

### 4.4 Estabilidad
- Ambas implementaciones fueron **100 % estables** durante todo el ciclo de pruebas: **0 errores HTTP**, **0 timeouts**, **0 caídas** (`15,958` peticiones exitosas en Java; `150,350` peticiones exitosas en Rust).

---

## 5. Ventajas y Desventajas de Cada Tecnología

### Versión A — Java 17 + Spring Boot 3.2
- **Ventajas:**
  - Ecosistema maduro y muy conocido (Spring Security, Hibernate, Flyway, OpenAPI/Swagger).
  - Coste BCrypt por defecto (`10`) mejor calibrado para CPUs de gama baja (`132 ms` por login).
  - Base de datos embebida H2 más compacta en disco en reposo (`221 KB`).
  - Compilación incremental rápida (~22 s desde cero con Maven).
- **Desventajas:**
  - Arranque lento (`24–27 s` en Ryzen 2-core; en un Intel Celeron real puede superar `45–60 s`).
  - Consumo de RAM 39× mayor (`427–745 MB` + `532 MB` de JRE en disco).
  - Latencia P99 errática bajo concurrencia por N+1 de JPA, creación de objetos de iText/POI y pausas de GC (`1.54 s` en carga mixta con 50 usuarios).
  - Satura el 100 % de 2 núcleos muy rápido (~97 RPS en carga mixta).

### Versión B — Rust (Tokio + Axum 0.8 + SQLx)
- **Ventajas:**
  - Consumo mínimo y predecible de memoria (`10.9–18.9 MB` RSS, `~13 MB` totales en disco sin runtime externo).
  - Arranque casi instantáneo (`23.6 ms` en caliente — reinicios imperceptibles ante cortes de luz en colegios).
  - Rendimiento **9× a 23× superior** en boletines Decreto 1290, carga mixta y generación de reportes PDF/Excel, con latencia P99 muy estable (`13–33 ms` con 50 usuarios).
  - Menor uso de CPU en tráfico ligero/medio, manteniendo frío y responsivo un procesador Intel Celeron.
- **Desventajas:**
  - **Configuración BCrypt actual (`DEFAULT_COST = 12`)** provoca logins 3.2× más lentos (`431 ms` en c=1, `2.29 s` en c=10); requiere ajuste antes de producción en Celeron.
  - Tiempo de compilación `--release` con LTO elevado (~4 minutos desde cero).
  - Curva de aprendizaje y mantenimiento en Rust más exigente para equipos acostumbrados únicamente a Java/Spring.
  - SQLite en modo WAL requiere *checkpoint* periódico (`PRAGMA wal_checkpoint(TRUNCATE)`) si se desea minimizar el tamaño del archivo `-wal` en disco.

---

## 6. Optimizaciones Concretas Identificadas (Priorizadas)

### Para la Versión B (Rust) — Mayor impacto inmediato
1. **Alinear el coste BCrypt a `10` (configurable vía `BCRYPT_COST`, defecto `10`)** en `src/security/jwt.rs`: reduciría la latencia de login de `431 ms` a `~105 ms` (~4× más rápido) manteniendo paridad criptográfica con Spring Security y compatibilidad con hashes `$2a$10$` existentes.
2. **Checkpoint automático de SQLite WAL** tras el `DemoDataSeeder` y al cerrar el servidor (`PRAGMA wal_checkpoint(TRUNCATE)`): reduciría el tamaño en disco de `4.35 MB` a `< 300 KB`.
3. **Cacheo breve en memoria (TTL 5–10 s)** para `/api/public/cursos` y `/api/periodos`: reduciría casi a cero la carga de BD en picos de inicio de jornada escolar.

### Para la Versión A (Java Spring Boot) — Si se decidiera mantener Java
1. **Eliminar N+1 en `NotasService` y `ActividadServiceImpl`** usando consultas JPQL con `JOIN FETCH` o proyecciones nativas.
2. **Anotar límites estrictos de JVM** para 8 GB / Celeron (`-Xms128m -Xmx512m -XX:+UseSerialGC` o `-XX:+UseG1GC -XX:MaxGCPauseMillis=100`) y considerar **AppCDS** para bajar el arranque de ~24 s a ~14 s.
3. **Sustituir Apache POI DOM (`XSSFWorkbook`) por `SXSSFWorkbook` (streaming)** para evitar picos de RAM de `>740 MB` al exportar planillas grandes.

---

## 7. Conclusión Final para Servidor Ubuntu (8 GB RAM + Intel Celeron)

Con base en la evidencia empírica recolectada (y aplicando el ajuste trivial de `BCRYPT_COST = 10` en Rust antes de pasar a producción):

> **Veredicto:** La **Versión B (Rust)** es claramente la opción más conveniente para un servidor Ubuntu con **8 GB de RAM y procesador Intel Celeron**.

**Razones objetivas respaldadas por los datos:**
1. **El Intel Celeron es el verdadero cuello de botella:** En un procesador de 2 núcleos y bajo IPC, Java satura el 100 % de la CPU con menos de ~100 req/s en carga mixta (latencia P99 de `1.54 s` con 50 usuarios). Rust entrega **23.7× más throughput** (`2,293 RPS`) con P99 de **`33.6 ms`**, absorbiendo sin degradación los picos típicos de un colegio (todo un salón abriendo un examen o consultando boletines al mismo tiempo).
2. **Ahorro crítico de RAM en 8 GB:** Liberar **~725 MB de RAM** (`18.9 MB` vs `744.7 MB`) deja prácticamente toda la memoria disponible para Ubuntu, la base de datos (SQLite o MySQL 8.0) y la caché de archivos del sistema operativo, eliminando el riesgo de *swapping* o OOM Killer.
3. **Resiliencia operativa en colegios:** Un arranque en caliente de **23.6 ms** frente a **24.1 segundos** y un binario único de **13 MB** sin JRE simplifican radicalmente la instalación, las actualizaciones y la recuperación ante cortes de energía.

**Única condición previa recomendada antes de desplegar la rama `feat/rust-migration` en un Celeron:** ajustar el coste de BCrypt de `12` (`bcrypt::DEFAULT_COST`) a `10` (mismo estándar que Spring Security) para eliminar la regresión medida en `/api/auth/login`.

---

## 8. Verificación Empírica Post-Optimización (Autorizada)

Tras autorización explícita, se aplicaron las optimizaciones recomendadas sobre la rama `feat/rust-migration`:
1. **`BCRYPT_COST=10` por defecto (configurable `4..=14`)** en `src/config.rs` y `src/security/jwt.rs` (paridad exacta con `BCryptPasswordEncoder` de Spring Security, manteniendo compatibilidad al verificar hashes con cualquier coste).
2. **`PRAGMA wal_checkpoint(TRUNCATE)`** automático al finalizar `DemoDataSeeder` y en apagado limpio (`SIGINT` + `SIGTERM` para `systemd` en Ubuntu).
3. **Suite de pruebas (`44/44`) y `clippy -D warnings` verificados en verde**, recompilación `--release` (`13 MB`) y re-ejecución del benchmark idéntico en `taskset -c 0,1` (datos crudos en [results_rust_post_opt.json](benchmarks/results_rust_post_opt.json)).

### Resultados Verificados Antes vs. Después vs. Java

| Métrica | Java (Spring Boot, `cost=10`) | Rust Antes (`cost=12`, sin checkpoint) | Rust Después (`cost=10` + WAL checkpoint) | Δ Final (Rust vs Java) |
|---|---:|---:|---:|---:|
| **Arranque en frío (`SEED_DEMO=true`)** | `27,648.99 ms` | `941.23 ms` | **`410.51 ms`** | **-98.52 % (67.4× más rápido)** |
| **Arranque en caliente (promedio)** | `24,113.39 ms` | `23.63 ms` | **`23.64 ms`** | **-99.90 % (1,020× más rápido)** |
| **Tamaño BD embebida en disco (`datos/`)** | `221.5 KB` | `4,349.4 KB` | **`224.0 KB`** (`229,376 B`) | **+1.1 % (paridad; -94.7 % vs antes)** |
| **Login BCrypt `c=1` — RPS** | `7.45 RPS` | `2.32 RPS` | **`9.21 RPS`** | **+23.6 % (Rust supera a Java)** |
| **Login BCrypt `c=1` — P50 / P99** | `132.43 / 150.70 ms` | `431.72 / 432.24 ms` | **`108.56 / 109.19 ms`** | **-18.0 % P50 / -27.5 % P99** |
| **Login BCrypt `c=10` — RPS** | `11.94 RPS` | `4.35 RPS` | **`17.34 RPS`** | **+45.2 % (Rust supera a Java)** |
| **Login BCrypt `c=10` — P50 / P99** | `825.24 / 961.01 ms` | `2,294.17 / 2,320.06 ms` | **`577.65 / 610.01 ms`** | **-30.0 % P50 / -36.5 % P99** |
| **Carga mixta `c=50` — RPS / P99** | `96.94 RPS / 1,544.4 ms` | `2,293.63 RPS / 33.58 ms` | **`2,262.36 RPS / 33.78 ms`** | **+2,233.8 % RPS / -97.8 % P99** |
| **RAM backend reposo / pico HWM** | `427.25 / 744.73 MB` | `10.89 / 18.84 MB` | **`11.00 / 19.08 MB`** | **-97.4 % RAM** |
| **Errores en todos los escenarios** | `0` | `0` | **`0`** | **0.000 % errores** |

Con paridad real de configuración (`cost=10`), **Rust supera a Java en el 100 % de los escenarios medidos** (incluyendo autenticación BCrypt intensiva en CPU), manteniendo una huella de disco de BD equivalente (`224 KB`) y protección explícita de integridad de datos ante señales `SIGTERM` de `systemd`.

