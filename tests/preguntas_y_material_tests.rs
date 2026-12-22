mod common;

use axum::http::{Method, StatusCode, header};
use common::TestApp;
use rep_server::services::bootstrap::MINIMAL_PNG;
use rep_server::services::reportes::pdf_simple;
use serde_json::json;

#[tokio::test]
async fn preguntas_creacion_reglas_opciones_y_adjuntos() {
    let app = TestApp::with_demo().await;
    let carlos = app.login_token("1020304050", "Demo12345").await;
    let laura = app.login_token("1030405060", "Demo12345").await;
    let est10 = app.login_token("1098765432", "Demo12345").await; // 10-A
    let est11 = app.login_token("1098765438", "Demo12345").await; // 11-A

    let (_, asigs) = app.get("/api/profesor/asignaciones", Some(&carlos)).await;
    let mate10 = asigs
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["materia"] == "Matemáticas" && a["curso"] == "10-A")
        .unwrap();
    let future = (chrono::Local::now().date_naive() + chrono::Duration::days(7)).to_string();
    let (_, act) = app
        .post(
            "/api/actividades",
            json!({
                "titulo": "Taller Preguntas Test",
                "tipo": "TALLER",
                "descripcion": "Pruebas",
                "fechaEntrega": future,
                "duracionMinutos": 30,
                "materiaId": mate10["materiaId"],
                "cursoId": mate10["cursoId"]
            }),
            Some(&carlos),
        )
        .await;
    let aid = act["id"].as_i64().unwrap();

    // 1. Crear OPCION_MULTIPLE (3), VERDADERO_FALSO (2), RESPUESTA_ABIERTA
    let (st1, p_om) = app
        .post(
            "/api/preguntas",
            json!({
                "actividadId": aid,
                "enunciado": "¿Cuánto es 3x3?",
                "tipo": "OPCION_MULTIPLE",
                "opciones": [
                    {"texto": "6", "esCorrecta": false},
                    {"texto": "9", "esCorrecta": true},
                    {"texto": "12", "esCorrecta": false}
                ]
            }),
            Some(&carlos),
        )
        .await;
    assert_eq!(st1, StatusCode::OK);
    let pid = p_om["id"].as_i64().unwrap();

    let (st2, _) = app
        .post(
            "/api/preguntas",
            json!({
                "actividadId": aid,
                "enunciado": "¿2 es primo?",
                "tipo": "VERDADERO_FALSO",
                "opciones": [
                    {"texto": "Verdadero", "esCorrecta": true},
                    {"texto": "Falso", "esCorrecta": false}
                ]
            }),
            Some(&carlos),
        )
        .await;
    assert_eq!(st2, StatusCode::OK);

    let (st3, _) = app
        .post(
            "/api/preguntas",
            json!({
                "actividadId": aid,
                "enunciado": "Explique el teorema de Pitágoras",
                "tipo": "RESPUESTA_ABIERTA"
            }),
            Some(&carlos),
        )
        .await;
    assert_eq!(st3, StatusCode::OK);

    let (_, lista) = app
        .get(&format!("/api/preguntas/actividad/{aid}"), Some(&carlos))
        .await;
    assert_eq!(lista.as_array().unwrap().len(), 3);
    assert_eq!(lista[1]["opciones"].as_array().unwrap().len(), 2);

    // 2. Reglas de opciones por tipo
    let (st_vf_bad, err_vf) = app
        .post(
            "/api/preguntas",
            json!({"actividadId": aid, "enunciado": "Vacía", "tipo": "VERDADERO_FALSO", "opciones": []}),
            Some(&carlos),
        )
        .await;
    assert_eq!(st_vf_bad, StatusCode::BAD_REQUEST);
    assert_eq!(err_vf["code"], "PREGUNTA_OPCIONES_INVALIDAS");

    let (st_2ok, err_2ok) = app
        .post(
            "/api/preguntas",
            json!({
                "actividadId": aid,
                "enunciado": "Dos correctas",
                "tipo": "OPCION_MULTIPLE",
                "opciones": [
                    {"texto": "A", "esCorrecta": true},
                    {"texto": "B", "esCorrecta": true}
                ]
            }),
            Some(&carlos),
        )
        .await;
    assert_eq!(st_2ok, StatusCode::BAD_REQUEST);
    assert!(err_2ok["message"].as_str().unwrap().contains("exactamente una"));

    // 3. Adjuntar imagen PNG a pregunta y verificar control de acceso
    let boundary = "----RepTestBoundary123";
    let body_png =
        TestApp::build_multipart(boundary, &[], Some(("file", "figura.png", "image/png", MINIMAL_PNG)));
    let (st_up, _, bytes_up) = app
        .request_raw(
            Method::POST,
            &format!("/api/preguntas/{pid}/archivo"),
            Some(body_png),
            Some(&format!("multipart/form-data; boundary={boundary}")),
            Some(&carlos),
            None,
        )
        .await;
    assert_eq!(st_up, StatusCode::OK);
    let up_json: serde_json::Value = serde_json::from_slice(&bytes_up).unwrap();
    assert_eq!(up_json["archivoEsImagen"], true);
    assert_eq!(up_json["nombreArchivo"], "figura.png");
    assert_eq!(up_json["archivoUrl"], format!("/api/preguntas/{pid}/archivo"));
    assert!(!up_json.to_string().contains(".rep"));

    // Estudiante del curso descarga la imagen inline
    let (st_dl, hdr_dl, bytes_dl) = app
        .request_raw(
            Method::GET,
            &format!("/api/preguntas/{pid}/archivo"),
            None,
            None,
            Some(&est10),
            None,
        )
        .await;
    assert_eq!(st_dl, StatusCode::OK);
    assert_eq!(hdr_dl.get(header::CONTENT_TYPE).unwrap(), "image/png");
    assert!(
        hdr_dl
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("inline")
    );
    assert_eq!(bytes_dl, MINIMAL_PNG);

    // Estudiante de otro curso y otro profesor -> 403
    assert_eq!(
        app.get(&format!("/api/preguntas/{pid}/archivo"), Some(&est11))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.get(&format!("/api/preguntas/{pid}/archivo"), Some(&laura))
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    // 4. Tipo de archivo no permitido (.exe) -> 400 ARCHIVO_TIPO_NO_PERMITIDO
    let body_exe = TestApp::build_multipart(
        boundary,
        &[],
        Some(("file", "malware.exe", "application/octet-stream", b"MZ\x90\x00")),
    );
    let (st_exe, _, bytes_exe) = app
        .request_raw(
            Method::POST,
            &format!("/api/preguntas/{pid}/archivo"),
            Some(body_exe),
            Some(&format!("multipart/form-data; boundary={boundary}")),
            Some(&carlos),
            None,
        )
        .await;
    assert_eq!(st_exe, StatusCode::BAD_REQUEST);
    let err_exe: serde_json::Value = serde_json::from_slice(&bytes_exe).unwrap();
    assert_eq!(err_exe["code"], "ARCHIVO_TIPO_NO_PERMITIDO");
}

