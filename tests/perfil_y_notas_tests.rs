mod common;

use axum::http::{Method, StatusCode, header};
use common::TestApp;
use serde_json::json;

#[tokio::test]
async fn perfil_profesor_estudiante_y_cambio_contrasena_invalida_tokens() {
    let app = TestApp::with_demo().await;

    // 1. Perfil profesor incluye asignaciones
    let prof_tok = app.login_token("1020304050", "Demo12345").await;
    let (st, p_prof) = app.get("/api/perfil", Some(&prof_tok)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(p_prof["rol"], "PROFESOR");
    assert!(
        p_prof["asignaciones"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "Matemáticas · 10-A")
    );
    assert!(!p_prof.to_string().contains("contrase"));

    // 2. Estudiante actualiza datos personales e ignora campos institucionales
    let est_tok = app.login_token("1098765438", "Demo12345").await; // Mariana 11-A
    let (st_u, upd) = app
        .put(
            "/api/perfil",
            Some(json!({
                "nombre": "Mariana Sofía",
                "apellido": "López",
                "correo": "MARIANA.NUEVO@DEMO.REP.EDU",
                "sexo": "FEMENINO",
                "identificacion": "999999",
                "rol": "ADMIN"
            })),
            Some(&est_tok),
        )
        .await;
    assert_eq!(st_u, StatusCode::OK);
    assert_eq!(upd["correo"], "mariana.nuevo@demo.rep.edu");
    assert_eq!(upd["curso"], "11-A");
    assert_eq!(upd["identificacion"], "1098765438");
    assert_eq!(upd["rol"], "ESTUDIANTE");

    // 3. Correo de otro usuario -> 409
    let (st_dup, err_dup) = app
        .put(
            "/api/perfil",
            Some(json!({
                "nombre": "Mariana",
                "apellido": "López",
                "correo": "carlos.ramirez@demo.rep.edu"
            })),
            Some(&est_tok),
        )
        .await;
    assert_eq!(st_dup, StatusCode::CONFLICT);
    assert_eq!(err_dup["code"], "USUARIO_CORREO_DUPLICADO");

    // 4. Cambio de contraseña: mala actual -> 400; débil -> 400; válida -> invalida token anterior
    let (st_bad, err_bad) = app
        .put(
            "/api/perfil/contrasena",
            Some(json!({"actual": "Incorrecta1", "nueva": "NuevaClave2026"})),
            Some(&est_tok),
        )
        .await;
    assert_eq!(st_bad, StatusCode::BAD_REQUEST);
    assert_eq!(err_bad["code"], "CONTRASENA_ACTUAL_INCORRECTA");

    let (st_weak, err_weak) = app
        .put(
            "/api/perfil/contrasena",
            Some(json!({"actual": "Demo12345", "nueva": "soloLetras"})),
            Some(&est_tok),
        )
        .await;
    assert_eq!(st_weak, StatusCode::BAD_REQUEST);
    assert_eq!(err_weak["code"], "CONTRASENA_DEBIL");

    // Breve espera de 5ms para garantizar timestamp estrictamente posterior en iatMs
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    let (st_ok, resp_ok) = app
        .put(
            "/api/perfil/contrasena",
            Some(json!({"actual": "Demo12345", "nueva": "ClaveNueva2026"})),
            Some(&est_tok),
        )
        .await;
    assert_eq!(st_ok, StatusCode::OK);
    let nuevo_tok = resp_ok["token"].as_str().unwrap();

    // Token antiguo rechazado con 401 TOKEN_INVALIDO
    let (st_old, err_old) = app.get("/api/perfil", Some(&est_tok)).await;
    assert_eq!(st_old, StatusCode::UNAUTHORIZED);
    assert_eq!(err_old["code"], "TOKEN_INVALIDO");

    // Nuevo token funciona y nuevo login funciona
    assert_eq!(app.get("/api/perfil", Some(nuevo_tok)).await.0, StatusCode::OK);
    assert_eq!(app.login("1098765438", "ClaveNueva2026").await.0, StatusCode::OK);
}

#[tokio::test]
async fn boletin_pdf_planilla_excel_y_etag() {
    let app = TestApp::with_demo().await;
    let val_tok = app.login_token("1098765432", "Demo12345").await; // Valentina 10-A
    let mat_tok = app.login_token("1098765433", "Demo12345").await; // Mateo 10-A
    let (_, val_p) = app.get("/api/perfil", Some(&val_tok)).await;
    let (_, mat_p) = app.get("/api/perfil", Some(&mat_tok)).await;
    let val_id = val_p["id"].as_i64().unwrap();
    let mat_id = mat_p["id"].as_i64().unwrap();

    // Boletín de Mateo: Matemáticas, Física (ENTREGADA), Ciencias (VENCIDA -> 0.0 reprobada)
    let (st_b, bol) = app
        .get(&format!("/api/estudiante/{mat_id}/notas"), Some(&mat_tok))
        .await;
    assert_eq!(st_b, StatusCode::OK);
    assert_eq!(bol["curso"], "10-A");
    let mats = bol["materias"].as_array().unwrap();
    let mate = mats.iter().find(|m| m["materia"] == "Matemáticas").unwrap();
    assert_eq!(mate["promedio"], 3.3);
    assert_eq!(mate["desempeno"], "BASICO");
    assert_eq!(mate["aprobada"], true);
    // Borrador inactivo excluido
    assert!(
        !mate["actividades"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["titulo"].as_str().unwrap().contains("Borrador"))
    );

    let fisica = mats.iter().find(|m| m["materia"] == "Física").unwrap();
    assert!(
        fisica["actividades"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["estado"] == "ENTREGADA")
    );

    let ciencias = mats
        .iter()
        .find(|m| m["materia"] == "Ciencias Naturales")
        .unwrap();
    assert_eq!(ciencias["aprobada"], false);
    assert!(bol["materiasReprobadas"].as_i64().unwrap() >= 1);

    // No puede ver boletín de otro
    assert_eq!(
        app.get(&format!("/api/estudiante/{val_id}/notas"), Some(&mat_tok)).await.0,
        StatusCode::FORBIDDEN
    );

    // Boletín en PDF válido
    let (st_pdf, hdr_pdf, bytes_pdf) = app
        .request_raw(
            Method::GET,
            &format!("/api/estudiante/{val_id}/notas/pdf"),
            None,
            None,
            Some(&val_tok),
            None,
        )
        .await;
    assert_eq!(st_pdf, StatusCode::OK);
    assert_eq!(hdr_pdf.get(header::CONTENT_TYPE).unwrap(), "application/pdf");
    assert!(bytes_pdf.starts_with(b"%PDF-"));

    // Planilla Ciencias 10-A (Andrés)
    let andres_tok = app.login_token("1040506070", "Demo12345").await;
    let (_, asigs) = app.get("/api/profesor/asignaciones", Some(&andres_tok)).await;
    let c_id = asigs[0]["cursoId"].as_i64().unwrap();
    let m_id = asigs[0]["materiaId"].as_i64().unwrap();

    let (st_pl, pl) = app
        .get(
            &format!("/api/profesor/notas?cursoId={c_id}&materiaId={m_id}"),
            Some(&andres_tok),
        )
        .await;
    assert_eq!(st_pl, StatusCode::OK);
    assert_eq!(pl["estudiantes"].as_array().unwrap().len(), 6);
    assert_eq!(pl["aprobados"], 1);
    assert_eq!(pl["reprobados"], 5);
    let valentina = pl["estudiantes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["estudiante"].as_str().unwrap().contains("Valentina"))
        .unwrap();
    assert_eq!(valentina["promedio"], 3.0);
    assert_eq!(valentina["aprobada"], true);

    // Exportación XLSX y PDF
    let (st_x, hdr_x, bytes_x) = app
        .request_raw(
            Method::GET,
            &format!("/api/profesor/notas/export?cursoId={c_id}&materiaId={m_id}&formato=xlsx"),
            None,
            None,
            Some(&andres_tok),
            None,
        )
        .await;
    assert_eq!(st_x, StatusCode::OK);
    assert!(
        hdr_x
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap()
            .contains(".xlsx")
    );
    assert!(bytes_x.starts_with(b"PK"));

    let (st_p2, hdr_p2, bytes_p2) = app
        .request_raw(
            Method::GET,
            &format!("/api/profesor/notas/export?cursoId={c_id}&materiaId={m_id}&formato=pdf"),
            None,
            None,
            Some(&andres_tok),
            None,
        )
        .await;
    assert_eq!(st_p2, StatusCode::OK);
    assert_eq!(hdr_p2.get(header::CONTENT_TYPE).unwrap(), "application/pdf");
    assert!(bytes_p2.starts_with(b"%PDF-"));

    // ETag 304 en material de estudio
    let (_, mats_est) = app.get("/api/materiales", Some(&val_tok)).await;
    let mat_url = mats_est[0]["archivoUrl"].as_str().unwrap();
    let (st_f1, hdr_f1, _) = app
        .request_raw(Method::GET, mat_url, None, None, Some(&val_tok), None)
        .await;
    assert_eq!(st_f1, StatusCode::OK);
    let etag = hdr_f1.get(header::ETAG).unwrap().to_str().unwrap();

    let req_304 = axum::http::Request::builder()
        .method(Method::GET)
        .uri(mat_url)
        .header(header::AUTHORIZATION, format!("Bearer {val_tok}"))
        .header(header::IF_NONE_MATCH, etag)
        .body(axum::body::Body::empty())
        .unwrap();
    let (st_304, _, _) = app.send(req_304).await;
    assert_eq!(st_304, StatusCode::NOT_MODIFIED);
}

#[tokio::test]
async fn estadisticas_clonar_ocultar_y_proteger_eliminacion_con_entregas() {
    let app = TestApp::with_demo().await;
    let carlos = app.login_token("1020304050", "Demo12345").await;
    let laura = app.login_token("1030405060", "Demo12345").await;

    let (_, acts) = app.get("/api/actividades", Some(&carlos)).await;
    let quiz = acts
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["titulo"] == "Quiz: Derivadas")
        .unwrap();
    let qid = quiz["id"].as_i64().unwrap();

    // Estadísticas exactas (claves canónicas + alias de ProfesorService en rep-cliente)
    let (st_e, est) = app
        .get(&format!("/api/actividades/{qid}/estadisticas"), Some(&carlos))
        .await;
    assert_eq!(st_e, StatusCode::OK);
    assert!(est["totalEstudiantes"].as_i64().unwrap() >= 6);
    assert_eq!(est["entregasRealizadas"], 3);
    assert_eq!(est["totalEntregas"], 3);
    assert_eq!(est["enCurso"], 1);
    assert!(est["porcentajeEntregas"].as_f64().unwrap() <= 50.0);
    assert!((est["notaMinima"].as_f64().unwrap() - 1.7).abs() < 0.05);
    assert!((est["minima"].as_f64().unwrap() - 1.7).abs() < 0.05);
    assert_eq!(est["notaMaxima"], est["maxima"]);

    // Compatibilidad cliente Qt: booleanos 0/1 en query string y POST/PUT en /profesor/respuestas/{id}/calificar
    let admin = app.admin_token().await;
    let (_, usuarios) = app.get("/api/admin/usuarios", Some(&admin)).await;
    let est_id = usuarios
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["rol"] == "ESTUDIANTE")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let (st_off, u_off) = app
        .put(&format!("/api/admin/usuarios/{est_id}/estado?activo=0"), None, Some(&admin))
        .await;
    assert_eq!(st_off, StatusCode::OK);
    assert_eq!(u_off["activo"], false);
    let (st_on, u_on) = app
        .put(&format!("/api/admin/usuarios/{est_id}/estado?activo=1"), None, Some(&admin))
        .await;
    assert_eq!(st_on, StatusCode::OK);
    assert_eq!(u_on["activo"], true);

    let (_, resps) = app
        .get(&format!("/api/profesor/actividades/{qid}/respuestas"), Some(&carlos))
        .await;
    let resp_id = resps.as_array().unwrap()[0]["id"].as_i64().unwrap();
    let (st_cal_post, cal_post) = app
        .post(
            &format!("/api/profesor/respuestas/{resp_id}/calificar?nota=4.6"),
            json!({}),
            Some(&carlos),
        )
        .await;
    assert_eq!(st_cal_post, StatusCode::OK);
    assert!((cal_post["nota"].as_f64().unwrap() - 4.6).abs() < 0.05);

    // No se elimina actividad con entregas -> 409
    let (st_del_fail, err_del) = app
        .delete(&format!("/api/actividades/{qid}"), Some(&carlos))
        .await;
    assert_eq!(st_del_fail, StatusCode::CONFLICT);
    assert_eq!(err_del["code"], "OPERACION_NO_PERMITIDA");

    // Clonar -> editar -> ocultar (otro prof 403) -> eliminar 204
    let (st_cl, copia) = app
        .post(&format!("/api/actividades/{qid}/clonar"), json!({}), Some(&carlos))
        .await;
    assert_eq!(st_cl, StatusCode::OK);
    assert!(copia["titulo"].as_str().unwrap().ends_with(" (Copia)"));
    let copia_id = copia["id"].as_i64().unwrap();

    assert_eq!(
        app.put(
            &format!("/api/actividades/{copia_id}/estado?activa=false"),
            None,
            Some(&laura)
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.put(
            &format!("/api/actividades/{copia_id}/estado?activa=false"),
            None,
            Some(&carlos)
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        app.delete(&format!("/api/actividades/{copia_id}"), Some(&carlos))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
}
