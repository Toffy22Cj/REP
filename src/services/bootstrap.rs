use crate::db::DbPool;
use crate::error::AppResult;
use crate::extractors::cargar_usuario_por_identificacion;
use crate::models::{TipoActividad, TipoPregunta};
use crate::security::jwt::hash_password;
use crate::services::reportes::pdf_simple;
use crate::state::AppState;
use crate::{db_execute, db_fetch_all, db_fetch_optional};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, Weekday};
use rand::{Rng, RngCore, SeedableRng, rngs::StdRng};

pub const DEMO_PASSWORD: &str = "Demo12345";
pub const DEMO_PROFESOR_MARCADOR: &str = "1020304050";

/// Crea el usuario administrador inicial o regenera su contraseña provisional si aún no la cambió.
pub async fn inicializar_admin(state: &AppState) -> AppResult<()> {
    let ident = &state.config.admin_identificacion;
    let generada = state.config.admin_initial_password.is_none();
    let password = match &state.config.admin_initial_password {
        Some(p) => p.clone(),
        None => generar_contrasena_aleatoria(),
    };

    if let Some(existente) = cargar_usuario_por_identificacion(&state.db, ident).await? {
        if existente.debe_cambiar_contrasena && generada {
            let hash = hash_password(password.clone(), state.config.bcrypt_cost).await?;
            db_execute!(
                &state.db,
                r#"UPDATE usuarios SET "contraseña" = ? WHERE id = ?"#,
                hash,
                existente.id
            )?;
            state.primer_acceso.registrar(ident.clone(), password.clone());
            tracing::warn!(
                "Contraseña provisional regenerada para admin '{ident}': {password} (cámbiela al iniciar sesión)"
            );
        }
        return Ok(());
    }

    let hash = hash_password(password.clone(), state.config.bcrypt_cost).await?;
    let now = Local::now().naive_local();
    db_execute!(
        &state.db,
        r#"INSERT INTO usuarios (nombre, apellido, correo, identificacion, tipo_identificacion, "contraseña", rol, creado_en, activo, debe_cambiar_contrasena)
           VALUES ('Administrador', 'Sistema', 'admin@local.test', ?, 'CC', ?, 'ADMIN', ?, 1, ?)"#,
        ident,
        hash,
        now,
        generada
    )?;

    if generada {
        state.primer_acceso.registrar(ident.clone(), password.clone());
        tracing::warn!(
            "Administrador inicial creado -> usuario: '{ident}', contraseña provisional: {password}"
        );
    } else {
        tracing::info!("Administrador inicial '{ident}' creado con contraseña configurada.");
    }
    Ok(())
}

