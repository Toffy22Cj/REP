mod common;

use axum::http::StatusCode;
use common::TestApp;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rep_server::db_execute;
use serde_json::json;

#[tokio::test]
async fn registro_publico_bloquea_admin_y_oculta_contrasena() {
    let app = TestApp::with_demo().await;
    let (_, cursos) = app.get("/api/public/cursos", None).await;
    let cid = cursos[0]["id"].as_i64().unwrap();

    // No permite rol ADMIN
    let (st_admin, err) = app
        .post(
            "/api/registro",
            json!({
                "nombre": "Hacker",
                "apellido": "Test",
                "correo": "hacker@test.edu",
                "identificacion": "99887766",
                "tipoIdentificacion": "CC",
                "contraseña": "Password123",
                "rol": "ADMIN",
                "edad": 25
            }),
            None,
        )
        .await;
    assert_eq!(st_admin, StatusCode::FORBIDDEN);
    assert_eq!(err["code"], "REGISTRO_ROL_NO_PERMITIDO");

    // Registro estudiante -> 201 sin contraseña ni hash bcrypt
    let (st_est, est) = app
        .post(
            "/api/registro",
            json!({
                "nombre": "Nuevo",
                "apellido": "Alumno",
                "correo": "nuevo.alumno@test.edu",
                "identificacion": "1055667788",
                "tipoIdentificacion": "TI",
                "contraseña": "Password123",
                "rol": "ESTUDIANTE",
                "edad": 16,
                "cursoId": cid,
                "activo": true
            }),
            None,
        )
        .await;
    assert_eq!(st_est, StatusCode::CREATED);
    let raw = est.to_string();
    assert!(!raw.contains("contrase") && !raw.contains("$2a$") && !raw.contains("$2b$"));

    // Cuenta pública queda pendiente de activación -> login devuelve 403 CUENTA_INACTIVA
    let (st_login, err_login) = app.login("1055667788", "Password123").await;
    assert_eq!(st_login, StatusCode::FORBIDDEN);
    assert_eq!(err_login["code"], "CUENTA_INACTIVA");
}

