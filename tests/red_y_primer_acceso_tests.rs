mod common;

use axum::http::{Method, StatusCode};
use common::TestApp;
use rep_server::config::AppConfig;
use rep_server::db_fetch_all;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use tempfile::TempDir;
use tokio::net::UdpSocket;

#[tokio::test]
async fn primer_acceso_solo_una_vez_en_loopback_y_bloqueo_cambio_contrasena() {
    let temp = TempDir::new().unwrap();
    let mut cfg = AppConfig::for_testing(temp.path());
    // Sin contraseña fija -> genera provisional con debe_cambiar_contrasena = true
    cfg.admin_initial_password = None;
    let app = TestApp::with_config(cfg, temp).await;

    // Desde IP externa -> nunca se muestra
    let external_ip = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)), 50000);
    let (st_ext, _, b_ext) = app
        .request_raw(
            Method::GET,
            "/admin/primer-acceso",
            None,
            None,
            None,
            Some(external_ip),
        )
        .await;
    assert_eq!(st_ext, StatusCode::OK);
    let v_ext: Value = serde_json::from_slice(&b_ext).unwrap();
    assert_eq!(v_ext["mostrar"], false);
    assert!(v_ext.get("contrasena").is_none());

    // Primera llamada desde loopback -> muestra credencial
    let local_ip = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 50001);
    let (st1, _, b1) = app
        .request_raw(
            Method::GET,
            "/admin/primer-acceso",
            None,
            None,
            None,
            Some(local_ip),
        )
        .await;
    assert_eq!(st1, StatusCode::OK);
    let v1: Value = serde_json::from_slice(&b1).unwrap();
    assert_eq!(v1["mostrar"], true);
    let prov = v1["contrasena"].as_str().unwrap().to_string();
    assert!(!prov.is_empty());

    // Segunda llamada desde loopback -> ya no se vuelve a mostrar
    let (_, _, b2) = app
        .request_raw(
            Method::GET,
            "/admin/primer-acceso",
            None,
            None,
            None,
            Some(local_ip),
        )
        .await;
    let v2: Value = serde_json::from_slice(&b2).unwrap();
    assert_eq!(v2["mostrar"], false);
    assert!(v2.get("contrasena").is_none());

    // Login con provisional -> usuario.debeCambiarContrasena == true
    let (st_l, login_v) = app.login("22", &prov).await;
    assert_eq!(st_l, StatusCode::OK);
    assert_eq!(login_v["usuario"]["debeCambiarContrasena"], true);
    let tok = login_v["token"].as_str().unwrap();

    // Mientras no cambie contraseña, /api/admin/usuarios -> 403 CAMBIO_CONTRASENA_OBLIGATORIO
    let (st_blk, err_blk) = app.get("/api/admin/usuarios", Some(tok)).await;
    assert_eq!(st_blk, StatusCode::FORBIDDEN);
    assert_eq!(err_blk["code"], "CAMBIO_CONTRASENA_OBLIGATORIO");

    // Pero /api/admin/perfil sí responde 200
    let (st_perf, perf) = app.get("/api/admin/perfil", Some(tok)).await;
    assert_eq!(st_perf, StatusCode::OK);
    assert_eq!(perf["debeCambiarContrasena"], true);

    // Cambiar contraseña -> entrega nuevo token y desbloquea toda la API
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (st_chg, chg) = app
        .put(
            "/api/admin/perfil/contrasena",
            Some(json!({"actual": prov, "nueva": "NuevaAdmin2026"})),
            Some(tok),
        )
        .await;
    assert_eq!(st_chg, StatusCode::OK);
    let new_tok = chg["token"].as_str().unwrap();

    let (st_ok, _) = app.get("/api/admin/usuarios", Some(new_tok)).await;
    assert_eq!(st_ok, StatusCode::OK);
}