fn generar_contrasena_aleatoria() -> String {
    let mut bytes = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Siembra el colegio de demostración (idempotente, determinista con semilla 42).
pub async fn sembrar_demo_si_aplica(state: &AppState) -> AppResult<()> {
    if !state.config.seed_demo {
        return Ok(());
    }
    if cargar_usuario_por_identificacion(&state.db, DEMO_PROFESOR_MARCADOR)
        .await?
        .is_some()
    {
        tracing::info!("Datos de demostración ya presentes; omitiendo siembra.");
        return Ok(());
    }

    let mut rng = StdRng::seed_from_u64(42);
    let pass_hash = hash_password(DEMO_PASSWORD.to_string(), state.config.bcrypt_cost).await?;
    let db = &state.db;
    let hoy = Local::now().date_naive();
    let ahora = Local::now().naive_local();

    // 1. Periodos académicos (4 periodos de 25% que terminan en hoy + 45 días)
    let periodos_existentes = db_fetch_all!(db, "SELECT id FROM periodos_academicos LIMIT 1")?;
    if periodos_existentes.is_empty() {
        let mut fin = hoy + Duration::days(45);
        for n in (1..=4).rev() {
            let inicio = fin - Duration::days(89);
            db_execute!(
                db,
                "INSERT INTO periodos_academicos (anio, numero, nombre, fecha_inicio, fecha_fin, porcentaje)
                 VALUES (?, ?, ?, ?, ?, 25)",
                hoy.year(),
                n,
                format!("Periodo {n}"),
                inicio,
                fin
            )?;
            fin = inicio - Duration::days(1);
        }
    }

    // 2. Cursos
    let c10a = crear_o_buscar_curso(db, 10, "A").await?;
    let c11a = crear_o_buscar_curso(db, 11, "A").await?;

    // 3. Materias
    let mate = crear_o_buscar_materia(db, "Matemáticas").await?;
    let fisica = crear_o_buscar_materia(db, "Física").await?;
    let lengua = crear_o_buscar_materia(db, "Lengua Castellana").await?;
    let ingles = crear_o_buscar_materia(db, "Inglés").await?;
    let ciencias = crear_o_buscar_materia(db, "Ciencias Naturales").await?;

    // 4. Profesores
    let carlos = crear_profesor_demo(
        db,
        DEMO_PROFESOR_MARCADOR,
        "Carlos",
        "Ramírez",
        "carlos.ramirez",
        41,
        &pass_hash,
        hoy,
        ahora,
    )
    .await?;
    let laura = crear_profesor_demo(
        db,
        "1030405060",
        "Laura",
        "Gómez",
        "laura.gomez",
        35,
        &pass_hash,
        hoy,
        ahora,
    )
    .await?;
    let andres = crear_profesor_demo(
        db,
        "1040506070",
        "Andrés",
        "Torres",
        "andres.torres",
        29,
        &pass_hash,
        hoy,
        ahora,
    )
    .await?;

    // 5. Asignaciones
    let mate10 = asignar(db, carlos, mate, c10a).await?;
    let fisica10 = asignar(db, carlos, fisica, c10a).await?;
    let mate11 = asignar(db, carlos, mate, c11a).await?;
    let lengua10 = asignar(db, laura, lengua, c10a).await?;
    let lengua11 = asignar(db, laura, lengua, c11a).await?;
    let ingles11 = asignar(db, laura, ingles, c11a).await?;
    let ciencias10 = asignar(db, andres, ciencias, c10a).await?;

    // 6. Horario semanal (sin cruces)
    bloques(db, mate10, "Aula 101", "LXV", "07:00", "08:00").await?;
    bloques(db, fisica10, "Laboratorio", "MJ", "07:00", "08:00").await?;
    bloques(db, lengua10, "Aula 101", "LX", "08:00", "09:00").await?;
    bloques(db, ciencias10, "Laboratorio", "MJV", "08:00", "09:00").await?;
    bloques(db, mate11, "Aula 102", "LX", "09:00", "10:00").await?;
    bloques(db, lengua11, "Aula 102", "MJ", "09:00", "10:00").await?;
    bloques(db, ingles11, "Aula 102", "LV", "10:00", "11:00").await?;

    // 7. Estudiantes
    let mut e10 = Vec::new();
    for (ident, nom, ape, edad) in [
        ("1098765432", "Valentina", "Torres", 16),
        ("1098765433", "Mateo", "Rojas", 15),
        ("1098765434", "Sofía", "Herrera", 16),
        ("1098765435", "Samuel", "Castro", 15),
        ("1098765436", "Isabella", "Moreno", 16),
        ("1098765437", "Santiago", "Vargas", 15),
    ] {
        let id = crear_estudiante_demo(db, ident, nom, ape, edad, c10a, &pass_hash, ahora).await?;
        e10.push((id, nom.to_string()));
    }

    let mut e11 = Vec::new();
    for (ident, nom, ape, edad) in [
        ("1098765438", "Mariana", "López", 17),
        ("1098765439", "Daniel", "Pérez", 16),
        ("1098765440", "Gabriela", "Ruiz", 17),
        ("1098765441", "Nicolás", "Díaz", 17),
    ] {
        let id = crear_estudiante_demo(db, ident, nom, ape, edad, c11a, &pass_hash, ahora).await?;
        e11.push((id, nom.to_string()));
    }

    // 8. Actividades + Preguntas + Entregas
    // Matemáticas 10-A
    let quiz_derivadas = crear_actividad_demo(
        db,
        mate10,
        "Quiz: Derivadas",
        TipoActividad::Quiz,
        "Repaso de reglas de derivación",
        hoy + Duration::days(7),
        20,
        true,
        true,
        ahora,
    )
    .await?;
    let mut qd_pregs = Vec::new();
    qd_pregs.push(
        opcion_multiple(
            db,
            quiz_derivadas,
            "¿Cuál es la derivada de x²?",
            0,
            &["2x", "x", "x²/2", "2"],
        )
        .await?,
    );
    qd_pregs.push(
        opcion_multiple(
            db,
            quiz_derivadas,
            "¿Cuál es la derivada de una constante?",
            1,
            &["1", "0", "La misma constante"],
        )
        .await?,
    );
    qd_pregs.push(
        verdadero_falso(db, quiz_derivadas, "La derivada de sen(x) es cos(x).", true).await?,
    );
    entregar_demo(db, &mut rng, quiz_derivadas, hoy + Duration::days(7), 20, &qd_pregs, &e10[0], 1.0, None, None).await?;
    entregar_demo(db, &mut rng, quiz_derivadas, hoy + Duration::days(7), 20, &qd_pregs, &e10[1], 0.67, None, None).await?;
    entregar_demo(db, &mut rng, quiz_derivadas, hoy + Duration::days(7), 20, &qd_pregs, &e10[2], 0.33, None, None).await?;
    en_curso_demo(db, &mut rng, quiz_derivadas, &qd_pregs, &e10[3], 1).await?;

    let examen_funciones = crear_actividad_demo(
        db,
        mate10,
        "Examen parcial: Funciones",
        TipoActividad::Examen,
        "Primer parcial del periodo. Tiempo límite 60 minutos.",
        hoy - Duration::days(5),
        60,
        false,
        true,
        ahora,
    )
    .await?;
    let mut ef_pregs = Vec::new();
    ef_pregs.push(
        opcion_multiple(
            db,
            examen_funciones,
            "Si f(x) = 2x + 3, ¿cuánto vale f(2)?",
            2,
            &["5", "6", "7", "4"],
        )
        .await?,
    );
    ef_pregs.push(
        opcion_multiple(
            db,
            examen_funciones,
            "¿Qué tipo de función es f(x) = x²?",
            0,
            &["Cuadrática", "Lineal", "Exponencial"],
        )
        .await?,
    );
    ef_pregs.push(
        verdadero_falso(
            db,
            examen_funciones,
            "Toda función lineal tiene pendiente constante.",
            true,
        )
        .await?,
    );
    ef_pregs.push(
        abierta(
            db,
            examen_funciones,
            "Explique con sus palabras qué es el dominio de una función.",
        )
        .await?,
    );
    let aciertos_ef = [1.0, 0.67, 0.33, 1.0, 0.67, 0.0];
    for (i, est) in e10.iter().enumerate() {
        let (rev, obs) = match i {
            0 => (Some(carlos), Some("Excelente trabajo, respuesta abierta muy completa.")),
            5 => (Some(carlos), Some("Debe repasar el tema; asista a tutoría.")),
            _ => (None, None),
        };
        entregar_demo(
            db,
            &mut rng,
            examen_funciones,
            hoy - Duration::days(5),
            60,
            &ef_pregs,
            est,
            aciertos_ef[i],
            rev,
            obs,
        )
        .await?;
    }

    let taller_limites = crear_actividad_demo(
        db,
        mate10,
        "Taller: Límites",
        TipoActividad::Taller,
        "Resuelva y justifique. Se revisa manualmente.",
        hoy + Duration::days(3),
        45,
        true,
        true,
        ahora,
    )
    .await?;
    let mut tl_pregs = Vec::new();
    tl_pregs.push(
        opcion_multiple(
            db,
            taller_limites,
            "lim x→2 de (x² − 4)/(x − 2) es:",
            1,
            &["0", "4", "No existe"],
        )
        .await?,
    );
    tl_pregs.push(
        abierta(
            db,
            taller_limites,
            "Describa un ejemplo de límite que no exista y explique por qué.",
        )
        .await?,
    );
    entregar_demo(db, &mut rng, taller_limites, hoy + Duration::days(3), 45, &tl_pregs, &e10[0], 1.0, None, None).await?;
    entregar_demo(db, &mut rng, taller_limites, hoy + Duration::days(3), 45, &tl_pregs, &e10[4], 0.0, None, None).await?;
    entregar_demo(
        db,
        &mut rng,
        taller_limites,
        hoy + Duration::days(3),
        45,
        &tl_pregs,
        &e10[2],
        1.0,
        Some(carlos),
        Some("Buen ejemplo con funciones a trozos."),
    )
    .await?;

    let quiz_trigo = crear_actividad_demo(
        db,
        mate10,
        "Quiz: Trigonometría",
        TipoActividad::Quiz,
        "Observe la figura antes de responder.",
        hoy + Duration::days(14),
        15,
        false,
        true,
        ahora,
    )
    .await?;
    let p_img = opcion_multiple(
        db,
        quiz_trigo,
        "Observe el triángulo de la figura: ¿cuánto mide la hipotenusa?",
        1,
        &["4", "5", "7", "12"],
    )
    .await?;
    adjuntar_imagen_demo(state, p_img.id, "triangulo-3-4-5.png").await?;

    let inactiva = crear_actividad_demo(
        db,
        mate10,
        "Borrador: Integrales",
        TipoActividad::Quiz,
        "Actividad aún no publicada",
        hoy + Duration::days(30),
        20,
        false,
        false,
        ahora,
    )
    .await?;
    opcion_multiple(db, inactiva, "∫ 2x dx =", 0, &["x² + C", "2 + C", "x + C"]).await?;

    // Física 10-A
    let cinematica = crear_actividad_demo(
        db,
        fisica10,
        "Taller: Cinemática",
        TipoActividad::Taller,
        "Movimiento rectilíneo uniforme",
        hoy + Duration::days(5),
        40,
        true,
        true,
        ahora,
    )
    .await?;
    let mut cin_pregs = Vec::new();
    let p_graf = opcion_multiple(
        db,
        cinematica,
        "Según la gráfica, ¿qué tipo de movimiento representa?",
        0,
        &["Uniforme", "Acelerado", "En reposo"],
    )
    .await?;
    adjuntar_imagen_demo(state, p_graf.id, "grafica-posicion-tiempo.png").await?;
    cin_pregs.push(p_graf);
    cin_pregs.push(verdadero_falso(db, cinematica, "En el MRU la velocidad es constante.", true).await?);
    cin_pregs.push(abierta(db, cinematica, "¿Qué diferencia hay entre rapidez y velocidad?").await?);
    entregar_demo(db, &mut rng, cinematica, hoy + Duration::days(5), 40, &cin_pregs, &e10[1], 1.0, None, None).await?;
    en_curso_demo(db, &mut rng, cinematica, &cin_pregs, &e10[5], 1).await?;

    // Matemáticas 11-A
    let probabilidad = crear_actividad_demo(
        db,
        mate11,
        "Examen: Probabilidad",
        TipoActividad::Examen,
        "Probabilidad clásica y condicional",
        hoy - Duration::days(2),
        50,
        false,
        true,
        ahora,
    )
    .await?;
    let mut prob_pregs = Vec::new();
    prob_pregs.push(
        opcion_multiple(
            db,
            probabilidad,
            "Probabilidad de obtener cara al lanzar una moneda:",
            0,
            &["1/2", "1/3", "1"],
        )
        .await?,
    );
    prob_pregs.push(
        opcion_multiple(
            db,
            probabilidad,
            "Al lanzar un dado, P(número par) =",
            2,
            &["1/6", "1/3", "1/2"],
        )
        .await?,
    );
    let aciertos_prob = [1.0, 0.5, 1.0, 0.0];
    for (i, est) in e11.iter().enumerate() {
        entregar_demo(
            db,
            &mut rng,
            probabilidad,
            hoy - Duration::days(2),
            50,
            &prob_pregs,
            est,
            aciertos_prob[i],
            None,
            None,
        )
        .await?;
    }

    // Lengua 11-A y 10-A, Inglés 11-A
    let comprension = crear_actividad_demo(
        db,
        lengua11,
        "Examen: Comprensión lectora",
        TipoActividad::Examen,
        "Lea el texto del material de estudio antes de responder.",
        hoy + Duration::days(2),
        60,
        false,
        true,
        ahora,
    )
    .await?;
    let mut comp_pregs = Vec::new();
    comp_pregs.push(
        opcion_multiple(
            db,
            comprension,
            "La idea principal de un texto es:",
            0,
            &[
                "El tema central que desarrolla el autor",
                "La primera oración",
                "El título",
            ],
        )
        .await?,
    );
    comp_pregs.push(abierta(db, comprension, "Resuma en tres líneas el texto leído.").await?);
    entregar_demo(db, &mut rng, comprension, hoy + Duration::days(2), 60, &comp_pregs, &e11[0], 1.0, Some(laura), Some("Muy buen resumen.")).await?;
    entregar_demo(db, &mut rng, comprension, hoy + Duration::days(2), 60, &comp_pregs, &e11[1], 1.0, None, None).await?;
    en_curso_demo(db, &mut rng, comprension, &comp_pregs, &e11[2], 1).await?;

    let ortografia = crear_actividad_demo(
        db,
        lengua10,
        "Quiz: Ortografía",
        TipoActividad::Quiz,
        "Uso de tildes y signos de puntuación",
        hoy + Duration::days(10),
        15,
        true,
        true,
        ahora,
    )
    .await?;
    opcion_multiple(db, ortografia, "¿Cuál palabra está bien escrita?", 1, &["Arbol", "Árbol", "Arból"]).await?;
    verdadero_falso(db, ortografia, "Las palabras agudas terminadas en vocal llevan tilde.", true).await?;

    let reading = crear_actividad_demo(
        db,
        ingles11,
        "Quiz: Reading comprehension",
        TipoActividad::Quiz,
        "Short text about daily routines",
        hoy + Duration::days(6),
        20,
        true,
        true,
        ahora,
    )
    .await?;
    opcion_multiple(db, reading, "'She goes to school' is in the...", 0, &["Present simple", "Past simple", "Future"]).await?;

    // Ciencias 10-A
    let celula = crear_actividad_demo(
        db,
        ciencias10,
        "Taller: La célula",
        TipoActividad::Taller,
        "Partes de la célula animal y vegetal",
        hoy - Duration::days(1),
        30,
        false,
        true,
        ahora,
    )
    .await?;
    let mut cel_pregs = Vec::new();
    cel_pregs.push(
        opcion_multiple(
            db,
            celula,
            "¿Qué organelo realiza la fotosíntesis?",
            2,
            &["Mitocondria", "Núcleo", "Cloroplasto"],
        )
        .await?,
    );
    cel_pregs.push(verdadero_falso(db, celula, "Las células animales tienen pared celular.", false).await?);
    entregar_demo(
        db,
        &mut rng,
        celula,
        hoy - Duration::days(1),
        30,
        &cel_pregs,
        &e10[0],
        0.5,
        Some(andres),
        Some("Revise la diferencia entre célula animal y vegetal."),
    )
    .await?;

    // 9. Materiales de estudio (5 archivos)
    guardar_material_demo(
        state,
        &mut rng,
        mate10,
        "Guía de derivadas",
        Some("Reglas básicas con ejemplos resueltos."),
        "guia-derivadas.pdf",
        &pdf_simple("Guía de derivadas", "Regla de la potencia: d/dx x^n = n x^(n-1)"),
    )
    .await?;
    guardar_material_demo(
        state,
        &mut rng,
        mate10,
        "Mapa conceptual: funciones",
        Some("Resumen visual de los tipos de funciones."),
        "mapa-funciones.png",
        MINIMAL_PNG,
    )
    .await?;
    guardar_material_demo(
        state,
        &mut rng,
        fisica10,
        "Fórmulas de cinemática",
        None,
        "formulas-cinematica.txt",
        b"v = d / t\na = (vf - vi) / t\nd = vi*t + (a*t^2)/2\n",
    )
    .await?;
    guardar_material_demo(
        state,
        &mut rng,
        lengua11,
        "Texto para comprensión lectora",
        Some("Leer antes del examen."),
        "texto-lectura.txt",
        "La lectura es una de las herramientas más poderosas para aprender...\n".as_bytes(),
    )
    .await?;
    guardar_material_demo(
        state,
        &mut rng,
        ciencias10,
        "Diagrama de la célula",
        Some("Célula animal y vegetal."),
        "celula.png",
        MINIMAL_PNG,
    )
    .await?;

    // 10. Asistencia última semana
    asistencia_semana(db, &mut rng, mate10, &e10, hoy).await?;
    asistencia_semana(db, &mut rng, lengua11, &e11, hoy).await?;

    // Compactar WAL tras la siembra masiva inicial
    db.checkpoint().await;

    tracing::warn!(
        "Datos de demostración creados (contraseña: {DEMO_PASSWORD}; profesores: 1020304050, 1030405060, 1040506070)"
    );
    Ok(())
}

/// PNG válido mínimo 1x1 RGB (67 bytes, estándar PNG con CRC correcto).
pub const MINIMAL_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
    0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
    0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
    0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
    0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

struct PreguntaSeed {
    id: i64,
    tipo: TipoPregunta,
    opciones: Vec<(i64, bool)>,
}

async fn crear_o_buscar_curso(db: &DbPool, grado: i32, grupo: &str) -> AppResult<i64> {
    if let Some(r) = db_fetch_optional!(
        db,
        "SELECT id FROM cursos WHERE grado = ? AND grupo = ?",
        grado,
        grupo
    )? {
        return Ok(r.get_i64("id"));
    }
    let res = db_execute!(
        db,
        "INSERT INTO cursos (grado, grupo) VALUES (?, ?)",
        grado,
        grupo
    )?;
    Ok(res.last_insert_id)
}

async fn crear_o_buscar_materia(db: &DbPool, nombre: &str) -> AppResult<i64> {
    if let Some(r) = db_fetch_optional!(db, "SELECT id FROM materias WHERE nombre = ?", nombre)? {
        return Ok(r.get_i64("id"));
    }
    let res = db_execute!(db, "INSERT INTO materias (nombre) VALUES (?)", nombre)?;
    Ok(res.last_insert_id)
}

#[allow(clippy::too_many_arguments)]
async fn crear_profesor_demo(
    db: &DbPool,
    ident: &str,
    nombre: &str,
    apellido: &str,
    correo_pref: &str,
    edad: i32,
    pass_hash: &str,
    hoy: NaiveDate,
    ahora: NaiveDateTime,
) -> AppResult<i64> {
    let correo = format!("{}@demo.rep.edu", sin_tildes(correo_pref));
    let fecha_ingreso = hoy - Duration::days(730);
    let res = db_execute!(
        db,
        r#"INSERT INTO usuarios (nombre, apellido, correo, identificacion, tipo_identificacion, "contraseña", rol, edad, creado_en, fecha_ingreso, activo, debe_cambiar_contrasena)
           VALUES (?, ?, ?, ?, 'CC', ?, 'PROFESOR', ?, ?, ?, 1, 0)"#,
        nombre,
        apellido,
        correo,
        ident,
        pass_hash,
        edad,
        ahora,
        fecha_ingreso
    )?;
    let id = res.last_insert_id;
    db_execute!(
        db,
        "INSERT INTO profesores (id, edad, fecha_ingreso, estado) VALUES (?, ?, ?, 'activo')",
        id,
        edad,
        fecha_ingreso
    )?;
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
async fn crear_estudiante_demo(
    db: &DbPool,
    ident: &str,
    nombre: &str,
    apellido: &str,
    edad: i32,
    curso_id: i64,
    pass_hash: &str,
    ahora: NaiveDateTime,
) -> AppResult<i64> {
    let correo = format!(
        "{}.{}@demo.rep.edu",
        sin_tildes(&nombre.to_lowercase()),
        sin_tildes(&apellido.to_lowercase())
    );
    let res = db_execute!(
        db,
        r#"INSERT INTO usuarios (nombre, apellido, correo, identificacion, tipo_identificacion, "contraseña", rol, edad, creado_en, activo, debe_cambiar_contrasena)
           VALUES (?, ?, ?, ?, 'TI', ?, 'ESTUDIANTE', ?, ?, 1, 0)"#,
        nombre,
        apellido,
        correo,
        ident,
        pass_hash,
        edad,
        ahora
    )?;
    let id = res.last_insert_id;
    db_execute!(
        db,
        "INSERT INTO estudiantes (id, curso_id, estado, edad) VALUES (?, ?, 'activo', ?)",
        id,
        curso_id,
        edad
    )?;
    Ok(id)
}

async fn asignar(db: &DbPool, prof: i64, mat: i64, curso: i64) -> AppResult<i64> {
    let res = db_execute!(
        db,
        "INSERT INTO profesor_materia (profesor_id, materia_id, curso_id) VALUES (?, ?, ?)",
        prof,
        mat,
        curso
    )?;
    Ok(res.last_insert_id)
}

async fn bloques(
    db: &DbPool,
    pm_id: i64,
    aula: &str,
    dias: &str,
    inicio: &str,
    fin: &str,
) -> AppResult<()> {
    let h_ini = NaiveTime::parse_from_str(inicio, "%H:%M").unwrap();
    let h_fin = NaiveTime::parse_from_str(fin, "%H:%M").unwrap();
    for ch in dias.chars() {
        let dia_str = match ch {
            'L' => "MONDAY",
            'M' => "TUESDAY",
            'X' => "WEDNESDAY",
            'J' => "THURSDAY",
            'V' => "FRIDAY",
            'S' => "SATURDAY",
            'D' => "SUNDAY",
            _ => continue,
        };
        db_execute!(
            db,
            "INSERT INTO bloques_horario (profesor_materia_id, dia, hora_inicio, hora_fin, aula)
             VALUES (?, ?, ?, ?, ?)",
            pm_id,
            dia_str,
            h_ini,
            h_fin,
            aula
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn crear_actividad_demo(
    db: &DbPool,
    pm_id: i64,
    titulo: &str,
    tipo: TipoActividad,
    descripcion: &str,
    entrega: NaiveDate,
    duracion: i32,
    reintentos: bool,
    activa: bool,
    ahora: NaiveDateTime,
) -> AppResult<i64> {
    let creacion = ahora - Duration::days(10);
    let hora_entrega = NaiveTime::from_hms_opt(23, 59, 0).unwrap();
    let res = db_execute!(
        db,
        "INSERT INTO actividades (titulo, tipo, descripcion, fecha_entrega, hora_entrega, duracion_minutos, profesor_materia_id, fecha_creacion, permitir_reintentos, mostrar_respuestas, activa)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?)",
        titulo,
        tipo.as_upper(),
        descripcion,
        entrega,
        hora_entrega,
        duracion,
        pm_id,
        creacion,
        reintentos,
        activa
    )?;
    Ok(res.last_insert_id)
}

async fn opcion_multiple(
    db: &DbPool,
    act_id: i64,
    enunciado: &str,
    correcta_idx: usize,
    opciones: &[&str],
) -> AppResult<PreguntaSeed> {
    let res = db_execute!(
        db,
        "INSERT INTO preguntas (actividad_id, enunciado, tipo) VALUES (?, ?, 'OPCION_MULTIPLE')",
        act_id,
        enunciado
    )?;
    let pid = res.last_insert_id;
    let mut ops = Vec::new();
    for (i, txt) in opciones.iter().enumerate() {
        let es_ok = i == correcta_idx;
        let or = db_execute!(
            db,
            "INSERT INTO opciones (pregunta_id, texto, es_correcta, tiene_archivo) VALUES (?, ?, ?, 0)",
            pid,
            *txt,
            es_ok
        )?;
        ops.push((or.last_insert_id, es_ok));
    }
    Ok(PreguntaSeed {
        id: pid,
        tipo: TipoPregunta::OpcionMultiple,
        opciones: ops,
    })
}

async fn verdadero_falso(
    db: &DbPool,
    act_id: i64,
    enunciado: &str,
    es_verdadero: bool,
) -> AppResult<PreguntaSeed> {
    let res = db_execute!(
        db,
        "INSERT INTO preguntas (actividad_id, enunciado, tipo) VALUES (?, ?, 'VERDADERO_FALSO')",
        act_id,
        enunciado
    )?;
    let pid = res.last_insert_id;
    let mut ops = Vec::new();
    for (txt, ok) in [("Verdadero", es_verdadero), ("Falso", !es_verdadero)] {
        let or = db_execute!(
            db,
            "INSERT INTO opciones (pregunta_id, texto, es_correcta, tiene_archivo) VALUES (?, ?, ?, 0)",
            pid,
            txt,
            ok
        )?;
        ops.push((or.last_insert_id, ok));
    }
    Ok(PreguntaSeed {
        id: pid,
        tipo: TipoPregunta::VerdaderoFalso,
        opciones: ops,
    })
}

async fn abierta(db: &DbPool, act_id: i64, enunciado: &str) -> AppResult<PreguntaSeed> {
    let res = db_execute!(
        db,
        "INSERT INTO preguntas (actividad_id, enunciado, tipo) VALUES (?, ?, 'RESPUESTA_ABIERTA')",
        act_id,
        enunciado
    )?;
    Ok(PreguntaSeed {
        id: res.last_insert_id,
        tipo: TipoPregunta::RespuestaAbierta,
        opciones: Vec::new(),
    })
}

async fn adjuntar_imagen_demo(state: &AppState, pregunta_id: i64, nombre: &str) -> AppResult<()> {
    let g = state
        .almacenamiento
        .guardar("preguntas", Some(nombre), MINIMAL_PNG)
        .await?;
    db_execute!(
        &state.db,
        "UPDATE preguntas SET archivo_url = ?, archivo_tipo = ?, nombre_archivo = ? WHERE id = ?",
        g.ruta_relativa,
        g.tipo_contenido,
        g.nombre_original,
        pregunta_id
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn entregar_demo(
    db: &DbPool,
    rng: &mut StdRng,
    act_id: i64,
    fecha_entrega_act: NaiveDate,
    duracion_act: i32,
    preguntas: &[PreguntaSeed],
    estudiante: &(i64, String),
    proporcion: f64,
    revisor: Option<i64>,
    observaciones: Option<&str>,
) -> AppResult<()> {
    let now = Local::now().naive_local();
    let limite = fecha_entrega_act.and_hms_opt(23, 59, 0).unwrap();
    let inicio = if limite < now {
        limite - Duration::days(1)
    } else {
        now - Duration::days(1 + rng.gen_range(0..3))
    };
    let mins = 5 + rng.gen_range(0..std::cmp::max(1, duracion_act - 5));
    let entrega = inicio + Duration::minutes(mins as i64);

    let objetivas = preguntas
        .iter()
        .filter(|p| p.tipo != TipoPregunta::RespuestaAbierta)
        .count();
    let aciertos_objetivo = (objetivas as f64 * proporcion + 0.5).floor() as usize;
    let mut aciertos = 0usize;

    let mut nota = if objetivas == 0 {
        0.0f32
    } else {
        let count = std::cmp::min(aciertos_objetivo, objetivas);
        ((count as f64 * 50.0 / objetivas as f64 + 0.5).floor() / 10.0) as f32
    };
    if revisor.is_some() {
        nota = (nota + 0.5).min(5.0);
    }

    let re_res = db_execute!(
        db,
        "INSERT INTO respuestas_estudiante (estudiante_id, actividad_id, nota, entregado, fecha_inicio, fecha_entrega, duracion_minutos, observaciones, calificado_por)
         VALUES (?, ?, ?, 1, ?, ?, ?, ?, ?)",
        estudiante.0,
        act_id,
        nota as f64,
        inicio,
        entrega,
        mins,
        observaciones,
        revisor
    )?;
    let re_id = re_res.last_insert_id;

    for p in preguntas {
        if p.tipo == TipoPregunta::RespuestaAbierta {
            let txt = format!("Respuesta de {}: desarrollo propio del tema.", estudiante.1);
            db_execute!(
                db,
                "INSERT INTO respuestas_pregunta (respuesta_estudiante_id, estudiante_id, pregunta_id, respuesta_abierta)
                 VALUES (?, ?, ?, ?)",
                re_id,
                estudiante.0,
                p.id,
                txt
            )?;
        } else {
            let correcta = aciertos < aciertos_objetivo;
            if correcta {
                aciertos += 1;
            }
            let elegida = p
                .opciones
                .iter()
                .find(|(_, ok)| *ok == correcta)
                .map(|(oid, _)| *oid);
            db_execute!(
                db,
                "INSERT INTO respuestas_pregunta (respuesta_estudiante_id, estudiante_id, pregunta_id, opcion_id, es_correcta)
                 VALUES (?, ?, ?, ?, ?)",
                re_id,
                estudiante.0,
                p.id,
                elegida,
                correcta
            )?;
        }
    }
    Ok(())
}

async fn en_curso_demo(
    db: &DbPool,
    rng: &mut StdRng,
    act_id: i64,
    preguntas: &[PreguntaSeed],
    estudiante: &(i64, String),
    respondidas: usize,
) -> AppResult<()> {
    let inicio = Local::now().naive_local() - Duration::minutes(8);
    let re_res = db_execute!(
        db,
        "INSERT INTO respuestas_estudiante (estudiante_id, actividad_id, entregado, fecha_inicio)
         VALUES (?, ?, 0, ?)",
        estudiante.0,
        act_id,
        inicio
    )?;
    let re_id = re_res.last_insert_id;

    for p in preguntas.iter().take(respondidas) {
        if p.tipo == TipoPregunta::RespuestaAbierta {
            db_execute!(
                db,
                "INSERT INTO respuestas_pregunta (respuesta_estudiante_id, estudiante_id, pregunta_id, respuesta_abierta)
                 VALUES (?, ?, ?, 'Borrador sin terminar…')",
                re_id,
                estudiante.0,
                p.id
            )?;
        } else {
            let correcta = rng.gen_bool(0.5);
            let elegida = p
                .opciones
                .iter()
                .find(|(_, ok)| *ok == correcta)
                .map(|(oid, _)| *oid);
            db_execute!(
                db,
                "INSERT INTO respuestas_pregunta (respuesta_estudiante_id, estudiante_id, pregunta_id, opcion_id, es_correcta)
                 VALUES (?, ?, ?, ?, ?)",
                re_id,
                estudiante.0,
                p.id,
                elegida,
                correcta
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn guardar_material_demo(
    state: &AppState,
    rng: &mut StdRng,
    pm_id: i64,
    titulo: &str,
    descripcion: Option<&str>,
    archivo: &str,
    contenido: &[u8],
) -> AppResult<()> {
    let g = state
        .almacenamiento
        .guardar("material", Some(archivo), contenido)
        .await?;
    let fecha = Local::now().naive_local() - Duration::days(rng.gen_range(0..10));
    db_execute!(
        &state.db,
        "INSERT INTO recursos (nombre, descripcion, tipo, url, nombre_archivo, tamano_bytes, profesor_materia_id, fecha_subida)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        titulo,
        descripcion,
        g.tipo_contenido,
        g.ruta_relativa,
        g.nombre_original,
        g.tamano_bytes,
        pm_id,
        fecha
    )?;
    Ok(())
}

async fn asistencia_semana(
    db: &DbPool,
    rng: &mut StdRng,
    pm_id: i64,
    estudiantes: &[(i64, String)],
    hoy: NaiveDate,
) -> AppResult<()> {
    for d in 1..=7 {
        let fecha = hoy - Duration::days(d);
        if matches!(fecha.weekday(), Weekday::Sat | Weekday::Sun) {
            continue;
        }
        for (est_id, _) in estudiantes {
            let dado: u32 = rng.gen_range(0..10);
            let (estado, tipo_exc, obs) = if dado < 8 {
                ("PRESENTE", None, None)
            } else if dado == 8 {
                ("EXCUSA", Some("MEDICA"), Some("Presentó incapacidad médica"))
            } else {
                ("NO_INGRESO", None, None)
            };
            db_execute!(
                db,
                "INSERT INTO asistencias (estudiante_id, profesor_materia_id, fecha, estado, tipo_excusa, observacion)
                 VALUES (?, ?, ?, ?, ?, ?)",
                *est_id,
                pm_id,
                fecha,
                estado,
                tipo_exc,
                obs
            )?;
        }
    }
    Ok(())
}

fn sin_tildes(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'á' => 'a',
            'é' => 'e',
            'í' => 'i',
            'ó' => 'o',
            'ú' | 'ü' => 'u',
            'ñ' => 'n',
            'Á' => 'A',
            'É' => 'E',
            'Í' => 'I',
            'Ó' => 'O',
            'Ú' | 'Ü' => 'U',
            'Ñ' => 'N',
            other => other,
        })
        .collect()
}
