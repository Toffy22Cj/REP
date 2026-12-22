mod common;

use axum::http::{Method, StatusCode, header};
use common::TestApp;
use serde_json::json;

#[tokio::test]
async fn crear_profesor_permite_asignarle_materias_y_no_expone_contrasena() {
    let app = TestApp::new().await;
    let tok = app.admin_token().await;

    let (_, curso) = app
        .post("/api/admin/cursos", json!({"grado": 10, "grupo": "A"}), Some(&tok))
        .await;
    let (_, mat) = app
        .post("/api/admin/materias", json!({"nombre": "Historia"}), Some(&tok))
        .await;

    let (st, prof) = app
        .post(
            "/api/admin/usuarios",
            json!({
                "nombre": "Elena",
                "apellido": "Martínez",
                "correo": "elena@colegio.edu",
                "identificacion": "44556677",
                "tipoIdentificacion": "CC",
                "contraseña": "Password123",
                "rol": "PROFESOR",
                "edad": 35,
                "activo": true
            }),
            Some(&tok),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!prof.to_string().contains("contrase"));

    let (st_asig, asig) = app
        .post(
            "/api/admin/asignaciones",
            json!({
                "profesorId": prof["id"],
                "materiaId": mat["id"],
                "cursoId": curso["id"]
            }),
            Some(&tok),
        )
        .await;
    assert_eq!(st_asig, StatusCode::OK);
    assert_eq!(asig["materia"]["nombre"], "Historia");
    assert_eq!(asig["curso"]["nombre"], "10-A");
}

#[tokio::test]
async fn crear_estudiante_requiere_curso_y_acepta_numeros_como_strings_desde_web() {
    let app = TestApp::new().await;
    let tok = app.admin_token().await;
    let (_, curso) = app
        .post("/api/admin/cursos", json!({"grado": 8, "grupo": "C"}), Some(&tok))
        .await;

    // Sin cursoId -> 400
    let (st_bad, err) = app
        .post(
            "/api/admin/usuarios",
            json!({
                "nombre": "Tomás",
                "apellido": "Silva",
                "correo": "tomas@colegio.edu",
                "identificacion": "1099887766",
                "tipoIdentificacion": "TI",
                "contraseña": "Password123",
                "rol": "ESTUDIANTE",
                "edad": "14",
                "cursoId": null,
                "activo": true
            }),
            Some(&tok),
        )
        .await;
    assert_eq!(st_bad, StatusCode::BAD_REQUEST);
    assert_eq!(err["code"], "ESTUDIANTE_SIN_CURSO");

    // Con edad y cursoId como strings (como envía usuarios.js) -> 200
    let cid_str = curso["id"].as_i64().unwrap().to_string();
    let (st_ok, est) = app
        .post(
            "/api/admin/usuarios",
            json!({
                "nombre": "Tomás",
                "apellido": "Silva",
                "correo": "tomas@colegio.edu",
                "identificacion": "1099887766",
                "tipoIdentificacion": "TI",
                "contraseña": "Password123",
                "rol": "ESTUDIANTE",
                "edad": "14",
                "cursoId": cid_str,
                "activo": true
            }),
            Some(&tok),
        )
        .await;
    assert_eq!(st_ok, StatusCode::OK);
    assert_eq!(est["rol"], "ESTUDIANTE");
    assert_eq!(est["cursoNombre"], "8-C");
}

#[tokio::test]
async fn panel_web_form_login_cookie_jsessionid_y_logout() {
    let app = TestApp::new().await;

    // Sin sesión, /admin/index.html redirige al login
    let (st0, hdr0, _) = app
        .request_raw(Method::GET, "/admin/index.html", None, None, None, None)
        .await;
    assert!(st0.is_redirection());
    assert_eq!(hdr0.get(header::LOCATION).unwrap(), "/admin/login.html");

    // Login de formulario válido
    let (st1, hdr1, _) = app
        .request_raw(
            Method::POST,
            "/admin/login",
            Some(b"identificacion=22&password=AdminTest123".to_vec()),
            Some("application/x-www-form-urlencoded"),
            None,
            None,
        )
        .await;
    assert!(st1.is_redirection());
    assert_eq!(hdr1.get(header::LOCATION).unwrap(), "/admin/index.html");
    let cookie = hdr1
        .get(header::SET_COOKIE)
        .expect("JSESSIONID cookie")
        .to_str()
        .unwrap()
        .to_string();
    assert!(cookie.contains("JSESSIONID="));
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("SameSite=Strict"));
    let cookie_pair = cookie.split(';').next().unwrap().to_string();

    // Con JSESSIONID, /api/admin/stats devuelve 200 JSON
    let req = axum::http::Request::builder()
        .method(Method::GET)
        .uri("/api/admin/stats")
        .header(header::COOKIE, &cookie_pair)
        .body(axum::body::Body::empty())
        .unwrap();
    let (st2, _, bytes2) = app.send(req).await;
    assert_eq!(st2, StatusCode::OK);
    let stats: serde_json::Value = serde_json::from_slice(&bytes2).unwrap();
    assert!(stats["usuarios"].as_i64().unwrap() >= 1);

    // GET /admin/logout invalida sesión y redirige a login
    let req_out = axum::http::Request::builder()
        .method(Method::GET)
        .uri("/admin/logout")
        .header(header::COOKIE, &cookie_pair)
        .body(axum::body::Body::empty())
        .unwrap();
    let (st3, hdr3, _) = app.send(req_out).await;
    assert!(st3.is_redirection());
    assert_eq!(hdr3.get(header::LOCATION).unwrap(), "/admin/login.html");

    // Sesión antigua ya no autentica
    let req_after = axum::http::Request::builder()
        .method(Method::GET)
        .uri("/api/admin/stats")
        .header(header::COOKIE, &cookie_pair)
        .body(axum::body::Body::empty())
        .unwrap();
    let (st4, _, _) = app.send(req_after).await;
    assert_eq!(st4, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn auditoria_y_actuator_health_funcionan() {
    let app = TestApp::new().await;
    let (st_h, health) = app.get("/actuator/health", None).await;
    assert_eq!(st_h, StatusCode::OK);
    assert_eq!(health["status"], "UP");

    let tok = app.admin_token().await;
    let _ = app
        .post("/api/admin/cursos", json!({"grado": 6, "grupo": "A"}), Some(&tok))
        .await;
    let (st_a, logs) = app.get("/api/admin/auditoria", Some(&tok)).await;
    assert_eq!(st_a, StatusCode::OK);
    let arr = logs.as_array().unwrap();
    assert!(!arr.is_empty());
    assert_eq!(arr[0]["action"], "CREAR_CURSO");
    assert_eq!(arr[0]["username"], "22");
}
