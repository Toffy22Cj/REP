mod common;

use axum::http::{Method, StatusCode};
use common::TestApp;
use serde_json::json;

#[tokio::test]
async fn tarjeta_identidad_longitud_incorrecta_explica_motivo() {
    let app = TestApp::new().await;
    let tok = app.admin_token().await;
    let (_, curso) = app
        .post("/api/admin/cursos", json!({"grado": 10, "grupo": "A"}), Some(&tok))
        .await;

    let (st, err) = app
        .post(
            "/api/admin/usuarios",
            json!({
                "nombre": "Ana",
                "apellido": "López",
                "correo": "ana@test.edu",
                "identificacion": "363636",
                "tipoIdentificacion": "TI",
                "contraseña": "Password123",
                "rol": "ESTUDIANTE",
                "edad": 17,
                "cursoId": curso["id"],
                "activo": true
            }),
            Some(&tok),
        )
        .await;

    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["code"], "DOCUMENTO_LONGITUD_INVALIDA");
    let msg = err["message"].as_str().unwrap();
    assert!(msg.contains("exactamente 10 dígitos") && msg.contains("tiene 6"), "msg: {msg}");
    assert_eq!(err["details"]["longitud"], 6);
    assert_eq!(err["path"], "/api/admin/usuarios");
}

#[tokio::test]
async fn cedula_menor_de_edad_tiene_codigo_propio() {
    let app = TestApp::new().await;
    let tok = app.admin_token().await;
    let (_, curso) = app
        .post("/api/admin/cursos", json!({"grado": 9, "grupo": "B"}), Some(&tok))
        .await;

    let (st, err) = app
        .post(
            "/api/admin/usuarios",
            json!({
                "nombre": "Luis",
                "apellido": "Gómez",
                "correo": "luis@test.edu",
                "identificacion": "12345678",
                "tipoIdentificacion": "CC",
                "contraseña": "Password123",
                "rol": "ESTUDIANTE",
                "edad": 15,
                "cursoId": curso["id"],
                "activo": true
            }),
            Some(&tok),
        )
        .await;

    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["code"], "DOCUMENTO_CC_MENOR_DE_EDAD");
}

#[tokio::test]
async fn campos_invalidos_devuelven_detalle_por_campo() {
    let app = TestApp::new().await;
    let tok = app.admin_token().await;

    let (st, err) = app
        .post(
            "/api/admin/usuarios",
            json!({
                "nombre": "A",
                "apellido": "B",
                "correo": "no-es-correo",
                "identificacion": "abc",
                "tipoIdentificacion": "PAS",
                "contraseña": "123",
                "rol": "SUPERHERO"
            }),
            Some(&tok),
        )
        .await;

    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["code"], "CAMPOS_INVALIDOS");
    assert!(err["details"]["correo"].is_string());
    assert!(err["details"]["identificacion"].is_string());
    assert!(err["details"]["contraseña"].is_string());
    assert!(err["details"]["rol"].is_string());
}

#[tokio::test]
async fn identificacion_duplicada_es_conflicto() {
    let app = TestApp::new().await;
    let tok = app.admin_token().await;

    let body = json!({
        "nombre": "Pedro",
        "apellido": "Ríos",
        "correo": "pedro1@test.edu",
        "identificacion": "98765432",
        "tipoIdentificacion": "CC",
        "contraseña": "Password123",
        "rol": "PROFESOR",
        "edad": 32,
        "activo": true
    });
    let (st1, _) = app.post("/api/admin/usuarios", body, Some(&tok)).await;
    assert_eq!(st1, StatusCode::OK);

    let (st2, err) = app
        .post(
            "/api/admin/usuarios",
            json!({
                "nombre": "Otro",
                "apellido": "Usuario",
                "correo": "pedro2@test.edu",
                "identificacion": "98765432",
                "tipoIdentificacion": "CC",
                "contraseña": "Password123",
                "rol": "PROFESOR",
                "edad": 35,
                "activo": true
            }),
            Some(&tok),
        )
        .await;
    assert_eq!(st2, StatusCode::CONFLICT);
    assert_eq!(err["code"], "USUARIO_IDENTIFICACION_DUPLICADA");
    assert_eq!(err["details"]["identificacion"], "98765432");
}

