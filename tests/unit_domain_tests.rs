use chrono::NaiveTime;
use rep_server::error::ErrorCode;
use rep_server::models::TipoPregunta;
use rep_server::red::{
    TipoInterfaz, clasificar_interfaz, es_consulta_descubrimiento, validar_clave_hotspot,
    validar_ssid,
};
use rep_server::routes::horario::intervalos_se_cruzan;
use rep_server::services::almacenamiento::{
    AlmacenamientoArchivos, es_previsualizable, mime_for_extension,
};
use rep_server::services::politica::{
    calcular_puntuacion_pregunta, desempeno_decreto_1290, es_opcion_correcta,
    generar_retroalimentacion_correccion, redondear_nota, validar_documento_identidad,
    validar_fortaleza_contrasena, validar_nota,
};
use rep_server::services::reportes::{
    estudiantes_csv, pdf_simple, promedios_pdf, resultados_excel, resultados_pdf,
};
use tempfile::TempDir;

#[test]
fn escala_calificacion_valida_limites_y_nan() {
    assert!(validar_nota(Some(0.0)).is_ok());
    assert!(validar_nota(Some(3.5)).is_ok());
    assert!(validar_nota(Some(5.0)).is_ok());
    assert_eq!(
        validar_nota(Some(-0.1)).unwrap_err().code,
        ErrorCode::NOTA_FUERA_DE_ESCALA
    );
    assert_eq!(
        validar_nota(Some(5.1)).unwrap_err().code,
        ErrorCode::NOTA_FUERA_DE_ESCALA
    );
    assert_eq!(
        validar_nota(Some(f32::NAN)).unwrap_err().code,
        ErrorCode::NOTA_FUERA_DE_ESCALA
    );
    assert_eq!(
        validar_nota(None).unwrap_err().code,
        ErrorCode::NOTA_FUERA_DE_ESCALA
    );
}

#[test]
fn escala_calificacion_redondeo_y_decreto_1290() {
    assert_eq!(redondear_nota(Some(3.25)), Some(3.3));
    assert_eq!(redondear_nota(Some(1.6666)), Some(1.7));
    assert_eq!(redondear_nota(None), None);

    assert_eq!(desempeno_decreto_1290(Some(4.6), 3.0), Some("SUPERIOR"));
    assert_eq!(desempeno_decreto_1290(Some(4.0), 3.0), Some("ALTO"));
    assert_eq!(desempeno_decreto_1290(Some(3.0), 3.0), Some("BASICO"));
    assert_eq!(desempeno_decreto_1290(Some(2.9), 3.0), Some("BAJO"));
    assert_eq!(desempeno_decreto_1290(None, 3.0), None);
}

#[test]
fn correccion_service_reglas_completas() {
    assert!(es_opcion_correcta(Some(true)));
    assert!(!es_opcion_correcta(Some(false)));
    assert!(!es_opcion_correcta(None));

    assert_eq!(
        calcular_puntuacion_pregunta(TipoPregunta::OpcionMultiple, Some(true)),
        1.0
    );
    assert_eq!(
        calcular_puntuacion_pregunta(TipoPregunta::OpcionMultiple, Some(false)),
        0.0
    );
    assert_eq!(
        calcular_puntuacion_pregunta(TipoPregunta::RespuestaAbierta, Some(true)),
        0.0
    );

    let ok_fb = generar_retroalimentacion_correccion(
        Some(TipoPregunta::OpcionMultiple),
        true,
        Some("2x"),
        Some(true),
        Some("2x"),
        None,
    );
    assert!(ok_fb.contains("¡Correcto!") && ok_fb.contains("2x"));

    let bad_fb = generar_retroalimentacion_correccion(
        Some(TipoPregunta::OpcionMultiple),
        true,
        Some("x"),
        Some(false),
        Some("2x"),
        None,
    );
    assert!(bad_fb.contains("Incorrecto") && bad_fb.contains("2x"));

    let empty_fb = generar_retroalimentacion_correccion(
        Some(TipoPregunta::OpcionMultiple),
        false,
        None,
        None,
        None,
        None,
    );
    assert_eq!(empty_fb, "No respondió esta pregunta");
}

