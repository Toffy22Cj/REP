-- REP - Esquema inicial SQLite (modo local y pruebas automatizadas)
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS cursos (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    grado INTEGER NOT NULL,
    grupo TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS materias (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    nombre TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS usuarios (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    nombre TEXT NOT NULL,
    apellido TEXT NOT NULL,
    correo TEXT NOT NULL UNIQUE,
    identificacion TEXT NOT NULL UNIQUE,
    tipo_identificacion TEXT NOT NULL,
    "contraseña" TEXT NOT NULL,
    rol TEXT NOT NULL,
    edad INTEGER,
    creado_en DATETIME,
    fecha_ingreso DATE,
    activo BOOLEAN NOT NULL DEFAULT 1,
    credenciales_actualizadas_en DATETIME,
    debe_cambiar_contrasena BOOLEAN DEFAULT 0,
    sexo TEXT
);

CREATE TABLE IF NOT EXISTS estudiantes (
    id INTEGER PRIMARY KEY,
    curso_id INTEGER NOT NULL,
    estado TEXT NOT NULL DEFAULT 'activo',
    edad INTEGER NOT NULL,
    FOREIGN KEY (id) REFERENCES usuarios(id) ON DELETE CASCADE,
    FOREIGN KEY (curso_id) REFERENCES cursos(id)
);

CREATE TABLE IF NOT EXISTS profesores (
    id INTEGER PRIMARY KEY,
    edad INTEGER,
    fecha_ingreso DATE,
    estado TEXT NOT NULL DEFAULT 'activo',
    FOREIGN KEY (id) REFERENCES usuarios(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS profesor_materia (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    profesor_id INTEGER NOT NULL,
    materia_id INTEGER NOT NULL,
    curso_id INTEGER NOT NULL,
    UNIQUE(profesor_id, materia_id, curso_id),
    FOREIGN KEY (profesor_id) REFERENCES profesores(id),
    FOREIGN KEY (materia_id) REFERENCES materias(id),
    FOREIGN KEY (curso_id) REFERENCES cursos(id)
);

CREATE TABLE IF NOT EXISTS actividades (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    duracion_minutos INTEGER,
    titulo TEXT NOT NULL,
    tipo TEXT NOT NULL,
    descripcion TEXT,
    fecha_entrega DATE,
    profesor_materia_id INTEGER NOT NULL,
    fecha_creacion DATETIME,
    permitir_reintentos BOOLEAN NOT NULL DEFAULT 0,
    mostrar_respuestas BOOLEAN DEFAULT 1,
    activa BOOLEAN NOT NULL DEFAULT 1,
    hora_entrega TIME DEFAULT '23:59:00',
    FOREIGN KEY (profesor_materia_id) REFERENCES profesor_materia(id)
);

CREATE TABLE IF NOT EXISTS preguntas (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    actividad_id INTEGER NOT NULL,
    enunciado TEXT NOT NULL,
    tipo TEXT NOT NULL,
    archivo_url TEXT,
    archivo_tipo TEXT,
    nombre_archivo TEXT,
    FOREIGN KEY (actividad_id) REFERENCES actividades(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS opciones (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    pregunta_id INTEGER NOT NULL,
    texto TEXT NOT NULL,
    es_correcta BOOLEAN NOT NULL DEFAULT 0,
    archivo_url TEXT,
    archivo_tipo TEXT,
    nombre_archivo TEXT,
    tiene_archivo BOOLEAN DEFAULT 0,
    FOREIGN KEY (pregunta_id) REFERENCES preguntas(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS respuestas_estudiante (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    estudiante_id INTEGER NOT NULL,
    actividad_id INTEGER NOT NULL,
    nota REAL,
    entregado BOOLEAN NOT NULL DEFAULT 0,
    fecha_inicio DATETIME,
    fecha_entrega DATETIME,
    duracion_minutos INTEGER,
    observaciones TEXT,
    calificado_por INTEGER,
    FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    FOREIGN KEY (actividad_id) REFERENCES actividades(id),
    FOREIGN KEY (calificado_por) REFERENCES profesores(id)
);

CREATE TABLE IF NOT EXISTS respuestas_pregunta (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    respuesta_estudiante_id INTEGER NOT NULL,
    estudiante_id INTEGER NOT NULL,
    pregunta_id INTEGER NOT NULL,
    opcion_id INTEGER,
    respuesta_abierta TEXT,
    archivo_adjunto TEXT,
    nombre_archivo TEXT,
    es_correcta BOOLEAN,
    FOREIGN KEY (respuesta_estudiante_id) REFERENCES respuestas_estudiante(id) ON DELETE CASCADE,
    FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    FOREIGN KEY (pregunta_id) REFERENCES preguntas(id),
    FOREIGN KEY (opcion_id) REFERENCES opciones(id)
);

CREATE TABLE IF NOT EXISTS asistencias (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    estudiante_id INTEGER NOT NULL,
    profesor_materia_id INTEGER NOT NULL,
    fecha DATE NOT NULL,
    estado TEXT NOT NULL,
    tipo_excusa TEXT,
    observacion TEXT,
    UNIQUE(profesor_materia_id, estudiante_id, fecha),
    FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    FOREIGN KEY (profesor_materia_id) REFERENCES profesor_materia(id)
);

CREATE TABLE IF NOT EXISTS audit_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    username TEXT NOT NULL,
    action TEXT NOT NULL,
    details TEXT,
    timestamp DATETIME NOT NULL
);

CREATE TABLE IF NOT EXISTS bloques_horario (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    profesor_materia_id INTEGER NOT NULL,
    dia TEXT NOT NULL,
    hora_inicio TIME NOT NULL,
    hora_fin TIME NOT NULL,
    aula TEXT,
    FOREIGN KEY (profesor_materia_id) REFERENCES profesor_materia(id)
);

CREATE TABLE IF NOT EXISTS calificaciones (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    estudiante_id INTEGER NOT NULL,
    actividad_id INTEGER NOT NULL,
    puntuacion REAL,
    comentarios TEXT,
    fecha_registro DATETIME,
    FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    FOREIGN KEY (actividad_id) REFERENCES actividades(id)
);

CREATE TABLE IF NOT EXISTS notificaciones (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    estudiante_id INTEGER NOT NULL,
    actividad_id INTEGER,
    tipo TEXT,
    mensaje TEXT,
    leida BOOLEAN NOT NULL DEFAULT 0,
    fecha_creacion DATETIME,
    FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    FOREIGN KEY (actividad_id) REFERENCES actividades(id)
);

CREATE TABLE IF NOT EXISTS periodos_academicos (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    anio INTEGER NOT NULL,
    numero INTEGER NOT NULL,
    nombre TEXT NOT NULL,
    fecha_inicio DATE NOT NULL,
    fecha_fin DATE NOT NULL,
    porcentaje INTEGER NOT NULL,
    UNIQUE(anio, numero)
);

CREATE TABLE IF NOT EXISTS recursos (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    nombre TEXT NOT NULL,
    descripcion TEXT,
    tipo TEXT,
    url TEXT,
    nombre_archivo TEXT,
    tamano_bytes INTEGER,
    profesor_materia_id INTEGER NOT NULL,
    fecha_subida DATETIME NOT NULL,
    FOREIGN KEY (profesor_materia_id) REFERENCES profesor_materia(id)
);

-- Índices de rendimiento (evitan escaneos completos en boletines, planillas y filtros)
CREATE INDEX IF NOT EXISTS idx_estudiantes_curso ON estudiantes(curso_id);
CREATE INDEX IF NOT EXISTS idx_pm_curso ON profesor_materia(curso_id);
CREATE INDEX IF NOT EXISTS idx_pm_materia ON profesor_materia(materia_id);
CREATE INDEX IF NOT EXISTS idx_pm_profesor ON profesor_materia(profesor_id);
CREATE INDEX IF NOT EXISTS idx_actividades_pm ON actividades(profesor_materia_id);
CREATE INDEX IF NOT EXISTS idx_actividades_fecha ON actividades(fecha_entrega);
CREATE INDEX IF NOT EXISTS idx_preguntas_actividad ON preguntas(actividad_id);
CREATE INDEX IF NOT EXISTS idx_opciones_pregunta ON opciones(pregunta_id);
CREATE INDEX IF NOT EXISTS idx_respuesta_estudiante ON respuestas_estudiante(estudiante_id, actividad_id);
CREATE INDEX IF NOT EXISTS idx_respuesta_actividad ON respuestas_estudiante(actividad_id);
CREATE INDEX IF NOT EXISTS idx_respuestas_pregunta_re ON respuestas_pregunta(respuesta_estudiante_id);
CREATE INDEX IF NOT EXISTS idx_respuestas_pregunta_preg ON respuestas_pregunta(pregunta_id);
CREATE INDEX IF NOT EXISTS idx_asistencias_est ON asistencias(estudiante_id);
CREATE INDEX IF NOT EXISTS idx_asistencias_pm_fecha ON asistencias(profesor_materia_id, fecha);
CREATE INDEX IF NOT EXISTS idx_bloque_asignacion ON bloques_horario(profesor_materia_id);
CREATE INDEX IF NOT EXISTS idx_bloque_dia ON bloques_horario(dia);
CREATE INDEX IF NOT EXISTS idx_periodo_fechas ON periodos_academicos(fecha_inicio, fecha_fin);
CREATE INDEX IF NOT EXISTS idx_recursos_pm ON recursos(profesor_materia_id);
CREATE INDEX IF NOT EXISTS idx_audit_timestamp ON audit_logs(timestamp);
