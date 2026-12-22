mod common;

use axum::http::{Method, StatusCode, header};
use common::TestApp;
use serde_json::json;

#[tokio::test]
async fn endpoints_profesor_reportes_csv_pdf_busqueda_y_limite_opciones() {
    let app = TestApp::with_demo().await;
    let carlos = app.login_token("1020304050", "Demo12345").await;
    let admin = app.admin_token().await;

    // Cursos y materias del profesor
    let (st_c, cursos) = app.get("/api/profesor/cursos", Some(&carlos)).await;
    assert_eq!(st_c, StatusCode::OK);
    assert_eq!(cursos.as_array().unwrap().len(), 2);
    let c10_id = cursos
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["nombre"] == "10-A")
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let (st_m, materias) = app.get("/api/profesor/materias", Some(&carlos)).await;
    assert_eq!(st_m, StatusCode::OK);
    let mate_id = materias
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["nombre"] == "Matemáticas")
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    // Estudiantes del curso + exportación CSV
    let (st_e, ests) = app
        .get(&format!("/api/profesor/estudiantes/curso/{c10_id}"), Some(&carlos))
        .await;
    assert_eq!(st_e, StatusCode::OK);
    assert_eq!(ests.as_array().unwrap().len(), 6);
    let est_id = ests[0]["id"].as_i64().unwrap();

    let (st_csv, hdr_csv, bytes_csv) = app
        .request_raw(
            Method::GET,
            &format!("/api/profesor/estudiantes/curso/{c10_id}/export"),
            None,
            None,
            Some(&carlos),
            None,
        )
        .await;
    assert_eq!(st_csv, StatusCode::OK);
    assert_eq!(hdr_csv.get(header::CONTENT_TYPE).unwrap(), "text/csv");
    let csv_txt = String::from_utf8(bytes_csv).unwrap();
    assert!(csv_txt.starts_with("ID,Nombre,Correo,Estado\n"));

    // Cambiar estado de estudiante (válido e inválido)
    assert_eq!(
        app.put(
            &format!("/api/profesor/estudiantes/{est_id}/estado?estado=suspendido"),
            None,
            Some(&carlos)
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        app.put(
            &format!("/api/profesor/estudiantes/{est_id}/estado?estado=invalido"),
            None,
            Some(&carlos)
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Reportes de promedios JSON + PDF + entregas + búsqueda de actividades
    let (st_pr, proms) = app
        .get(
            &format!("/api/profesor/reportes/promedios?cursoId={c10_id}&materiaId={mate_id}"),
            Some(&carlos),
        )
        .await;
    assert_eq!(st_pr, StatusCode::OK);
    assert!(!proms.as_array().unwrap().is_empty());

    let (st_ppdf, _, b_ppdf) = app
        .request_raw(
            Method::GET,
            &format!("/api/profesor/reportes/promedios/export?cursoId={c10_id}&materiaId={mate_id}"),
            None,
            None,
            Some(&carlos),
            None,
        )
        .await;
    assert_eq!(st_ppdf, StatusCode::OK);
    assert!(b_ppdf.starts_with(b"%PDF-"));

    let (st_busq, found) = app
        .get("/api/actividades/buscar?titulo=derivadas", Some(&carlos))
        .await;
    assert_eq!(st_busq, StatusCode::OK);
    assert_eq!(found.as_array().unwrap().len(), 1);
    let qid = found[0]["id"].as_i64().unwrap();

    // Resultados, entregas y filtro de respuestas
    assert_eq!(
        app.get(&format!("/api/actividades/{qid}/resultados"), Some(&carlos))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        app.get(
            &format!("/api/profesor/reportes/entregas?actividadId={qid}"),
            Some(&carlos)
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        app.get(
            &format!("/api/profesor/respuestas/filtrar?actividadId={qid}"),
            Some(&carlos)
        )
        .await
        .0,
        StatusCode::OK
    );
    // Combinación no soportada (solo cursoId sin materiaId) -> 400
    assert_eq!(
        app.get(
            &format!("/api/profesor/respuestas/filtrar?cursoId={c10_id}"),
            Some(&carlos)
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Límite de 5 opciones en pregunta de opción múltiple -> 6ta opción devuelve 400 LIMITE_EXCEDIDO
    let (_, pregs) = app
        .get(&format!("/api/preguntas/actividad/{qid}"), Some(&carlos))
        .await;
    let pid = pregs[0]["id"].as_i64().unwrap(); // Quiz: Derivadas pregunta 1 ya tiene 4 opciones
    assert_eq!(
        app.post(
            &format!("/api/preguntas/{pid}/opciones"),
            json!({"texto": "Quinta opción", "esCorrecta": false}),
            Some(&carlos)
        )
        .await
        .0,
        StatusCode::OK
    );
    let (st_lim, err_lim) = app
        .post(
            &format!("/api/preguntas/{pid}/opciones"),
            json!({"texto": "Sexta opción", "esCorrecta": false}),
            Some(&carlos)
        )
        .await;
    assert_eq!(st_lim, StatusCode::BAD_REQUEST);
    assert_eq!(err_lim["code"], "LIMITE_EXCEDIDO");

    // Admin red + system status + profesor estado + redirección raíz
    let (st_red, red) = app.get("/api/admin/red", Some(&admin)).await;
    assert_eq!(st_red, StatusCode::OK);
    assert!(red["id"].is_string());

    let (st_ru, red2) = app
        .put(
            "/api/admin/red",
            Some(json!({"nombre": "Colegio Central"})),
            Some(&admin),
        )
        .await;
    assert_eq!(st_ru, StatusCode::OK);
    assert_eq!(red2["nombre"], "Colegio Central");

    let (st_sys, sys) = app.get("/api/admin/system/status", Some(&admin)).await;
    assert_eq!(st_sys, StatusCode::OK);
    assert_eq!(sys["status"], "RUNNING");

    let (st_root, hdr_root, _) = app
        .request_raw(Method::GET, "/", None, None, None, None)
        .await;
    assert!(st_root.is_redirection());
    assert_eq!(hdr_root.get(header::LOCATION).unwrap(), "/admin/");

    let (st_login_html, _, html) = app
        .request_raw(Method::GET, "/admin/login.html", None, None, None, None)
        .await;
    assert_eq!(st_login_html, StatusCode::OK);
    assert!(String::from_utf8_lossy(&html).contains("<form"));
}

#[tokio::test]
async fn concurrencia_peticiones_simultaneas_sin_bloqueos() {
    let app = TestApp::with_demo().await;
    let tok = app.login_token("1098765432", "Demo12345").await;
    let (_, p) = app.get("/api/perfil", Some(&tok)).await;
    let est_id = p["id"].as_i64().unwrap();

    // Ejecutar 20 consultas concurrentes (boletín, perfil, horario, periodos, materiales)
    let mut set = tokio::task::JoinSet::new();
    for i in 0..20 {
        let app_router = app.router.clone();
        let t = tok.clone();
        set.spawn(async move {
            let uri = match i % 4 {
                0 => format!("/api/estudiante/{est_id}/notas"),
                1 => format!("/api/estudiante/{est_id}/horario"),
                2 => "/api/periodos".to_string(),
                _ => "/api/materiales".to_string(),
            };
            let req = axum::http::Request::builder()
                .method(Method::GET)
                .uri(&uri)
                .header(header::AUTHORIZATION, format!("Bearer {t}"))
                .body(axum::body::Body::empty())
                .unwrap();
            let resp = tower::ServiceExt::oneshot(app_router, req).await.unwrap();
            resp.status()
        });
    }

    while let Some(res) = set.join_next().await {
        assert_eq!(res.unwrap(), StatusCode::OK);
    }
}