#[tokio::test]
async fn limite_login_solo_cuenta_fallidos_y_bloquea_con_429() {
    let temp = TempDir::new().unwrap();
    let mut cfg = AppConfig::for_testing(temp.path());
    cfg.login_max_intentos = 3;
    let app = TestApp::with_config(cfg, temp).await;

    // 6 logins correctos consecutivos NO bloquean
    for _ in 0..6 {
        let (st, _) = app.login("22", "AdminTest123").await;
        assert_eq!(st, StatusCode::OK);
    }

    // 3 intentos fallidos -> 401
    for _ in 0..3 {
        let (st, _) = app.login("22", "Incorrecta").await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }

    // 4to intento (incluso con clave correcta!) -> 429 DEMASIADAS_SOLICITUDES
    let (st_429, err) = app.login("22", "AdminTest123").await;
    assert_eq!(st_429, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(err["code"], "DEMASIADAS_SOLICITUDES");
}

#[tokio::test]
async fn descubrimiento_udp_responde_con_identidad_e_ignora_otros_mensajes() {
    let temp = TempDir::new().unwrap();
    let mut cfg = AppConfig::for_testing(temp.path());
    cfg.descubrimiento_activo = true;
    cfg.descubrimiento_puerto = 0; // puerto efímero libre asignado por el SO
    cfg.anuncio_puerto = 0;
    cfg.mdns_activo = false;
    let app = TestApp::with_config(cfg, temp).await;

    app.state.red.iniciar_descubrimiento();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let udp_port = app.state.red.puerto_udp_real();
    assert!(udp_port > 0, "puerto UDP debe estar asignado");

    let (_, pub_info) = app.get("/api/public/servidor", None).await;
    let expected_id = pub_info["id"].as_str().unwrap();
    assert_eq!(expected_id.len(), 36);

    let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let target = SocketAddr::from(([127, 0, 0, 1], udp_port));

    // Mensaje no válido ("hola") debe ignorarse (timeout)
    client.send_to(b"hola", target).await.unwrap();
    let mut buf = [0u8; 1024];
    let ignored = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        client.recv_from(&mut buf),
    )
    .await;
    assert!(ignored.is_err(), "no debería responder a mensajes ajenos");

    // Consulta válida de búsqueda
    client
        .send_to(br#"{"rep":"buscar","v":1}"#, target)
        .await
        .unwrap();
    let (n, _) = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        client.recv_from(&mut buf),
    )
    .await
    .expect("timeout UDP")
    .unwrap();
    let resp: Value = serde_json::from_slice(&buf[..n]).unwrap();
    assert_eq!(resp["rep"], "servidor");
    assert_eq!(resp["id"], expected_id);
    assert_eq!(resp["nombre"], "Servidor de pruebas");

    app.state.red.detener_descubrimiento();
}

#[tokio::test]
async fn demo_data_seeder_crea_escenario_completo_y_es_idempotente() {
    let app = TestApp::with_demo().await;

    let profs = db_fetch_all!(&app.state.db, "SELECT id FROM profesores").unwrap();
    let ests = db_fetch_all!(&app.state.db, "SELECT id FROM estudiantes").unwrap();
    let acts = db_fetch_all!(&app.state.db, "SELECT id, activa FROM actividades").unwrap();
    let resps = db_fetch_all!(
        &app.state.db,
        "SELECT entregado, calificado_por, nota FROM respuestas_estudiante"
    )
    .unwrap();
    let recs = db_fetch_all!(&app.state.db, "SELECT id FROM recursos").unwrap();
    let asists = db_fetch_all!(&app.state.db, "SELECT id FROM asistencias").unwrap();

    assert_eq!(profs.len(), 3);
    assert_eq!(ests.len(), 10);
    assert!(acts.len() >= 10);
    assert!(acts.iter().any(|r| !r.get_bool("activa")));
    assert!(resps.iter().any(|r| !r.get_bool("entregado")));
    assert!(
        resps
            .iter()
            .any(|r| r.get_bool("entregado") && r.get_opt_i64("calificado_por").is_none())
    );
    assert!(
        resps
            .iter()
            .any(|r| r.get_bool("entregado") && r.get_opt_i64("calificado_por").is_some())
    );
    for r in &resps {
        if let Some(n) = r.get_opt_f32("nota") {
            assert!((0.0..=5.0).contains(&n), "nota fuera de rango: {n}");
        }
    }
    assert_eq!(recs.len(), 5);
    assert!(!asists.is_empty());

    // Idempotencia: volver a ejecutar no duplica datos
    rep_server::services::bootstrap::sembrar_demo_si_aplica(&app.state)
        .await
        .unwrap();
    let profs2 = db_fetch_all!(&app.state.db, "SELECT id FROM profesores").unwrap();
    assert_eq!(profs2.len(), 3);
}
