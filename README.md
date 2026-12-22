# 📚 REP - Sistema Educativo (Backend en Rust)

**Versión:** 1.0 (Migración completa a Rust)  
**Stack:** Rust (Edition 2024) · Tokio · Axum 0.8 · SQLx (SQLite WAL + MySQL 8) · rust_xlsxwriter · PDF 1.4 nativo  
**Documentación técnica de la migración:** [MIGRACION_RUST.md](MIGRACION_RUST.md)

---

## 🚀 Inicio Rápido

### 1. Requisitos

- Rust / Cargo (1.85+ / Edition 2024)
- **Modo local (por defecto):** cero dependencias externas (usa SQLite 3 embebida en `REP_HOME/datos/rep.db` en modo WAL)
- **Modo producción (opcional):** MySQL 8.0+ configurando `DB_HOST`, `DB_NAME`, `DB_USERNAME`, `DB_PASSWORD` o `DATABASE_URL`

### 2. Configuración

```bash
cp .env.example .env
echo "JWT_SECRET=$(openssl rand -base64 48)" >> .env
```

Si `JWT_SECRET` no se define, se genera automáticamente un secreto seguro de 48 bytes en `REP_HOME/jwt.secret` con permisos `0600`.

### 3. Compilar y ejecutar pruebas automatizadas

```bash
cargo test
```

### 4. Compilar binario optimizado de producción

```bash
cargo build --release
./target/release/rep-server
```

### 5. Datos de demostración (opcional)

Con `SEED_DEMO=true`, el primer arranque crea el colegio de ejemplo (contraseña: `Demo12345`):

| Rol | Identificación |
|---|---|
| Profesor Carlos Ramírez (Matemáticas, Física) | `1020304050` |
| Profesora Laura Gómez (Lengua, Inglés) | `1030405060` |
| Profesor Andrés Torres (Ciencias) | `1040506070` |
| Estudiantes 10-A | `1098765432` … `1098765437` |
| Estudiantes 11-A | `1098765438` … `1098765441` |

### 6. Panel Administrativo, Red y Launcher

- Panel Web: `http://localhost:8080/admin/` (usuario inicial `22`)
- Salud: `http://localhost:8080/actuator/health`
- Interfaz de enlace (`SERVER_HOST`): por defecto `0.0.0.0` (todos los adaptadores de red). Para uso local exclusivo (como el Modo Escritorio de `rep-launcher`), definir `SERVER_HOST=127.0.0.1` junto con `REP_DESCUBRIMIENTO=false`, `REP_MDNS=false` y `REP_HOTSPOT=false`.
- Gestión integrada del ciclo de vida (`rep-server` + `appRep`): consultar `rep-cliente/docs/LAUNCHER.md`.

---

## 📁 Estructura del Proyecto

```text
REP/
├── Cargo.toml                  # Manifiesto y perfil release optimizado (LTO)
├── MIGRACION_RUST.md           # Explicación detallada de decisiones y optimizaciones
├── migrations/
│   ├── sqlite/0001_init.sql    # Esquema SQLite + 19 índices de rendimiento
│   └── mysql/0001_init.sql     # Esquema MySQL compatible con despliegues previos
├── static/admin/               # Panel administrativo web (HTML/CSS/JS)
├── src/
│   ├── config.rs               # AppConfig y RepHome (0600)
│   ├── db.rs                   # Pool dual SQLite/MySQL y macros tipadas
│   ├── error.rs                # Catálogo de 68 ErrorCode + ApiError JSON
│   ├── extractors.rs           # Extractores tipados de auth/RBAC/JSON/Query
│   ├── models.rs               # Enums de dominio y modelos JSON
│   ├── security/               # JWT (HS256/384/512 + iatMs), sesiones, rate limit, primer acceso
│   ├── services/               # Auditoría, políticas (CC/TI, Decreto 1290), archivos, notas, PDF/XLSX, seeders
│   ├── red/                    # Descubrimiento UDP/multicast, mDNS (_rep._tcp.local.) y Hotspot
│   └── routes/                 # Todos los controladores REST y vistas web
└── tests/                      # Pruebas unitarias, contrato de error, seguridad, funcionales y concurrencia
```