#[tokio::test]
async fn material_de_estudio_ciclo_completo_y_autorizacion() {
    let app = TestApp::with_demo().await;
    let carlos = app.login_token("1020304050", "Demo12345").await;
    let laura = app.login_token("1030405060", "Demo12345").await;
    let est10 = app.login_token("1098765432", "Demo12345").await;
    let est11 = app.login_token("1098765438", "Demo12345").await;

    let (_, asigs) = app.get("/api/profesor/asignaciones", Some(&carlos)).await;
    let mate10 = asigs
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["materia"] == "Matemáticas" && a["curso"] == "10-A")
        .unwrap();
    let cid = mate10["cursoId"].as_i64().unwrap().to_string();
    let mid = mate10["materiaId"].as_i64().unwrap().to_string();

    let pdf_bytes = pdf_simple("Guía Nueva", "Contenido de prueba");
    let boundary = "----RepMatBoundary456";
    let body = TestApp::build_multipart(
        boundary,
        &[
            ("titulo", "Guía Test PDF"),
            ("descripcion", "Material para 10-A"),
            ("materiaId", &mid),
            ("cursoId", &cid),
        ],
        Some(("file", "guia-test.pdf", "application/pdf", &pdf_bytes)),
    );

    // Profesor sin asignación (Laura en Mate 10-A) -> 403
    let (st_unassigned, _, _) = app
        .request_raw(
            Method::POST,
            "/api/materiales",
            Some(body.clone()),
            Some(&format!("multipart/form-data; boundary={boundary}")),
            Some(&laura),
            None,
        )
        .await;
    assert_eq!(st_unassigned, StatusCode::FORBIDDEN);

    // Estudiante intenta subir -> 403
    let (st_est_up, _, _) = app
        .request_raw(
            Method::POST,
            "/api/materiales",
            Some(body.clone()),
            Some(&format!("multipart/form-data; boundary={boundary}")),
            Some(&est10),
            None,
        )
        .await;
    assert_eq!(st_est_up, StatusCode::FORBIDDEN);

    // Carlos sube -> 201 Created
    let (st_ok, _, bytes_ok) = app
        .request_raw(
            Method::POST,
            "/api/materiales",
            Some(body),
            Some(&format!("multipart/form-data; boundary={boundary}")),
            Some(&carlos),
            None,
        )
        .await;
    assert_eq!(st_ok, StatusCode::CREATED);
    let mat: serde_json::Value = serde_json::from_slice(&bytes_ok).unwrap();
    let mat_id = mat["id"].as_i64().unwrap();

    // Estudiante 10-A lista y descarga; estudiante 11-A no ve ni descarga (403)
    let (_, list10) = app.get("/api/materiales", Some(&est10)).await;
    assert!(list10.as_array().unwrap().iter().any(|m| m["id"] == mat_id));
    let (_, list11) = app.get("/api/materiales", Some(&est11)).await;
    assert!(!list11.as_array().unwrap().iter().any(|m| m["id"] == mat_id));

    let (st_dl10, hdr_dl10, bytes_dl10) = app
        .request_raw(
            Method::GET,
            &format!("/api/materiales/{mat_id}/archivo"),
            None,
            None,
            Some(&est10),
            None,
        )
        .await;
    assert_eq!(st_dl10, StatusCode::OK);
    assert_eq!(hdr_dl10.get(header::CONTENT_TYPE).unwrap(), "application/pdf");
    assert_eq!(bytes_dl10, pdf_bytes);

    assert_eq!(
        app.get(&format!("/api/materiales/{mat_id}/archivo"), Some(&est11))
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    // Otro profesor no puede eliminar; dueño elimina -> 204; descarga posterior -> 404
    assert_eq!(
        app.delete(&format!("/api/materiales/{mat_id}"), Some(&laura))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.delete(&format!("/api/materiales/{mat_id}"), Some(&carlos))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (st_gone, err_gone) = app
        .get(&format!("/api/materiales/{mat_id}/archivo"), Some(&est10))
        .await;
    assert_eq!(st_gone, StatusCode::NOT_FOUND);
    assert_eq!(err_gone["code"], "MATERIAL_NO_ENCONTRADO");
}