#[tokio::test]
async fn json_malformado_tiene_codigo() {
    let app = TestApp::new().await;
    let tok = app.admin_token().await;
    let (st, _, bytes) = app
        .request_raw(
            Method::POST,
            "/api/admin/cursos",
            Some(b"{esto no es json".to_vec()),
            Some("application/json"),
            Some(&tok),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let err: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(err["code"], "JSON_MALFORMADO");
    assert_eq!(err["path"], "/api/admin/cursos");
}

#[tokio::test]
async fn peticiones_sin_sesion_y_token_invalido_devuelven_json_con_codigo() {
    let app = TestApp::new().await;
    let (st1, err1) = app.get("/api/admin/stats", None).await;
    assert_eq!(st1, StatusCode::UNAUTHORIZED);
    assert_eq!(err1["code"], "NO_AUTENTICADO");

    let (st2, err2) = app.get("/api/profesor/materias", Some("basura")).await;
    assert_eq!(st2, StatusCode::UNAUTHORIZED);
    assert_eq!(err2["code"], "TOKEN_INVALIDO");
}

#[tokio::test]
async fn login_incorrecto_y_rol_sin_permiso() {
    let app = TestApp::with_demo().await;
    let (st, err) = app.login("22", "ClaveEquivocada").await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(err["code"], "CREDENCIALES_INVALIDAS");

    let prof_tok = app.login_token("1020304050", "Demo12345").await;
    let (st2, err2) = app.get("/api/admin/stats", Some(&prof_tok)).await;
    assert_eq!(st2, StatusCode::FORBIDDEN);
    assert_eq!(err2["code"], "ACCESO_DENEGADO");
}

#[tokio::test]
async fn profesor_no_puede_crear_actividades_en_cursos_no_asignados() {
    let app = TestApp::with_demo().await;
    let admin = app.admin_token().await;
    let (_, nuevo_curso) = app
        .post("/api/admin/cursos", json!({"grado": 7, "grupo": "Z"}), Some(&admin))
        .await;
    let (_, nueva_mat) = app
        .post("/api/admin/materias", json!({"nombre": "Filosofía"}), Some(&admin))
        .await;

    let prof_tok = app.login_token("1020304050", "Demo12345").await;
    let future = (chrono::Local::now().date_naive() + chrono::Duration::days(5)).to_string();
    let (st, err) = app
        .post(
            "/api/actividades",
            json!({
                "titulo": "Intento sin asignación",
                "tipo": "QUIZ",
                "descripcion": "No permitido",
                "fechaEntrega": future,
                "duracionMinutos": 20,
                "materiaId": nueva_mat["id"],
                "cursoId": nuevo_curso["id"]
            }),
            Some(&prof_tok),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(err["code"], "ACCESO_DENEGADO");
}

#[tokio::test]
async fn curso_inexistente_duplicado_y_con_estudiantes() {
    let app = TestApp::with_demo().await;
    let tok = app.admin_token().await;

    let (st404, err404) = app.get("/api/admin/cursos/999999", Some(&tok)).await;
    assert_eq!(st404, StatusCode::NOT_FOUND);
    assert_eq!(err404["code"], "CURSO_NO_ENCONTRADO");

    let (st_dup, err_dup) = app
        .post("/api/admin/cursos", json!({"grado": 10, "grupo": "a"}), Some(&tok))
        .await;
    assert_eq!(st_dup, StatusCode::CONFLICT);
    assert_eq!(err_dup["code"], "CURSO_DUPLICADO");

    let (_, cursos) = app.get("/api/admin/cursos", Some(&tok)).await;
    let c10_id = cursos[0]["id"].as_i64().unwrap();
    let (st_del, err_del) = app
        .delete(&format!("/api/admin/cursos/{c10_id}"), Some(&tok))
        .await;
    assert_eq!(st_del, StatusCode::CONFLICT);
    assert_eq!(err_del["code"], "CURSO_CON_ESTUDIANTES");
}

#[tokio::test]
async fn admin_autogestion_parcial_cambio_rol_y_renombrar_materia() {
    let app = TestApp::with_demo().await;
    let tok = app.admin_token().await;

    let (_, perfil) = app.get("/api/admin/perfil", Some(&tok)).await;
    let admin_id = perfil["id"].as_i64().unwrap();

    // No puede desactivarse a sí mismo
    let (st_self, err_self) = app
        .put(
            &format!("/api/admin/usuarios/{admin_id}/estado?activo=false"),
            None,
            Some(&tok),
        )
        .await;
    assert_eq!(st_self, StatusCode::CONFLICT);
    assert_eq!(err_self["code"], "USUARIO_AUTOGESTION_NO_PERMITIDA");

    // Actualización parcial conserva apellido y no permite cambiar rol de profesor
    let (_, usuarios) = app.get("/api/admin/usuarios?rol=PROFESOR", Some(&tok)).await;
    let prof_id = usuarios[0]["id"].as_i64().unwrap();
    let orig_apellido = usuarios[0]["apellido"].as_str().unwrap().to_string();

    let (st_upd, updated) = app
        .put(
            &format!("/api/admin/usuarios/{prof_id}"),
            Some(json!({"nombre": "Carlos Editado"})),
            Some(&tok),
        )
        .await;
    assert_eq!(st_upd, StatusCode::OK);
    assert_eq!(updated["nombre"], "Carlos Editado");
    assert_eq!(updated["apellido"], orig_apellido);

    let (st_rol, err_rol) = app
        .put(
            &format!("/api/admin/usuarios/{prof_id}"),
            Some(json!({"rol": "ESTUDIANTE"})),
            Some(&tok),
        )
        .await;
    assert_eq!(st_rol, StatusCode::CONFLICT);
    assert_eq!(err_rol["code"], "USUARIO_CAMBIO_ROL_NO_PERMITIDO");

    // Renombrar materia
    let (_, mat) = app
        .post("/api/admin/materias", json!({"nombre": "Arte Inicial"}), Some(&tok))
        .await;
    let mid = mat["id"].as_i64().unwrap();
    let (st_ren, renamed) = app
        .put(
            &format!("/api/admin/materias/{mid}"),
            Some(json!({"nombre": "Artes Plásticas"})),
            Some(&tok),
        )
        .await;
    assert_eq!(st_ren, StatusCode::OK);
    assert_eq!(renamed["nombre"], "Artes Plásticas");
}
