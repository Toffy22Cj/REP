use crate::db::DbPool;
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{EstadoNota, PeriodoAcademico, TipoActividad};
use crate::services::politica::{desempeno_decreto_1290, redondear_nota};
use crate::{db_fetch_all, db_fetch_optional};
use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotaActividad {
    pub actividad_id: i64,
    pub titulo: String,
    pub tipo: String,
    pub fecha_entrega: Option<NaiveDate>,
    pub estado: EstadoNota,
    pub nota: Option<f32>,
    pub observaciones: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumenAsistencia {
    pub presentes: i64,
    pub ausencias: i64,
    pub excusas: i64,
    pub retardos: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotaPeriodo {
    pub periodo_id: i64,
    pub nombre: String,
    pub porcentaje: i32,
    pub promedio: Option<f32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodoResumen {
    pub id: i64,
    pub nombre: String,
    pub porcentaje: i32,
    pub fecha_inicio: NaiveDate,
    pub fecha_fin: NaiveDate,
}

impl From<&PeriodoAcademico> for PeriodoResumen {
    fn from(p: &PeriodoAcademico) -> Self {
        Self {
            id: p.id,
            nombre: p.nombre.clone(),
            porcentaje: p.porcentaje,
            fecha_inicio: p.fecha_inicio,
            fecha_fin: p.fecha_fin,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotasMateria {
    pub materia_id: i64,
    pub materia: String,
    pub profesor: String,
    pub promedio: Option<f32>,
    pub desempeno: Option<String>,
    pub aprobada: Option<bool>,
    pub calificadas: i32,
    pub pendientes: i32,
    pub asistencia: ResumenAsistencia,
    pub actividades: Vec<NotaActividad>,
    pub periodos: Vec<NotaPeriodo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Boletin {
    pub estudiante_id: i64,
    pub estudiante: String,
    pub identificacion: String,
    pub curso: String,
    pub generado_en: NaiveDateTime,
    pub nota_minima_aprobatoria: f32,
    pub promedio_general: Option<f32>,
    pub desempeno_general: Option<String>,
    pub materias_aprobadas: i32,
    pub materias_reprobadas: i32,
    pub materias: Vec<NotasMateria>,
    pub periodo: Option<PeriodoResumen>,
    pub periodos: Vec<PeriodoResumen>,
    pub ponderado: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnaActividad {
    pub actividad_id: i64,
    pub titulo: String,
    pub tipo: String,
    pub fecha_entrega: Option<NaiveDate>,
    pub promedio: Option<f32>,
    pub entregas: i32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CeldaNota {
    pub actividad_id: i64,
    pub estado: EstadoNota,
    pub nota: Option<f32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilaEstudiante {
    pub estudiante_id: i64,
    pub estudiante: String,
    pub identificacion: String,
    pub notas: Vec<CeldaNota>,
    pub promedio: Option<f32>,
    pub desempeno: Option<String>,
    pub aprobada: Option<bool>,
    pub ausencias: i64,
    pub periodos: Vec<NotaPeriodo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Planilla {
    pub curso_id: i64,
    pub curso: String,
    pub materia_id: i64,
    pub materia: String,
    pub generado_en: NaiveDateTime,
    pub nota_minima_aprobatoria: f32,
    pub actividades: Vec<ColumnaActividad>,
    pub estudiantes: Vec<FilaEstudiante>,
    pub promedio_curso: Option<f32>,
    pub aprobados: i32,
    pub reprobados: i32,
    pub periodo: Option<PeriodoResumen>,
    pub periodos: Vec<PeriodoResumen>,
    pub ponderado: bool,
}

/// Resuelve los periodos del año lectivo vigente para una fecha dada.
pub async fn periodos_anio_vigente(db: &DbPool, hoy: NaiveDate) -> AppResult<Vec<PeriodoAcademico>> {
    let todos = listar_todos_periodos(db).await?;
    if todos.is_empty() {
        return Ok(Vec::new());
    }
    let anio = todos
        .iter()
        .find(|p| p.contiene(Some(hoy)))
        .or_else(|| todos.iter().find(|p| p.fecha_inicio <= hoy))
        .unwrap_or(&todos[0])
        .anio;
    let mut del_anio: Vec<PeriodoAcademico> =
        todos.into_iter().filter(|p| p.anio == anio).collect();
    del_anio.sort_by_key(|p| p.numero);
    Ok(del_anio)
}

pub async fn listar_todos_periodos(db: &DbPool) -> AppResult<Vec<PeriodoAcademico>> {
    let rows = db_fetch_all!(
        db,
        "SELECT id, anio, numero, nombre, fecha_inicio, fecha_fin, porcentaje
         FROM periodos_academicos
         ORDER BY anio DESC, numero ASC"
    )?;
    Ok(rows
        .into_iter()
        .map(|r| PeriodoAcademico {
            id: r.get_i64("id"),
            anio: r.get_i32("anio"),
            numero: r.get_i32("numero"),
            nombre: r.get_string("nombre"),
            fecha_inicio: r.get_date("fecha_inicio"),
            fecha_fin: r.get_date("fecha_fin"),
            porcentaje: r.get_i32("porcentaje"),
        })
        .collect())
}

struct Alcance {
    periodo: Option<PeriodoAcademico>,
    anio: Vec<PeriodoAcademico>,
    ponderado: bool,
}

impl Alcance {
    fn incluye(&self, fecha_entrega: Option<NaiveDate>) -> bool {
        if let Some(ref p) = self.periodo {
            return p.contiene(fecha_entrega);
        }
        if self.anio.is_empty() {
            return true;
        }
        self.anio.iter().any(|p| p.contiene(fecha_entrega))
    }
}

async fn resolver_alcance(db: &DbPool, periodo_id: Option<i64>) -> AppResult<Alcance> {
    if let Some(pid) = periodo_id {
        let r = db_fetch_optional!(
            db,
            "SELECT id, anio, numero, nombre, fecha_inicio, fecha_fin, porcentaje
             FROM periodos_academicos WHERE id = ?",
            pid
        )?
        .ok_or_else(|| AppError::not_found_id(ErrorCode::PERIODO_NO_ENCONTRADO, pid))?;
        let p = PeriodoAcademico {
            id: r.get_i64("id"),
            anio: r.get_i32("anio"),
            numero: r.get_i32("numero"),
            nombre: r.get_string("nombre"),
            fecha_inicio: r.get_date("fecha_inicio"),
            fecha_fin: r.get_date("fecha_fin"),
            porcentaje: r.get_i32("porcentaje"),
        };
        let rows_anio = db_fetch_all!(
            db,
            "SELECT id, anio, numero, nombre, fecha_inicio, fecha_fin, porcentaje
             FROM periodos_academicos WHERE anio = ? ORDER BY numero ASC",
            p.anio
        )?;
        let anio = rows_anio
            .into_iter()
            .map(|row| PeriodoAcademico {
                id: row.get_i64("id"),
                anio: row.get_i32("anio"),
                numero: row.get_i32("numero"),
                nombre: row.get_string("nombre"),
                fecha_inicio: row.get_date("fecha_inicio"),
                fecha_fin: row.get_date("fecha_fin"),
                porcentaje: row.get_i32("porcentaje"),
            })
            .collect();
        Ok(Alcance {
            periodo: Some(p),
            anio,
            ponderado: false,
        })
    } else {
        let anio = periodos_anio_vigente(db, Local::now().date_naive()).await?;
        let ponderado = !anio.is_empty();
        Ok(Alcance {
            periodo: None,
            anio,
            ponderado,
        })
    }
}

#[derive(Clone)]
struct ActRow {
    id: i64,
    titulo: String,
    tipo_upper: String,
    fecha_entrega: Option<NaiveDate>,
    hora_entrega: NaiveTime,
    materia_id: i64,
    tiene_abierta: bool,
}

impl ActRow {
    fn fecha_hora_entrega(&self) -> Option<NaiveDateTime> {
        self.fecha_entrega.map(|d| d.and_time(self.hora_entrega))
    }
}

#[derive(Clone)]
struct RespRow {
    estudiante_id: i64,
    actividad_id: i64,
    nota: Option<f32>,
    entregado: bool,
    calificado_por: Option<i64>,
    observaciones: Option<String>,
}

fn clasificar_estado(
    act: &ActRow,
    resp: Option<&RespRow>,
    ahora: NaiveDateTime,
) -> EstadoNota {
    if let Some(r) = resp
        && r.entregado {
            if act.tiene_abierta && r.calificado_por.is_none() {
                return EstadoNota::Entregada;
            }
            return EstadoNota::Calificada;
        }
    if let Some(limite) = act.fecha_hora_entrega()
        && ahora > limite {
            return EstadoNota::Vencida;
        }
    if resp.is_some() {
        EstadoNota::EnCurso
    } else {
        EstadoNota::Pendiente
    }
}

fn promedio_simple(notas: &[f32]) -> Option<f32> {
    if notas.is_empty() {
        return None;
    }
    let sum: f64 = notas.iter().map(|&n| n as f64).sum();
    redondear_nota(Some(sum / notas.len() as f64))
}

fn calcular_promedio_en_alcance(
    alcance: &Alcance,
    items: &[(Option<NaiveDate>, Option<f32>)],
) -> (Option<f32>, Vec<NotaPeriodo>) {
    if !alcance.ponderado {
        let vals: Vec<f32> = items.iter().filter_map(|(_, n)| *n).collect();
        return (promedio_simple(&vals), Vec::new());
    }

    let mut por_periodo = Vec::with_capacity(alcance.anio.len());
    let mut suma_pond = 0.0f64;
    let mut pesos = 0i64;

    for p in &alcance.anio {
        let del_periodo: Vec<f32> = items
            .iter()
            .filter(|(f, _)| p.contiene(*f))
            .filter_map(|(_, n)| *n)
            .collect();
        let prom_p = promedio_simple(&del_periodo);
        por_periodo.push(NotaPeriodo {
            periodo_id: p.id,
            nombre: p.nombre.clone(),
            porcentaje: p.porcentaje,
            promedio: prom_p,
        });
        if let Some(val) = prom_p {
            suma_pond += val as f64 * p.porcentaje as f64;
            pesos += p.porcentaje as i64;
        }
    }

    let final_prom = if pesos == 0 {
        None
    } else {
        redondear_nota(Some(suma_pond / pesos as f64))
    };
    (final_prom, por_periodo)
}

/// Genera el boletín completo de un estudiante usando solo 4 consultas SQL en lote (cero N+1).
pub async fn generar_boletin(
    db: &DbPool,
    estudiante_id: i64,
    periodo_id: Option<i64>,
    nota_minima: f32,
    vencidas_cuentan_cero: bool,
) -> AppResult<Boletin> {
    let est_row = db_fetch_optional!(
        db,
        "SELECT u.id, u.nombre, u.apellido, u.identificacion, e.curso_id, c.grado, c.grupo
         FROM estudiantes e
         JOIN usuarios u ON u.id = e.id
         JOIN cursos c ON c.id = e.curso_id
         WHERE e.id = ?",
        estudiante_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::ESTUDIANTE_NO_ENCONTRADO, estudiante_id))?;

    let alcance = resolver_alcance(db, periodo_id).await?;
    let curso_id = est_row.get_i64("curso_id");
    let curso_nombre = format!("{}-{}", est_row.get_i32("grado"), est_row.get_string("grupo"));
    let est_nombre = format!(
        "{} {}",
        est_row.get_string("nombre"),
        est_row.get_string("apellido")
    )
    .trim()
    .to_string();
    let identificacion = est_row.get_string("identificacion");

    // 1. Materias + profesores asignados al curso (una consulta JOIN)
    let pm_rows = db_fetch_all!(
        db,
        "SELECT pm.materia_id, m.nombre AS materia_nombre, u.nombre AS prof_nombre, u.apellido AS prof_apellido
         FROM profesor_materia pm
         JOIN materias m ON m.id = pm.materia_id
         JOIN usuarios u ON u.id = pm.profesor_id
         WHERE pm.curso_id = ?",
        curso_id
    )?;

    let mut materias_map: HashMap<i64, (String, Vec<String>)> = HashMap::new();
    for r in pm_rows {
        let mid = r.get_i64("materia_id");
        let mnom = r.get_string("materia_nombre");
        let pnom = format!(
            "{} {}",
            r.get_string("prof_nombre"),
            r.get_string("prof_apellido")
        )
        .trim()
        .to_string();
        let entry = materias_map.entry(mid).or_insert_with(|| (mnom, Vec::new()));
        if !entry.1.contains(&pnom) {
            entry.1.push(pnom);
        }
    }

    // 2. Actividades activas del curso + indicador de pregunta abierta (una consulta agregada)
    let act_rows = db_fetch_all!(
        db,
        "SELECT a.id, a.titulo, a.tipo, a.fecha_entrega, a.hora_entrega, pm.materia_id,
                EXISTS(SELECT 1 FROM preguntas p WHERE p.actividad_id = a.id AND p.tipo = 'RESPUESTA_ABIERTA') AS tiene_abierta
         FROM actividades a
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE pm.curso_id = ? AND (a.activa = 1 OR a.activa IS NULL)
         ORDER BY CASE WHEN a.fecha_entrega IS NULL THEN 1 ELSE 0 END, a.fecha_entrega ASC, a.id ASC",
        curso_id
    )?;

    let mut acts_por_materia: HashMap<i64, Vec<ActRow>> = HashMap::new();
    for r in act_rows {
        let fecha_entrega = r.get_opt_date("fecha_entrega");
        if !alcance.incluye(fecha_entrega) {
            continue;
        }
        let tipo_raw = r.get_string("tipo");
        let tipo_upper = TipoActividad::parse_ci(&tipo_raw)
            .map(|t| t.as_upper().to_string())
            .unwrap_or_else(|| tipo_raw.to_ascii_uppercase());
        let act = ActRow {
            id: r.get_i64("id"),
            titulo: r.get_string("titulo"),
            tipo_upper,
            fecha_entrega,
            hora_entrega: r
                .get_opt_time("hora_entrega")
                .unwrap_or_else(|| NaiveTime::from_hms_opt(23, 59, 0).unwrap()),
            materia_id: r.get_i64("materia_id"),
            tiene_abierta: r.get_bool("tiene_abierta"),
        };
        acts_por_materia.entry(act.materia_id).or_default().push(act);
    }

    // 3. Respuestas del estudiante (una consulta)
    let resp_rows = db_fetch_all!(
        db,
        "SELECT estudiante_id, actividad_id, nota, entregado, calificado_por, observaciones
         FROM respuestas_estudiante WHERE estudiante_id = ?",
        estudiante_id
    )?;
    let mut resp_map: HashMap<i64, RespRow> = HashMap::new();
    for r in resp_rows {
        let rr = RespRow {
            estudiante_id: r.get_i64("estudiante_id"),
            actividad_id: r.get_i64("actividad_id"),
            nota: r.get_opt_f32("nota"),
            entregado: r.get_bool("entregado"),
            calificado_por: r.get_opt_i64("calificado_por"),
            observaciones: r.get_opt_string("observaciones"),
        };
        resp_map
            .entry(rr.actividad_id)
            .and_modify(|prev| {
                if !prev.entregado && rr.entregado {
                    *prev = rr.clone();
                }
            })
            .or_insert(rr);
    }

    // 4. Resumen de asistencia del estudiante por materia (una consulta GROUP BY)
    let asist_rows = db_fetch_all!(
        db,
        "SELECT pm.materia_id, a.estado, COUNT(*) AS cnt
         FROM asistencias a
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE a.estudiante_id = ?
         GROUP BY pm.materia_id, a.estado",
        estudiante_id
    )?;
    let mut asist_map: HashMap<i64, ResumenAsistencia> = HashMap::new();
    for r in asist_rows {
        let mid = r.get_i64("materia_id");
        let cnt = r.get_i64("cnt");
        let res = asist_map.entry(mid).or_default();
        match r.get_string("estado").as_str() {
            "PRESENTE" => res.presentes += cnt,
            "NO_INGRESO" => res.ausencias += cnt,
            "EXCUSA" => res.excusas += cnt,
            "RETARDO" => res.retardos += cnt,
            _ => {}
        }
    }

    let ahora = Local::now().naive_local();
    let mut materias_out: Vec<NotasMateria> = Vec::with_capacity(materias_map.len());
    let mut proms_generales: Vec<f32> = Vec::new();
    let mut aprobadas = 0i32;
    let mut reprobadas = 0i32;

    let mut sorted_materias: Vec<(i64, String, Vec<String>)> = materias_map
        .into_iter()
        .map(|(mid, (mnom, profs))| (mid, mnom, profs))
        .collect();
    sorted_materias.sort_by(|a, b| a.1.cmp(&b.1));

    for (mid, mnom, profs) in sorted_materias {
        let acts = acts_por_materia.remove(&mid).unwrap_or_default();
        let mut notas_act = Vec::with_capacity(acts.len());
        let mut computables: Vec<(Option<NaiveDate>, Option<f32>)> = Vec::with_capacity(acts.len());
        let mut calificadas = 0i32;
        let mut pendientes = 0i32;

        for a in &acts {
            let r = resp_map.get(&a.id);
            let estado = clasificar_estado(a, r, ahora);
            let nota_visible = match estado {
                EstadoNota::Calificada | EstadoNota::Entregada => r.and_then(|x| x.nota),
                _ => None,
            };
            let nota_computable = match estado {
                EstadoNota::Vencida => {
                    if vencidas_cuentan_cero {
                        Some(0.0)
                    } else {
                        None
                    }
                }
                _ => nota_visible,
            };
            match estado {
                EstadoNota::Calificada | EstadoNota::Entregada => calificadas += 1,
                EstadoNota::Pendiente | EstadoNota::EnCurso => pendientes += 1,
                EstadoNota::Vencida => {}
            }
            computables.push((a.fecha_entrega, nota_computable));
            notas_act.push(NotaActividad {
                actividad_id: a.id,
                titulo: a.titulo.clone(),
                tipo: a.tipo_upper.clone(),
                fecha_entrega: a.fecha_entrega,
                estado,
                nota: nota_visible,
                observaciones: r.and_then(|x| x.observaciones.clone()),
            });
        }

        let (prom, por_periodo) = calcular_promedio_en_alcance(&alcance, &computables);
        let aprob = prom.map(|v| v >= nota_minima);
        if let Some(v) = prom {
            proms_generales.push(v);
        }
        match aprob {
            Some(true) => aprobadas += 1,
            Some(false) => reprobadas += 1,
            None => {}
        }

        materias_out.push(NotasMateria {
            materia_id: mid,
            materia: mnom,
            profesor: profs.join(", "),
            promedio: prom,
            desempeno: desempeno_decreto_1290(prom, nota_minima).map(String::from),
            aprobada: aprob,
            calificadas,
            pendientes,
            asistencia: asist_map.remove(&mid).unwrap_or_default(),
            actividades: notas_act,
            periodos: por_periodo,
        });
    }

    let promedio_general = promedio_simple(&proms_generales);
    let desempeno_general =
        desempeno_decreto_1290(promedio_general, nota_minima).map(String::from);

    Ok(Boletin {
        estudiante_id,
        estudiante: est_nombre,
        identificacion,
        curso: curso_nombre,
        generado_en: ahora,
        nota_minima_aprobatoria: nota_minima,
        promedio_general,
        desempeno_general,
        materias_aprobadas: aprobadas,
        materias_reprobadas: reprobadas,
        materias: materias_out,
        periodo: alcance.periodo.as_ref().map(PeriodoResumen::from),
        periodos: alcance.anio.iter().map(PeriodoResumen::from).collect(),
        ponderado: alcance.ponderado,
    })
}

/// Genera la planilla de notas de un curso y materia en 4 consultas SQL planas (cero N+1).
pub async fn generar_planilla(
    db: &DbPool,
    curso_id: i64,
    materia_id: i64,
    periodo_id: Option<i64>,
    nota_minima: f32,
    vencidas_cuentan_cero: bool,
) -> AppResult<Planilla> {
    let curso_row = db_fetch_optional!(
        db,
        "SELECT id, grado, grupo FROM cursos WHERE id = ?",
        curso_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::CURSO_NO_ENCONTRADO, curso_id))?;
    let mat_row = db_fetch_optional!(
        db,
        "SELECT id, nombre FROM materias WHERE id = ?",
        materia_id
    )?
    .ok_or_else(|| AppError::not_found_id(ErrorCode::MATERIA_NO_ENCONTRADA, materia_id))?;

    let alcance = resolver_alcance(db, periodo_id).await?;
    let curso_nombre = format!(
        "{}-{}",
        curso_row.get_i32("grado"),
        curso_row.get_string("grupo")
    );
    let materia_nombre = mat_row.get_string("nombre");

    // 1. Actividades activas de (curso, materia)
    let act_rows = db_fetch_all!(
        db,
        "SELECT a.id, a.titulo, a.tipo, a.fecha_entrega, a.hora_entrega,
                EXISTS(SELECT 1 FROM preguntas p WHERE p.actividad_id = a.id AND p.tipo = 'RESPUESTA_ABIERTA') AS tiene_abierta
         FROM actividades a
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE pm.curso_id = ? AND pm.materia_id = ? AND (a.activa = 1 OR a.activa IS NULL)
         ORDER BY CASE WHEN a.fecha_entrega IS NULL THEN 1 ELSE 0 END, a.fecha_entrega ASC, a.id ASC",
        curso_id,
        materia_id
    )?;

    let mut actividades: Vec<ActRow> = Vec::new();
    let mut act_ids: HashSet<i64> = HashSet::new();
    for r in act_rows {
        let fecha_entrega = r.get_opt_date("fecha_entrega");
        if !alcance.incluye(fecha_entrega) {
            continue;
        }
        let tipo_raw = r.get_string("tipo");
        let tipo_upper = TipoActividad::parse_ci(&tipo_raw)
            .map(|t| t.as_upper().to_string())
            .unwrap_or_else(|| tipo_raw.to_ascii_uppercase());
        let id = r.get_i64("id");
        act_ids.insert(id);
        actividades.push(ActRow {
            id,
            titulo: r.get_string("titulo"),
            tipo_upper,
            fecha_entrega,
            hora_entrega: r
                .get_opt_time("hora_entrega")
                .unwrap_or_else(|| NaiveTime::from_hms_opt(23, 59, 0).unwrap()),
            materia_id,
            tiene_abierta: r.get_bool("tiene_abierta"),
        });
    }

    // 2. Estudiantes del curso
    let est_rows = db_fetch_all!(
        db,
        "SELECT u.id, u.nombre, u.apellido, u.identificacion
         FROM estudiantes e
         JOIN usuarios u ON u.id = e.id
         WHERE e.curso_id = ?",
        curso_id
    )?;
    let mut estudiantes: Vec<(i64, String, String, String)> = est_rows
        .into_iter()
        .map(|r| {
            (
                r.get_i64("id"),
                r.get_string("nombre"),
                r.get_string("apellido"),
                r.get_string("identificacion"),
            )
        })
        .collect();
    estudiantes.sort_by(|a, b| {
        a.2.to_lowercase()
            .cmp(&b.2.to_lowercase())
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });

    // 3. Todas las respuestas para las actividades de este curso/materia
    let resp_rows = db_fetch_all!(
        db,
        "SELECT r.estudiante_id, r.actividad_id, r.nota, r.entregado, r.calificado_por, r.observaciones
         FROM respuestas_estudiante r
         JOIN actividades a ON a.id = r.actividad_id
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE pm.curso_id = ? AND pm.materia_id = ?",
        curso_id,
        materia_id
    )?;
    let mut resp_map: HashMap<(i64, i64), RespRow> = HashMap::new();
    for r in resp_rows {
        let rr = RespRow {
            estudiante_id: r.get_i64("estudiante_id"),
            actividad_id: r.get_i64("actividad_id"),
            nota: r.get_opt_f32("nota"),
            entregado: r.get_bool("entregado"),
            calificado_por: r.get_opt_i64("calificado_por"),
            observaciones: r.get_opt_string("observaciones"),
        };
        if !act_ids.contains(&rr.actividad_id) {
            continue;
        }
        resp_map
            .entry((rr.estudiante_id, rr.actividad_id))
            .and_modify(|prev| {
                if !prev.entregado && rr.entregado {
                    *prev = rr.clone();
                }
            })
            .or_insert(rr);
    }

    // 4. Ausencias (NO_INGRESO) por estudiante en (curso, materia)
    let aus_rows = db_fetch_all!(
        db,
        "SELECT a.estudiante_id, COUNT(*) AS cnt
         FROM asistencias a
         JOIN profesor_materia pm ON pm.id = a.profesor_materia_id
         WHERE pm.curso_id = ? AND pm.materia_id = ? AND a.estado = 'NO_INGRESO'
         GROUP BY a.estudiante_id",
        curso_id,
        materia_id
    )?;
    let mut aus_map: HashMap<i64, i64> = HashMap::new();
    for r in aus_rows {
        aus_map.insert(r.get_i64("estudiante_id"), r.get_i64("cnt"));
    }

    let ahora = Local::now().naive_local();
    let mut col_notas: BTreeMap<i64, Vec<f32>> = BTreeMap::new();
    let mut col_entregas: HashMap<i64, i32> = HashMap::new();
    let mut filas: Vec<FilaEstudiante> = Vec::with_capacity(estudiantes.len());
    let mut proms_curso: Vec<f32> = Vec::new();
    let mut aprobados = 0i32;
    let mut reprobados = 0i32;

    for (eid, nom, ape, ident) in estudiantes {
        let mut celdas = Vec::with_capacity(actividades.len());
        let mut computables = Vec::with_capacity(actividades.len());

        for a in &actividades {
            let r = resp_map.get(&(eid, a.id));
            let estado = clasificar_estado(a, r, ahora);
            let nota_visible = match estado {
                EstadoNota::Calificada | EstadoNota::Entregada => {
                    *col_entregas.entry(a.id).or_insert(0) += 1;
                    let n = r.and_then(|x| x.nota);
                    if let Some(v) = n {
                        col_notas.entry(a.id).or_default().push(v);
                    }
                    n
                }
                _ => None,
            };
            let nota_computable = match estado {
                EstadoNota::Vencida => {
                    if vencidas_cuentan_cero {
                        Some(0.0)
                    } else {
                        None
                    }
                }
                _ => nota_visible,
            };
            computables.push((a.fecha_entrega, nota_computable));
            celdas.push(CeldaNota {
                actividad_id: a.id,
                estado,
                nota: nota_visible,
            });
        }

        let (prom, por_periodo) = calcular_promedio_en_alcance(&alcance, &computables);
        let aprob = prom.map(|v| v >= nota_minima);
        if let Some(v) = prom {
            proms_curso.push(v);
        }
        match aprob {
            Some(true) => aprobados += 1,
            Some(false) => reprobados += 1,
            None => {}
        }

        filas.push(FilaEstudiante {
            estudiante_id: eid,
            estudiante: format!("{nom} {ape}").trim().to_string(),
            identificacion: ident,
            notas: celdas,
            promedio: prom,
            desempeno: desempeno_decreto_1290(prom, nota_minima).map(String::from),
            aprobada: aprob,
            ausencias: aus_map.get(&eid).copied().unwrap_or(0),
            periodos: por_periodo,
        });
    }

    let columnas: Vec<ColumnaActividad> = actividades
        .into_iter()
        .map(|a| {
            let ns = col_notas.remove(&a.id).unwrap_or_default();
            ColumnaActividad {
                actividad_id: a.id,
                titulo: a.titulo,
                tipo: a.tipo_upper,
                fecha_entrega: a.fecha_entrega,
                promedio: promedio_simple(&ns),
                entregas: col_entregas.get(&a.id).copied().unwrap_or(0),
            }
        })
        .collect();

    Ok(Planilla {
        curso_id,
        curso: curso_nombre,
        materia_id,
        materia: materia_nombre,
        generado_en: ahora,
        nota_minima_aprobatoria: nota_minima,
        actividades: columnas,
        estudiantes: filas,
        promedio_curso: promedio_simple(&proms_curso),
        aprobados,
        reprobados,
        periodo: alcance.periodo.as_ref().map(PeriodoResumen::from),
        periodos: alcance.anio.iter().map(PeriodoResumen::from).collect(),
        ponderado: alcance.ponderado,
    })
}
