-- REP - Esquema inicial MySQL 8.0+ (compatible con el esquema JPA/Flyway existente)
CREATE TABLE IF NOT EXISTS cursos (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    grado INT NOT NULL,
    grupo VARCHAR(255) NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS materias (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    nombre VARCHAR(255) NOT NULL UNIQUE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS usuarios (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    nombre VARCHAR(255) NOT NULL,
    apellido VARCHAR(255) NOT NULL,
    correo VARCHAR(255) NOT NULL UNIQUE,
    identificacion VARCHAR(255) NOT NULL UNIQUE,
    tipo_identificacion VARCHAR(20) NOT NULL,
    `contraseña` VARCHAR(255) NOT NULL,
    rol VARCHAR(20) NOT NULL,
    edad INT NULL,
    creado_en DATETIME NULL,
    fecha_ingreso DATE NULL,
    activo BOOLEAN NOT NULL DEFAULT TRUE,
    credenciales_actualizadas_en DATETIME NULL,
    debe_cambiar_contrasena BOOLEAN DEFAULT FALSE,
    sexo VARCHAR(20) NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS estudiantes (
    id BIGINT PRIMARY KEY,
    curso_id BIGINT NOT NULL,
    estado VARCHAR(20) NOT NULL DEFAULT 'activo',
    edad INT NOT NULL,
    CONSTRAINT fk_est_usuario FOREIGN KEY (id) REFERENCES usuarios(id) ON DELETE CASCADE,
    CONSTRAINT fk_est_curso FOREIGN KEY (curso_id) REFERENCES cursos(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS profesores (
    id BIGINT PRIMARY KEY,
    edad INT NULL,
    fecha_ingreso DATE NULL,
    estado VARCHAR(20) NOT NULL DEFAULT 'activo',
    CONSTRAINT fk_prof_usuario FOREIGN KEY (id) REFERENCES usuarios(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS profesor_materia (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    profesor_id BIGINT NOT NULL,
    materia_id BIGINT NOT NULL,
    curso_id BIGINT NOT NULL,
    UNIQUE KEY uk_prof_mat_curso (profesor_id, materia_id, curso_id),
    CONSTRAINT fk_profesor FOREIGN KEY (profesor_id) REFERENCES profesores(id),
    CONSTRAINT fk_materia FOREIGN KEY (materia_id) REFERENCES materias(id),
    CONSTRAINT fk_curso FOREIGN KEY (curso_id) REFERENCES cursos(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS actividades (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    duracion_minutos INT NULL,
    titulo VARCHAR(255) NOT NULL,
    tipo VARCHAR(20) NOT NULL,
    descripcion VARCHAR(500) NULL,
    fecha_entrega DATE NULL,
    profesor_materia_id BIGINT NOT NULL,
    fecha_creacion DATETIME NULL,
    permitir_reintentos BOOLEAN NOT NULL DEFAULT FALSE,
    mostrar_respuestas BOOLEAN DEFAULT TRUE,
    activa BOOLEAN NOT NULL DEFAULT TRUE,
    hora_entrega TIME DEFAULT '23:59:00',
    CONSTRAINT fk_act_pm FOREIGN KEY (profesor_materia_id) REFERENCES profesor_materia(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS preguntas (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    actividad_id BIGINT NOT NULL,
    enunciado VARCHAR(500) NOT NULL,
    tipo VARCHAR(20) NOT NULL,
    archivo_url VARCHAR(255) NULL,
    archivo_tipo VARCHAR(255) NULL,
    nombre_archivo VARCHAR(255) NULL,
    CONSTRAINT fk_preg_act FOREIGN KEY (actividad_id) REFERENCES actividades(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS opciones (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    pregunta_id BIGINT NOT NULL,
    texto VARCHAR(255) NOT NULL,
    es_correcta BOOLEAN NOT NULL DEFAULT FALSE,
    archivo_url VARCHAR(255) NULL,
    archivo_tipo VARCHAR(255) NULL,
    nombre_archivo VARCHAR(255) NULL,
    tiene_archivo BOOLEAN DEFAULT FALSE,
    CONSTRAINT fk_opc_preg FOREIGN KEY (pregunta_id) REFERENCES preguntas(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS respuestas_estudiante (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    estudiante_id BIGINT NOT NULL,
    actividad_id BIGINT NOT NULL,
    nota FLOAT NULL,
    entregado BOOLEAN NOT NULL DEFAULT FALSE,
    fecha_inicio DATETIME NULL,
    fecha_entrega DATETIME NULL,
    duracion_minutos INT NULL,
    observaciones VARCHAR(500) NULL,
    calificado_por BIGINT NULL,
    INDEX idx_respuesta_estudiante (estudiante_id, actividad_id),
    INDEX idx_respuesta_actividad (actividad_id),
    CONSTRAINT fk_re_est FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    CONSTRAINT fk_re_act FOREIGN KEY (actividad_id) REFERENCES actividades(id),
    CONSTRAINT fk_re_prof FOREIGN KEY (calificado_por) REFERENCES profesores(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS respuestas_pregunta (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    respuesta_estudiante_id BIGINT NOT NULL,
    estudiante_id BIGINT NOT NULL,
    pregunta_id BIGINT NOT NULL,
    opcion_id BIGINT NULL,
    respuesta_abierta VARCHAR(255) NULL,
    archivo_adjunto VARCHAR(255) NULL,
    nombre_archivo VARCHAR(255) NULL,
    es_correcta BOOLEAN NULL,
    CONSTRAINT fk_rp_re FOREIGN KEY (respuesta_estudiante_id) REFERENCES respuestas_estudiante(id) ON DELETE CASCADE,
    CONSTRAINT fk_rp_est FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    CONSTRAINT fk_rp_preg FOREIGN KEY (pregunta_id) REFERENCES preguntas(id),
    CONSTRAINT fk_rp_opc FOREIGN KEY (opcion_id) REFERENCES opciones(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS asistencias (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    estudiante_id BIGINT NOT NULL,
    profesor_materia_id BIGINT NOT NULL,
    fecha DATE NOT NULL,
    estado VARCHAR(20) NOT NULL,
    tipo_excusa VARCHAR(255) NULL,
    observacion TEXT NULL,
    UNIQUE KEY uk_asist_pm_est_fecha (profesor_materia_id, estudiante_id, fecha),
    CONSTRAINT fk_asist_est FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    CONSTRAINT fk_asist_pm FOREIGN KEY (profesor_materia_id) REFERENCES profesor_materia(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS audit_logs (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    username VARCHAR(255) NOT NULL,
    action VARCHAR(255) NOT NULL,
    details TEXT NULL,
    timestamp DATETIME NOT NULL,
    INDEX idx_audit_timestamp (timestamp)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS bloques_horario (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    profesor_materia_id BIGINT NOT NULL,
    dia VARCHAR(10) NOT NULL,
    hora_inicio TIME NOT NULL,
    hora_fin TIME NOT NULL,
    aula VARCHAR(40) NULL,
    INDEX idx_bloque_asignacion (profesor_materia_id),
    INDEX idx_bloque_dia (dia),
    CONSTRAINT fk_bloque_pm FOREIGN KEY (profesor_materia_id) REFERENCES profesor_materia(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS calificaciones (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    estudiante_id BIGINT NOT NULL,
    actividad_id BIGINT NOT NULL,
    puntuacion DOUBLE NULL,
    comentarios VARCHAR(255) NULL,
    fecha_registro DATETIME NULL,
    CONSTRAINT fk_cal_est FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    CONSTRAINT fk_cal_act FOREIGN KEY (actividad_id) REFERENCES actividades(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS notificaciones (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    estudiante_id BIGINT NOT NULL,
    actividad_id BIGINT NULL,
    tipo VARCHAR(30) NULL,
    mensaje VARCHAR(255) NULL,
    leida BOOLEAN NOT NULL DEFAULT FALSE,
    fecha_creacion DATETIME NULL,
    CONSTRAINT fk_not_est FOREIGN KEY (estudiante_id) REFERENCES estudiantes(id),
    CONSTRAINT fk_not_act FOREIGN KEY (actividad_id) REFERENCES actividades(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS periodos_academicos (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    anio INT NOT NULL,
    numero INT NOT NULL,
    nombre VARCHAR(60) NOT NULL,
    fecha_inicio DATE NOT NULL,
    fecha_fin DATE NOT NULL,
    porcentaje INT NOT NULL,
    UNIQUE KEY uk_periodo_anio_num (anio, numero),
    INDEX idx_periodo_fechas (fecha_inicio, fecha_fin)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS recursos (
    id BIGINT PRIMARY KEY AUTO_INCREMENT,
    nombre VARCHAR(150) NOT NULL,
    descripcion VARCHAR(1000) NULL,
    tipo VARCHAR(255) NULL,
    url VARCHAR(255) NULL,
    nombre_archivo VARCHAR(255) NULL,
    tamano_bytes BIGINT NULL,
    profesor_materia_id BIGINT NOT NULL,
    fecha_subida DATETIME NOT NULL,
    INDEX idx_recursos_pm (profesor_materia_id),
    CONSTRAINT fk_rec_pm FOREIGN KEY (profesor_materia_id) REFERENCES profesor_materia(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