#[test]
fn documento_identidad_policy_reglas_colombia() {
    assert!(validar_documento_identidad("CC", "1020304050", Some(25)).is_ok());
    assert!(validar_documento_identidad("CC", "123456", Some(18)).is_ok());
    assert!(validar_documento_identidad("TI", "1098765432", Some(17)).is_ok());

    assert_eq!(
        validar_documento_identidad("CC", "12345678", Some(15))
            .unwrap_err()
            .code,
        ErrorCode::DOCUMENTO_CC_MENOR_DE_EDAD
    );
    assert_eq!(
        validar_documento_identidad("TI", "1098765432", Some(18))
            .unwrap_err()
            .code,
        ErrorCode::DOCUMENTO_TI_MAYOR_DE_EDAD
    );
    assert_eq!(
        validar_documento_identidad("TI", "363636", Some(16))
            .unwrap_err()
            .code,
        ErrorCode::DOCUMENTO_LONGITUD_INVALIDA
    );
    assert_eq!(
        validar_documento_identidad("CC", "12345", Some(25))
            .unwrap_err()
            .code,
        ErrorCode::DOCUMENTO_LONGITUD_INVALIDA
    );
    assert_eq!(
        validar_documento_identidad("CC", "12345ABC", Some(25))
            .unwrap_err()
            .code,
        ErrorCode::DOCUMENTO_FORMATO_INVALIDO
    );
}

#[test]
fn fortaleza_contrasena_valida_requisitos() {
    assert!(validar_fortaleza_contrasena("Segura2026", "10203040").is_ok());
    assert_eq!(
        validar_fortaleza_contrasena("Corta1", "10203040")
            .unwrap_err()
            .code,
        ErrorCode::CONTRASENA_DEBIL
    );
    assert_eq!(
        validar_fortaleza_contrasena("soloLetrasSinNum", "10203040")
            .unwrap_err()
            .code,
        ErrorCode::CONTRASENA_DEBIL
    );
    assert_eq!(
        validar_fortaleza_contrasena("123456789", "10203040")
            .unwrap_err()
            .code,
        ErrorCode::CONTRASENA_DEBIL
    );
    assert_eq!(
        validar_fortaleza_contrasena("abc12345", "ABC12345")
            .unwrap_err()
            .code,
        ErrorCode::CONTRASENA_DEBIL
    );
}

#[test]
fn horario_intervalos_contiguos_no_se_cruzan() {
    let t08 = NaiveTime::from_hms_opt(8, 0, 0).unwrap();
    let t09 = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
    let t0930 = NaiveTime::from_hms_opt(9, 30, 0).unwrap();
    let t10 = NaiveTime::from_hms_opt(10, 0, 0).unwrap();

    assert!(!intervalos_se_cruzan(t08, t09, t09, t10));
    assert!(intervalos_se_cruzan(t08, t0930, t09, t10));
    assert!(intervalos_se_cruzan(t08, t10, t09, t0930));
}

#[test]
fn almacenamiento_seguridad_svg_y_path_traversal() {
    assert_eq!(mime_for_extension("png"), Some("image/png"));
    assert_eq!(mime_for_extension("svg"), Some("image/svg+xml"));
    assert_eq!(mime_for_extension("exe"), None);

    // SVG nunca es previsualizable inline (protección XSS)
    assert!(es_previsualizable("image/png"));
    assert!(es_previsualizable("application/pdf"));
    assert!(!es_previsualizable("image/svg+xml"));

    assert_eq!(
        AlmacenamientoArchivos::nombre_seguro(Some("../../evil\"name\r\n.png")),
        "evil_name__.png"
    );

    let tmp = TempDir::new().unwrap();
    let store = AlmacenamientoArchivos::new(tmp.path().to_path_buf(), 1024 * 1024);
    assert!(store.resolver("preguntas/test.png").is_ok());
    assert_eq!(
        store.resolver("../../etc/passwd").unwrap_err().code,
        ErrorCode::VALIDACION_FALLIDA
    );
}