#[tokio::test]
async fn aislamiento_entre_estudiantes_y_roles() {
    let app = TestApp::with_demo().await;
    let est1_tok = app.login_token("1098765432", "Demo12345").await;
    let est2_tok = app.login_token("1098765433", "Demo12345").await;
    let prof_tok = app.login_token("1020304050", "Demo12345").await;

    let (_, p1) = app.get("/api/perfil", Some(&est1_tok)).await;
    let (_, p2) = app.get("/api/perfil", Some(&est2_tok)).await;
    let id1 = p1["id"].as_i64().unwrap();
    let id2 = p2["id"].as_i64().unwrap();

    // Propio -> 200; otro estudiante -> 403
    assert_eq!(
        app.get(&format!("/api/estudiante/{id1}/actividades"), Some(&est1_tok)).await.0,
        StatusCode::OK
    );
    assert_eq!(
        app.get(&format!("/api/estudiante/{id2}/actividades"), Some(&est1_tok)).await.0,
        StatusCode::FORBIDDEN
    );

    // Entregar en nombre de otro -> 403
    assert_eq!(
        app.post(
            &format!("/api/estudiante/{id2}/actividades/1/resolver"),
            json!({"actividadId": 1, "estudianteId": id2, "respuestas": []}),
            Some(&est1_tok)
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Profesor no puede usar portal de estudiante -> 403
    assert_eq!(
        app.get(&format!("/api/estudiante/{id1}/materias"), Some(&prof_tok)).await.0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn estudiante_no_recibe_respuestas_correctas_pero_profesor_propietario_si() {
    let app = TestApp::with_demo().await;
    let prof_tok = app.login_token("1020304050", "Demo12345").await;
    let est_tok = app.login_token("1098765435", "Demo12345").await; // Samuel (no ha entregado Quiz: Derivadas)

    let (_, acts) = app.get("/api/actividades", Some(&prof_tok)).await;
    let quiz = acts
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["titulo"] == "Quiz: Derivadas")
        .unwrap();
    let aid = quiz["id"].as_i64().unwrap();

    let (st_e, data_e) = app
        .get(&format!("/api/actividades/{aid}/preguntas"), Some(&est_tok))
        .await;
    assert_eq!(st_e, StatusCode::OK);
    for p in data_e["preguntas"].as_array().unwrap() {
        for o in p["opciones"].as_array().unwrap() {
            assert!(o["esCorrecta"].is_null(), "filtró esCorrecta a estudiante: {o}");
        }
    }

    let (st_p, data_p) = app
        .get(&format!("/api/actividades/{aid}/preguntas"), Some(&prof_tok))
        .await;
    assert_eq!(st_p, StatusCode::OK);
    assert!(data_p.to_string().contains("\"esCorrecta\":true"));
}

#[tokio::test]
async fn propiedad_preguntas_y_exportacion_entre_profesores() {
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
    let aid = quiz["id"].as_i64().unwrap();
    let cid = quiz["cursoId"].as_i64().unwrap();

    let (_, pregs) = app
        .get(&format!("/api/preguntas/actividad/{aid}"), Some(&carlos))
        .await;
    let pid = pregs[0]["id"].as_i64().unwrap();

    // Dueño puede leer
    assert_eq!(
        app.get(&format!("/api/preguntas/{pid}"), Some(&carlos)).await.0,
        StatusCode::OK
    );
    // Otro profesor no puede leer ni eliminar
    assert_eq!(
        app.get(&format!("/api/preguntas/{pid}"), Some(&laura)).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.delete(&format!("/api/preguntas/{pid}"), Some(&laura)).await.0,
        StatusCode::FORBIDDEN
    );
    // Exportación de resultados de actividad ajena -> 403
    assert_eq!(
        app.get(
            &format!("/api/profesor/reportes/resultados/export?cursoId={cid}&actividadId={aid}&formato=pdf"),
            Some(&laura)
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn token_cuenta_desactivada_y_token_con_rol_falsificado_son_rechazados() {
    let app = TestApp::with_demo().await;
    let admin = app.admin_token().await;
    let est_tok = app.login_token("1098765432", "Demo12345").await;
    let (_, est_perfil) = app.get("/api/perfil", Some(&est_tok)).await;
    let est_id = est_perfil["id"].as_i64().unwrap();

    // 1. Token falsificado con authorities: ["ADMIN"] firmado con la clave real para un estudiante
    let forged = encode(
        &Header::new(Algorithm::HS384),
        &json!({
            "sub": "1098765432",
            "userId": est_id,
            "authorities": ["ADMIN"],
            "iat": chrono::Utc::now().timestamp(),
            "exp": chrono::Utc::now().timestamp() + 3600
        }),
        &EncodingKey::from_secret(app.state.config.jwt_secret.as_bytes()),
    )
    .unwrap();
    let (st_forged, _) = app.get("/api/admin/stats", Some(&forged)).await;
    assert_eq!(st_forged, StatusCode::FORBIDDEN);

    // 2. Desactivar cuenta -> el token previamente válido ahora devuelve 401
    let (st_dis, _) = app
        .put(
            &format!("/api/admin/usuarios/{est_id}/estado?activo=false"),
            None,
            Some(&admin),
        )
        .await;
    assert_eq!(st_dis, StatusCode::OK);
    let (st_after, _) = app
        .get(&format!("/api/estudiante/{est_id}/materias"), Some(&est_tok))
        .await;
    assert_eq!(st_after, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn reintentos_no_acumulan_y_duplicados_no_inflan_la_nota_y_escala_manual() {
    let app = TestApp::with_demo().await;
    let prof = app.login_token("1020304050", "Demo12345").await;
    let est = app.login_token("1098765436", "Demo12345").await; // Isabella
    let (_, est_p) = app.get("/api/perfil", Some(&est)).await;
    let est_id = est_p["id"].as_i64().unwrap();

    // Crear actividad con permitir_reintentos = true y 2 preguntas
    let (_, asigs) = app.get("/api/profesor/asignaciones", Some(&prof)).await;
    let mate10 = asigs
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["materia"] == "Matemáticas" && a["curso"] == "10-A")
        .unwrap();
    let future = (chrono::Local::now().date_naive() + chrono::Duration::days(5)).to_string();
    let (_, act) = app
        .post(
            "/api/actividades",
            json!({
                "titulo": "Test Reintentos",
                "tipo": "QUIZ",
                "descripcion": "Validación de nota",
                "fechaEntrega": future,
                "duracionMinutos": 20,
                "materiaId": mate10["materiaId"],
                "cursoId": mate10["cursoId"]
            }),
            Some(&prof),
        )
        .await;
    let aid = act["id"].as_i64().unwrap();
    db_execute!(
        &app.state.db,
        "UPDATE actividades SET permitir_reintentos = 1 WHERE id = ?",
        aid
    )
    .unwrap();

    let (_, p1) = app
        .post(
            "/api/preguntas",
            json!({
                "actividadId": aid,
                "enunciado": "2+2?",
                "tipo": "OPCION_MULTIPLE",
                "opciones": [
                    {"texto": "4", "esCorrecta": true},
                    {"texto": "5", "esCorrecta": false}
                ]
            }),
            Some(&prof),
        )
        .await;
    let (_, p2) = app
        .post(
            "/api/preguntas",
            json!({
                "actividadId": aid,
                "enunciado": "3+3?",
                "tipo": "OPCION_MULTIPLE",
                "opciones": [
                    {"texto": "6", "esCorrecta": true},
                    {"texto": "7", "esCorrecta": false}
                ]
            }),
            Some(&prof),
        )
        .await;
    let p1_id = p1["id"].as_i64().unwrap();
    let p1_ok = p1["opciones"][0]["id"].as_i64().unwrap();
    let p1_bad = p1["opciones"][1]["id"].as_i64().unwrap();
    let p2_id = p2["id"].as_i64().unwrap();
    let p2_ok = p2["opciones"][0]["id"].as_i64().unwrap();
    let p2_bad = p2["opciones"][1]["id"].as_i64().unwrap();

    // 1er intento: envía pregunta 1 duplicada 2 veces (correcta) y omite pregunta 2 -> nota debe ser 2.5 (no 5.0!)
    let (st1, r1) = app
        .post(
            &format!("/api/estudiante/{est_id}/actividades/{aid}/resolver"),
            json!({
                "actividadId": aid,
                "estudianteId": est_id,
                "respuestas": [
                    {"preguntaId": p1_id, "opcionId": p1_ok},
                    {"preguntaId": p1_id, "opcionId": p1_ok}
                ]
            }),
            Some(&est),
        )
        .await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(r1["nota"], 2.5);

    // 2do intento: ambas correctas -> 5.0
    let (st2, r2) = app
        .post(
            &format!("/api/estudiante/{est_id}/actividades/{aid}/resolver"),
            json!({
                "actividadId": aid,
                "estudianteId": est_id,
                "respuestas": [
                    {"preguntaId": p1_id, "opcionId": p1_ok},
                    {"preguntaId": p2_id, "opcionId": p2_ok}
                ]
            }),
            Some(&est),
        )
        .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(r2["nota"], 5.0);

    // 3er intento: ambas incorrectas -> 0.0 (no acumuló respuestas previas!)
    let (st3, r3) = app
        .post(
            &format!("/api/estudiante/{est_id}/actividades/{aid}/resolver"),
            json!({
                "actividadId": aid,
                "estudianteId": est_id,
                "respuestas": [
                    {"preguntaId": p1_id, "opcionId": p1_bad},
                    {"preguntaId": p2_id, "opcionId": p2_bad}
                ]
            }),
            Some(&est),
        )
        .await;
    assert_eq!(st3, StatusCode::OK);
    assert_eq!(r3["nota"], 0.0);

    // Calificación manual fuera de escala -> 400; válida -> 200
    assert_eq!(
        app.put(
            &format!("/api/actividades/{aid}/notas/{est_id}?nota=50"),
            None,
            Some(&prof)
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.put(
            &format!("/api/actividades/{aid}/notas/{est_id}?nota=4.5"),
            None,
            Some(&prof)
        )
        .await
        .0,
        StatusCode::OK
    );

    // Dashboard del profesor devuelve todas las métricas esperadas
    let (st_dash, dash) = app.get("/api/profesor/dashboard", Some(&prof)).await;
    assert_eq!(st_dash, StatusCode::OK);
    assert!(dash["totalEstudiantes"].as_i64().unwrap() >= 6);
    assert!(dash["actividadesActivas"].as_i64().unwrap() >= 1);
    assert!(dash["entregasPendientes"].is_number());
}
