mod common;

use axum::http::{Method, StatusCode};
use chrono::Datelike;
use common::TestApp;
use serde_json::json;

#[tokio::test]
async fn periodos_consulta_gestion_validaciones_y_ponderacion_decreto_1290() {
    let app = TestApp::with_demo().await;
    let admin = app.admin_token().await;
    let prof = app.login_token("1020304050", "Demo12345").await;
    let mateo = app.login_token("1098765433", "Demo12345").await;
    let (_, mateo_p) = app.get("/api/perfil", Some(&mateo)).await;
    let mateo_id = mateo_p["id"].as_i64().unwrap();

    // 1. Todos los roles consultan GET /api/periodos; POST /api/periodos -> 403
    let (st_p, periodos) = app.get("/api/periodos", Some(&mateo)).await;
    assert_eq!(st_p, StatusCode::OK);
    let parr = periodos.as_array().unwrap();
    assert_eq!(parr.len(), 4);
    assert_eq!(parr[0]["porcentaje"], 25);

    assert_eq!(
        app.post("/api/periodos", json!({}), Some(&mateo)).await.0,
        StatusCode::FORBIDDEN
    );
    // Solo admin gestiona periodos
    assert_eq!(
        app.post("/api/admin/periodos", json!({}), Some(&prof)).await.0,
        StatusCode::FORBIDDEN
    );

    // 2. Validaciones de fechas, solapamiento, duplicado y porcentaje en otro año
    let otro_anio = chrono::Local::now().date_naive().year() + 2;
    let (st_ok, p1) = app
        .post(
            "/api/admin/periodos",
            json!({
                "anio": otro_anio,
                "numero": 1,
                "nombre": "Primer Trimestre",
                "fechaInicio": format!("{otro_anio}-01-15"),
                "fechaFin": format!("{otro_anio}-04-15"),
                "porcentaje": 60
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_ok, StatusCode::OK);
    let p1_id = p1["id"].as_i64().unwrap();

    // Fecha inicio > fecha fin -> 400 PERIODO_FECHAS_INVALIDAS
    let (st_f, err_f) = app
        .post(
            "/api/admin/periodos",
            json!({
                "anio": otro_anio,
                "numero": 2,
                "nombre": "Inválido",
                "fechaInicio": format!("{otro_anio}-06-15"),
                "fechaFin": format!("{otro_anio}-05-15"),
                "porcentaje": 20
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_f, StatusCode::BAD_REQUEST);
    assert_eq!(err_f["code"], "PERIODO_FECHAS_INVALIDAS");

    // Solapado -> 409 PERIODO_SOLAPADO
    let (st_s, err_s) = app
        .post(
            "/api/admin/periodos",
            json!({
                "anio": otro_anio,
                "numero": 2,
                "nombre": "Solapado",
                "fechaInicio": format!("{otro_anio}-04-01"),
                "fechaFin": format!("{otro_anio}-06-01"),
                "porcentaje": 20
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_s, StatusCode::CONFLICT);
    assert_eq!(err_s["code"], "PERIODO_SOLAPADO");

    // Número duplicado -> 409 PERIODO_DUPLICADO
    let (st_d, err_d) = app
        .post(
            "/api/admin/periodos",
            json!({
                "anio": otro_anio,
                "numero": 1,
                "nombre": "Duplicado",
                "fechaInicio": format!("{otro_anio}-05-01"),
                "fechaFin": format!("{otro_anio}-07-01"),
                "porcentaje": 20
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_d, StatusCode::CONFLICT);
    assert_eq!(err_d["code"], "PERIODO_DUPLICADO");

    // Suma porcentaje > 100 -> 400 PERIODO_PORCENTAJE_EXCEDIDO
    let (st_pct, err_pct) = app
        .post(
            "/api/admin/periodos",
            json!({
                "anio": otro_anio,
                "numero": 2,
                "nombre": "Excedido",
                "fechaInicio": format!("{otro_anio}-05-01"),
                "fechaFin": format!("{otro_anio}-07-01"),
                "porcentaje": 50
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_pct, StatusCode::BAD_REQUEST);
    assert_eq!(err_pct["code"], "PERIODO_PORCENTAJE_EXCEDIDO");

    // Filtro por año + eliminación 204
    let (_, by_year) = app
        .get(&format!("/api/periodos?anio={otro_anio}"), Some(&mateo))
        .await;
    assert_eq!(by_year.as_array().unwrap().len(), 1);
    assert_eq!(
        app.delete(&format!("/api/admin/periodos/{p1_id}"), Some(&admin))
            .await
            .0,
        StatusCode::NO_CONTENT
    );

    // 3. Boletín anual ponderado vs filtro por periodo vacío vs periodo inexistente
    let (_, bol_anual) = app
        .get(&format!("/api/estudiante/{mateo_id}/notas"), Some(&mateo))
        .await;
    assert_eq!(bol_anual["ponderado"], true);
    assert_eq!(bol_anual["periodos"].as_array().unwrap().len(), 4);
    let mate_anual = bol_anual["materias"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["materia"] == "Matemáticas")
        .unwrap();
    assert!(mate_anual["periodos"][0]["promedio"].is_null());
    assert_eq!(mate_anual["periodos"][3]["promedio"], mate_anual["promedio"]);

    let p1_vig_id = parr[0]["id"].as_i64().unwrap();
    let (_, bol_p1) = app
        .get(
            &format!("/api/estudiante/{mateo_id}/notas?periodoId={p1_vig_id}"),
            Some(&mateo),
        )
        .await;
    assert_eq!(bol_p1["ponderado"], false);
    assert_eq!(bol_p1["periodo"]["nombre"], "Periodo 1");
    assert!(bol_p1["materias"][0]["actividades"].as_array().unwrap().is_empty());

    let (st_404, err_404) = app
        .get(
            &format!("/api/estudiante/{mateo_id}/notas?periodoId=999999"),
            Some(&mateo),
        )
        .await;
    assert_eq!(st_404, StatusCode::NOT_FOUND);
    assert_eq!(err_404["code"], "PERIODO_NO_ENCONTRADO");

    // 4. Ponderación real entre dos periodos con pesos distintos (10% y 40%)
    // Paso A: acortamos Periodo 4 manteniendo 25% (libera [hoy-30, hoy-1])
    // Paso B: ajustamos Periodo 3 a [hoy-30, hoy-1] y bajamos peso a 10% (suma año = 85%)
    // Paso C: subimos Periodo 4 a 40% (suma año = 100%)
    let hoy = chrono::Local::now().date_naive();
    let p3_id = parr[2]["id"].as_i64().unwrap();
    let p4_id = parr[3]["id"].as_i64().unwrap();
    let anio_vig = parr[2]["anio"].as_i64().unwrap();
    assert_eq!(
        app.put(
            &format!("/api/admin/periodos/{p4_id}"),
            Some(json!({
                "anio": anio_vig,
                "numero": 4,
                "nombre": "Periodo 4",
                "fechaInicio": hoy.to_string(),
                "fechaFin": (hoy + chrono::Duration::days(45)).to_string(),
                "porcentaje": 25
            })),
            Some(&admin)
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        app.put(
            &format!("/api/admin/periodos/{p3_id}"),
            Some(json!({
                "anio": anio_vig,
                "numero": 3,
                "nombre": "Periodo 3",
                "fechaInicio": (hoy - chrono::Duration::days(30)).to_string(),
                "fechaFin": (hoy - chrono::Duration::days(1)).to_string(),
                "porcentaje": 10
            })),
            Some(&admin)
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        app.put(
            &format!("/api/admin/periodos/{p4_id}"),
            Some(json!({
                "anio": anio_vig,
                "numero": 4,
                "nombre": "Periodo 4",
                "fechaInicio": hoy.to_string(),
                "fechaFin": (hoy + chrono::Duration::days(45)).to_string(),
                "porcentaje": 40
            })),
            Some(&admin)
        )
        .await
        .0,
        StatusCode::OK
    );

    let (_, bol_pond) = app
        .get(&format!("/api/estudiante/{mateo_id}/notas"), Some(&mateo))
        .await;
    let mate_pond = bol_pond["materias"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["materia"] == "Matemáticas")
        .unwrap();
    let prom3 = mate_pond["periodos"][2]["promedio"].as_f64().unwrap();
    let prom4 = mate_pond["periodos"][3]["promedio"].as_f64().unwrap();
    let expected = (prom3 * 10.0 + prom4 * 40.0) / 50.0;
    let actual = mate_pond["promedio"].as_f64().unwrap();
    assert!(
        (actual - expected).abs() < 0.06,
        "expected ~{expected}, got {actual} (p3={prom3}, p4={prom4})"
    );

    let (st_pdf, _, bytes_pdf) = app
        .request_raw(
            Method::GET,
            &format!("/api/estudiante/{mateo_id}/notas/pdf"),
            None,
            None,
            Some(&mateo),
            None,
        )
        .await;
    assert_eq!(st_pdf, StatusCode::OK);
    assert!(bytes_pdf.starts_with(b"%PDF-"));
}

#[tokio::test]
async fn asistencia_retardo_estado_invalido_actividades_y_mostrar_respuestas() {
    let app = TestApp::with_demo().await;
    let carlos = app.login_token("1020304050", "Demo12345").await;
    let mateo = app.login_token("1098765433", "Demo12345").await;
    let (_, mateo_p) = app.get("/api/perfil", Some(&mateo)).await;
    let mateo_id = mateo_p["id"].as_i64().unwrap();

    let (_, asigs) = app.get("/api/profesor/asignaciones", Some(&carlos)).await;
    let mate10 = asigs
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["materia"] == "Matemáticas" && a["curso"] == "10-A")
        .unwrap();
    let cid = mate10["cursoId"].as_i64().unwrap();
    let mid = mate10["materiaId"].as_i64().unwrap();
    let hoy = chrono::Local::now().date_naive().to_string();

    // Estado RETARDO válido -> incrementa retardos en boletín
    let (st_ret, _) = app
        .post(
            &format!("/api/profesor/asistencia?cursoId={cid}&materiaId={mid}&fecha={hoy}"),
            json!([{"estudianteId": mateo_id, "estado": "RETARDO", "observacion": "Llegó 5 min tarde"}]),
            Some(&carlos),
        )
        .await;
    assert_eq!(st_ret, StatusCode::OK);

    let (_, bol) = app
        .get(&format!("/api/estudiante/{mateo_id}/notas"), Some(&mateo))
        .await;
    let mate = bol["materias"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["materia"] == "Matemáticas")
        .unwrap();
    assert_eq!(mate["asistencia"]["retardos"], 1);

    // Estado inválido "TARDE" -> 400 CAMPOS_INVALIDOS
    let (st_inv, err_inv) = app
        .post(
            &format!("/api/profesor/asistencia?cursoId={cid}&materiaId={mid}&fecha={hoy}"),
            json!([{"estudianteId": mateo_id, "estado": "TARDE"}]),
            Some(&carlos),
        )
        .await;
    assert_eq!(st_inv, StatusCode::BAD_REQUEST);
    assert_eq!(err_inv["code"], "CAMPOS_INVALIDOS");

    // Lista de actividades del estudiante incluye estadoEntrega y nota 5.0 en Cinemática
    let (_, acts_est) = app
        .get(&format!("/api/estudiante/{mateo_id}/actividades"), Some(&mateo))
        .await;
    let cin = acts_est
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["titulo"] == "Taller: Cinemática")
        .unwrap();
    assert_eq!(cin["estadoEntrega"], "ENTREGADA");
    assert_eq!(cin["nota"], 5.0);
    let cin_id = cin["id"].as_i64().unwrap();

    // Por defecto mostrarRespuestas = true -> resultado incluye enunciado y respuestaCorrecta
    let (_, res_vis) = app
        .get(
            &format!("/api/estudiante/{mateo_id}/actividades/{cin_id}/resultado"),
            Some(&mateo),
        )
        .await;
    assert_eq!(res_vis["respuestasVisibles"], true);
    assert!(!res_vis["resultadosPreguntas"].as_array().unwrap().is_empty());

    // Profesor cambia mostrarRespuestas = false -> no filtra respuestas correctas
    let future = (chrono::Local::now().date_naive() + chrono::Duration::days(5)).to_string();
    let (st_upd, _) = app
        .put(
            &format!("/api/actividades/{cin_id}"),
            Some(json!({
                "titulo": "Taller: Cinemática",
                "tipo": "TALLER",
                "descripcion": "Movimiento rectilíneo uniforme",
                "fechaEntrega": future,
                "duracionMinutos": 40,
                "materiaId": cin["materiaId"],
                "cursoId": cin["cursoId"],
                "mostrarRespuestas": false
            })),
            Some(&carlos),
        )
        .await;
    assert_eq!(st_upd, StatusCode::OK);

    let (_, res_hid) = app
        .get(
            &format!("/api/estudiante/{mateo_id}/actividades/{cin_id}/resultado"),
            Some(&mateo),
        )
        .await;
    assert_eq!(res_hid["respuestasVisibles"], false);
    assert!(res_hid["resultadosPreguntas"].as_array().unwrap().is_empty());
    assert_eq!(res_hid["nota"], 5.0);
    assert!(!res_hid.to_string().contains("correcta era"));
}

#[tokio::test]
async fn horarios_consulta_estudiante_profesor_y_gestion_sin_cruces() {
    let app = TestApp::with_demo().await;
    let admin = app.admin_token().await;
    let carlos = app.login_token("1020304050", "Demo12345").await;
    let val = app.login_token("1098765432", "Demo12345").await;
    let mateo = app.login_token("1098765433", "Demo12345").await;
    let (_, val_p) = app.get("/api/perfil", Some(&val)).await;
    let (_, mat_p) = app.get("/api/perfil", Some(&mateo)).await;
    let val_id = val_p["id"].as_i64().unwrap();
    let mat_id = mat_p["id"].as_i64().unwrap();

    // Estudiante ve los 10 bloques de 10-A; otro estudiante -> 403
    let (st_e, h_est) = app
        .get(&format!("/api/estudiante/{val_id}/horario"), Some(&val))
        .await;
    assert_eq!(st_e, StatusCode::OK);
    let h_arr = h_est.as_array().unwrap();
    assert_eq!(h_arr.len(), 10);
    assert_eq!(h_arr[0]["dia"], 1);
    assert_eq!(h_arr[0]["diaNombre"], "Lunes");
    assert_eq!(h_arr[0]["horaInicio"], "07:00");

    assert_eq!(
        app.get(&format!("/api/estudiante/{mat_id}/horario"), Some(&val))
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    // Profesor Carlos ve sus 7 bloques
    let (st_p, h_prof) = app.get("/api/profesor/horario", Some(&carlos)).await;
    assert_eq!(st_p, StatusCode::OK);
    assert_eq!(h_prof.as_array().unwrap().len(), 7);

    // Admin gestiona horario: franja libre sábado 08:00-09:30 -> 200
    let (_, asigs) = app.get("/api/admin/asignaciones", Some(&admin)).await;
    let mate10 = asigs
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["materia"]["nombre"] == "Matemáticas" && a["curso"]["nombre"] == "10-A")
        .unwrap();
    let fisica10 = asigs
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["materia"]["nombre"] == "Física" && a["curso"]["nombre"] == "10-A")
        .unwrap();
    let mate11 = asigs
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["materia"]["nombre"] == "Matemáticas" && a["curso"]["nombre"] == "11-A")
        .unwrap();

    let (st_c, b1) = app
        .post(
            "/api/admin/horario",
            json!({
                "asignacionId": mate10["id"],
                "dia": 6,
                "horaInicio": "08:00",
                "horaFin": "09:30",
                "aula": "Aula 201"
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_c, StatusCode::OK);
    assert_eq!(b1["diaNombre"], "Sábado");
    let b1_id = b1["id"].as_i64().unwrap();

    // Cruce mismo curso -> 409 HORARIO_CRUCE_CURSO
    let (st_cc, err_cc) = app
        .post(
            "/api/admin/horario",
            json!({
                "asignacionId": fisica10["id"],
                "dia": 6,
                "horaInicio": "09:00",
                "horaFin": "10:00"
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_cc, StatusCode::CONFLICT);
    assert_eq!(err_cc["code"], "HORARIO_CRUCE_CURSO");

    // Franja contigua 09:30-10:30 -> 200 (permitida!)
    let (st_adj, b2) = app
        .post(
            "/api/admin/horario",
            json!({
                "asignacionId": fisica10["id"],
                "dia": 6,
                "horaInicio": "09:30",
                "horaFin": "10:30"
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_adj, StatusCode::OK);
    let b2_id = b2["id"].as_i64().unwrap();

    // Cruce mismo profesor en otro curso (Carlos en 11-A) -> 409 HORARIO_CRUCE_PROFESOR
    let (st_cp, err_cp) = app
        .post(
            "/api/admin/horario",
            json!({
                "asignacionId": mate11["id"],
                "dia": 6,
                "horaInicio": "08:30",
                "horaFin": "09:00"
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_cp, StatusCode::CONFLICT);
    assert_eq!(err_cp["code"], "HORARIO_CRUCE_PROFESOR");

    // Horas invertidas -> 400 HORARIO_HORAS_INVALIDAS
    let (st_hi, err_hi) = app
        .post(
            "/api/admin/horario",
            json!({
                "asignacionId": mate10["id"],
                "dia": 7,
                "horaInicio": "10:00",
                "horaFin": "09:00"
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(st_hi, StatusCode::BAD_REQUEST);
    assert_eq!(err_hi["code"], "HORARIO_HORAS_INVALIDAS");

    // Editar propio bloque no choca consigo mismo -> 200
    assert_eq!(
        app.put(
            &format!("/api/admin/horario/{b1_id}"),
            Some(json!({
                "asignacionId": mate10["id"],
                "dia": 6,
                "horaInicio": "08:00",
                "horaFin": "09:30",
                "aula": "Aula 305"
            })),
            Some(&admin)
        )
        .await
        .0,
        StatusCode::OK
    );

    // Profesor no puede crear bloques -> 403
    assert_eq!(
        app.post(
            "/api/admin/horario",
            json!({"asignacionId": mate10["id"], "dia": 7, "horaInicio": "08:00", "horaFin": "09:00"}),
            Some(&carlos)
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Eliminar bloques -> 204
    assert_eq!(
        app.delete(&format!("/api/admin/horario/{b1_id}"), Some(&admin))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.delete(&format!("/api/admin/horario/{b2_id}"), Some(&admin))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
}