#[test]
fn red_clasificacion_interfaces_y_validaciones_hotspot() {
    assert_eq!(clasificar_interfaz("docker0", "docker0"), TipoInterfaz::Virtual);
    assert_eq!(clasificar_interfaz("bnep0", "Bluetooth"), TipoInterfaz::Bluetooth);
    assert_eq!(clasificar_interfaz("wlan0", "Wi-Fi"), TipoInterfaz::Wifi);
    assert_eq!(clasificar_interfaz("enp3s0", "Ethernet"), TipoInterfaz::Ethernet);
    assert_eq!(clasificar_interfaz("custom0", "unknown"), TipoInterfaz::Otra);

    assert!(es_consulta_descubrimiento("REP?"));
    assert!(es_consulta_descubrimiento(r#"{"rep":"buscar","v":1}"#));
    assert!(!es_consulta_descubrimiento("hola"));

    assert!(validar_ssid(Some("Colegio_REP-1")).is_ok());
    assert!(validar_ssid(Some("Bad;SSID$")).is_err());
    assert!(validar_clave_hotspot(Some("ClaveSegura123")).is_ok());
    assert!(validar_clave_hotspot(Some("corta")).is_err());
    assert!(validar_clave_hotspot(Some("con$dolar123")).is_err());
}

#[test]
fn generadores_reportes_pdf_excel_y_csv() {
    let p = pdf_simple("Boletín Académico", "Año lectivo · 2026");
    assert!(p.starts_with(b"%PDF-1.4"));
    assert!(p.ends_with(b"%%EOF\n"));

    let rp = resultados_pdf("Quiz: Derivadas", &[("Valentina".into(), Some(4.8))]);
    assert!(rp.starts_with(b"%PDF-1.4"));

    let pp = promedios_pdf(1, 2, &[(10, 4.25)]);
    assert!(pp.starts_with(b"%PDF-1.4"));

    let xlsx = resultados_excel(&[("Valentina".into(), Some(4.8))]).unwrap();
    assert!(xlsx.starts_with(b"PK"));

    let csv = estudiantes_csv(&[(1, "Valentina".into(), "v@demo.edu".into(), "activo".into())]);
    assert_eq!(csv, "ID,Nombre,Correo,Estado\n1,\"Valentina\",v@demo.edu,activo");
}

#[tokio::test]
async fn bcrypt_cost_default_alineado_con_spring_y_compatible_con_otros_costes() {
    use rep_server::security::jwt::{DEFAULT_BCRYPT_COST, hash_password, verify_password};

    assert_eq!(DEFAULT_BCRYPT_COST, 10);
    let h10 = hash_password("Demo12345".into(), DEFAULT_BCRYPT_COST)
        .await
        .unwrap();
    assert!(h10.starts_with("$2b$10$") || h10.starts_with("$2a$10$"));
    assert!(verify_password("Demo12345".into(), h10).await.unwrap());

    // También debe verificar hashes con coste diferente (p. ej. cuentas heredadas o coste 4/12)
    let h4 = hash_password("Demo12345".into(), 4).await.unwrap();
    assert!(verify_password("Demo12345".into(), h4).await.unwrap());
}

#[test]
fn server_host_default_y_validacion() {
    use rep_server::config::parse_server_host;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    // Sin valor o vacío conserva estrictamente 0.0.0.0
    assert_eq!(
        parse_server_host(None).unwrap(),
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    );
    assert_eq!(
        parse_server_host(Some("   ")).unwrap(),
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    );
    assert_eq!(
        parse_server_host(Some("0.0.0.0")).unwrap(),
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    );
    // Modo escritorio (solo loopback)
    assert_eq!(
        parse_server_host(Some("127.0.0.1")).unwrap(),
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    );
    assert_eq!(
        parse_server_host(Some("localhost")).unwrap(),
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    );
    // IP de interfaz LAN específica e IPv6 loopback
    assert_eq!(
        parse_server_host(Some("192.168.1.50")).unwrap(),
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))
    );
    assert_eq!(
        parse_server_host(Some("::1")).unwrap(),
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    );
    // Valor inválido rechazado explícitamente
    assert!(parse_server_host(Some("no-es-una-ip")).is_err());
}
