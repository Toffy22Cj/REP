use crate::config::{AppConfig, RepHome};
use crate::error::{AppError, AppResult, ErrorCode};
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::UdpSocket;
use tokio::sync::watch;

pub const MULTICAST_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 47, 80);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TipoInterfaz {
    Ethernet,
    Wifi,
    Bluetooth,
    Hotspot,
    Virtual,
    Otra,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterfazRed {
    pub nombre: String,
    pub descripcion: String,
    pub tipo: TipoInterfaz,
    pub ip: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClienteVisto {
    pub ip: String,
    pub cuando: String,
}

#[derive(Debug, Clone)]
struct RedProps {
    nombre: String,
    descubrimiento: bool,
}

pub struct RedService {
    server_id: String,
    version: String,
    puerto_http: u16,
    puerto_descubrimiento: u16,
    puerto_anuncio: u16,
    intervalo_anuncio_seg: u64,
    hotspot_permitido: bool,
    mdns_activo: bool,
    rep_home: RepHome,
    props: Mutex<RedProps>,
    clientes: DashMap<String, DateTime<Utc>>,
    escuchando: AtomicBool,
    mdns_anunciando: AtomicBool,
    mdns_daemon: Mutex<Option<mdns_sd::ServiceDaemon>>,
    stop_tx: Mutex<Option<watch::Sender<bool>>>,
    actual_udp_port: Mutex<u16>,
}

impl RedService {
    pub fn new(config: &AppConfig) -> Arc<Self> {
        let server_id = config.load_or_create_server_id();
        let default_name = config.red_nombre_default.clone().unwrap_or_else(|| {
            let host = hostname::get()
                .ok()
                .and_then(|h| h.into_string().ok())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "servidor".to_string());
            format!("REP · {host}")
        });

        let mut nombre = default_name;
        let mut descubrimiento = config.descubrimiento_activo;

        let props_path = config.rep_home.path("red.properties");
        if let Ok(content) = std::fs::read_to_string(&props_path) {
            for line in content.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    match k.trim() {
                        "nombre" if !v.trim().is_empty() => nombre = v.trim().to_string(),
                        "descubrimiento" => {
                            descubrimiento = matches!(
                                v.trim().to_ascii_lowercase().as_str(),
                                "true" | "1" | "yes"
                            );
                        }
                        _ => {}
                    }
                }
            }
        }

        Arc::new(Self {
            server_id,
            version: config.version.clone(),
            puerto_http: config.port,
            puerto_descubrimiento: config.descubrimiento_puerto,
            puerto_anuncio: config.anuncio_puerto,
            intervalo_anuncio_seg: config.anuncio_intervalo_segundos.max(1),
            hotspot_permitido: config.hotspot_permitido,
            mdns_activo: config.mdns_activo,
            rep_home: config.rep_home.clone(),
            props: Mutex::new(RedProps {
                nombre,
                descubrimiento,
            }),
            clientes: DashMap::new(),
            escuchando: AtomicBool::new(false),
            mdns_anunciando: AtomicBool::new(false),
            mdns_daemon: Mutex::new(None),
            stop_tx: Mutex::new(None),
            actual_udp_port: Mutex::new(config.descubrimiento_puerto),
        })
    }

    pub fn id(&self) -> &str {
        &self.server_id
    }

    pub fn nombre(&self) -> String {
        self.props.lock().expect("props").nombre.clone()
    }

    pub fn descubrimiento_activo(&self) -> bool {
        self.props.lock().expect("props").descubrimiento
    }

    pub fn escuchando(&self) -> bool {
        self.escuchando.load(Ordering::Relaxed)
    }

    pub fn puerto_udp_real(&self) -> u16 {
        *self.actual_udp_port.lock().expect("udp port")
    }

    pub fn identidad_publica(&self) -> Value {
        json!({
            "rep": "servidor",
            "id": self.server_id,
            "nombre": self.nombre(),
            "version": self.version,
            "puerto": self.puerto_http
        })
    }

    pub fn payload_descubrimiento(&self) -> String {
        json!({
            "rep": "servidor",
            "v": 1,
            "id": self.server_id,
            "nombre": self.nombre(),
            "version": self.version,
            "puerto": self.puerto_http
        })
        .to_string()
    }

    pub fn actualizar(&self, nombre: Option<&str>, descubrimiento: Option<bool>) -> AppResult<bool> {
        let mut changed_disc = false;
        let (final_name, final_disc) = {
            let mut g = self.props.lock().expect("props");
            if let Some(n) = nombre.map(str::trim).filter(|s| !s.is_empty()) {
                g.nombre = n.to_string();
            }
            if let Some(d) = descubrimiento {
                if g.descubrimiento != d {
                    changed_disc = true;
                }
                g.descubrimiento = d;
            }
            (g.nombre.clone(), g.descubrimiento)
        };

        let path = self.rep_home.path("red.properties");
        let content = format!(
            "# Configuracion de red REP\nnombre={final_name}\ndescubrimiento={final_disc}\n"
        );
        std::fs::write(&path, content).map_err(|e| {
            AppError::with_message(
                ErrorCode::OPERACION_NO_PERMITIDA,
                format!("No se pudo guardar red.properties: {e}"),
            )
        })?;

        Ok(changed_disc)
    }

    pub fn registrar_cliente(&self, ip: String) {
        if self.clientes.len() > 200 {
            let cutoff = Utc::now() - chrono::Duration::seconds(3600);
            self.clientes.retain(|_, ts| *ts >= cutoff);
        }
        self.clientes.insert(ip, Utc::now());
    }

    pub fn clientes_recientes(&self) -> Vec<ClienteVisto> {
        let mut list: Vec<(String, DateTime<Utc>)> = self
            .clientes
            .iter()
            .map(|e| (e.key().clone(), *e.value()))
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.1));
        list.truncate(50);
        list.into_iter()
            .map(|(ip, ts)| ClienteVisto {
                ip,
                cuando: ts.to_rfc3339(),
            })
            .collect()
    }

    pub fn interfaces(&self) -> Vec<InterfazRed> {
        let Ok(ifaces) = if_addrs::get_if_addrs() else {
            return Vec::new();
        };
        let mut out: Vec<InterfazRed> = ifaces
            .into_iter()
            .filter_map(|iface| {
                if iface.is_loopback() {
                    return None;
                }
                let IpAddr::V4(ipv4) = iface.ip() else {
                    return None;
                };
                let tipo = clasificar_interfaz(&iface.name, &iface.name);
                let ip = ipv4.to_string();
                let url = format!("http://{ip}:{}", self.puerto_http);
                Some(InterfazRed {
                    nombre: iface.name.clone(),
                    descripcion: iface.name,
                    tipo,
                    ip,
                    url,
                })
            })
            .collect();

        out.sort_by(|a, b| {
            let a_virt = a.tipo == TipoInterfaz::Virtual;
            let b_virt = b.tipo == TipoInterfaz::Virtual;
            a_virt.cmp(&b_virt).then_with(|| a.nombre.cmp(&b.nombre))
        });
        out
    }

    pub async fn estado_completo(&self) -> Value {
        let hotspot = self.estado_hotspot().await;
        json!({
            "id": self.server_id,
            "nombre": self.nombre(),
            "version": self.version,
            "puertoHttp": self.puerto_http,
            "descubrimiento": {
                "activo": self.descubrimiento_activo(),
                "escuchando": self.escuchando(),
                "puerto": self.puerto_udp_real(),
                "puertoAnuncio": self.puerto_anuncio,
                "mdns": self.mdns_anunciando.load(Ordering::Relaxed)
            },
            "interfaces": self.interfaces(),
            "clientesRecientes": self.clientes_recientes(),
            "hotspot": hotspot
        })
    }

    // =========================================================================
    // Descubrimiento UDP + Multicast + mDNS
    // =========================================================================

    pub fn iniciar_descubrimiento(self: &Arc<Self>) {
        self.detener_descubrimiento();
        if !self.descubrimiento_activo() {
            return;
        }

        if self.mdns_activo {
            self.iniciar_mdns();
        }

        let (tx, mut rx) = watch::channel(false);
        *self.stop_tx.lock().expect("stop_tx") = Some(tx);

        let socket = match bind_udp_discovery_socket(self.puerto_descubrimiento) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(
                    "No se pudo abrir socket UDP de descubrimiento en puerto {}: {e}",
                    self.puerto_descubrimiento
                );
                self.escuchando.store(false, Ordering::Relaxed);
                return;
            }
        };

        let local_port = socket
            .local_addr()
            .map(|a| a.port())
            .unwrap_or(self.puerto_descubrimiento);
        *self.actual_udp_port.lock().expect("udp port") = local_port;
        self.escuchando.store(true, Ordering::Relaxed);

        let svc_listener = Arc::clone(self);
        let tokio_sock = match UdpSocket::from_std(socket) {
            Ok(s) => Arc::new(s),
            Err(e) => {
                tracing::warn!("No se pudo convertir socket UDP a Tokio: {e}");
                self.escuchando.store(false, Ordering::Relaxed);
                return;
            }
        };

        let sock_recv = Arc::clone(&tokio_sock);
        let mut rx_announcer = rx.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            let sec_epoch = AtomicU64::new(0);
            let sec_count = AtomicU32::new(0);
            loop {
                tokio::select! {
                    _ = rx.changed() => {
                        if *rx.borrow() {
                            break;
                        }
                    }
                    res = sock_recv.recv_from(&mut buf) => {
                        let Ok((n, peer)) = res else {
                            continue;
                        };
                        let texto = String::from_utf8_lossy(&buf[..n]).trim().to_string();
                        if !es_consulta_descubrimiento(&texto) {
                            continue;
                        }
                        // Rate limit: máximo 50 respuestas por segundo
                        let now_sec = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        if sec_epoch.swap(now_sec, Ordering::Relaxed) != now_sec {
                            sec_count.store(0, Ordering::Relaxed);
                        }
                        if sec_count.fetch_add(1, Ordering::Relaxed) >= 50 {
                            continue;
                        }
                        let payload = svc_listener.payload_descubrimiento();
                        let _ = sock_recv.send_to(payload.as_bytes(), peer).await;
                        svc_listener.registrar_cliente(peer.ip().to_string());
                    }
                }
            }
            svc_listener.escuchando.store(false, Ordering::Relaxed);
        });

        // Anunciador periódico por broadcast/multicast
        if self.puerto_anuncio > 0 {
            let svc_ann = Arc::clone(self);
            let sock_send = tokio_sock;
            tokio::spawn(async move {
                let mut interval =
                    tokio::time::interval(Duration::from_secs(svc_ann.intervalo_anuncio_seg));
                // Retardo inicial breve de 1 segundo
                tokio::time::sleep(Duration::from_secs(1)).await;
                loop {
                    tokio::select! {
                        _ = rx_announcer.changed() => {
                            if *rx_announcer.borrow() {
                                break;
                            }
                        }
                        _ = interval.tick() => {
                            let payload = svc_ann.payload_descubrimiento();
                            let bytes = payload.as_bytes();
                            let port = svc_ann.puerto_anuncio;
                            let _ = sock_send.send_to(bytes, SocketAddrV4::new(Ipv4Addr::BROADCAST, port)).await;
                            let _ = sock_send.send_to(bytes, SocketAddrV4::new(MULTICAST_GROUP, port)).await;
                        }
                    }
                }
            });
        }
    }

    pub fn detener_descubrimiento(&self) {
        if let Some(tx) = self.stop_tx.lock().expect("stop_tx").take() {
            let _ = tx.send(true);
        }
        self.escuchando.store(false, Ordering::Relaxed);
        self.detener_mdns();
    }

    pub fn reconfigurar(self: &Arc<Self>) {
        self.detener_descubrimiento();
        if self.descubrimiento_activo() {
            self.iniciar_descubrimiento();
        }
    }

    fn iniciar_mdns(&self) {
        let Ok(daemon) = mdns_sd::ServiceDaemon::new() else {
            return;
        };
        let short_id: String = self.server_id.chars().take(8).collect();
        let host = format!("rep-{short_id}.local.");
        let mut properties = std::collections::HashMap::new();
        properties.insert("id".to_string(), self.server_id.clone());
        properties.insert("version".to_string(), self.version.clone());
        properties.insert("api".to_string(), "/api".to_string());

        let ips: Vec<IpAddr> = self
            .interfaces()
            .into_iter()
            .filter(|i| i.tipo != TipoInterfaz::Virtual)
            .filter_map(|i| i.ip.parse().ok())
            .collect();

        if ips.is_empty() {
            let _ = daemon.shutdown();
            return;
        }

        if let Ok(info) = mdns_sd::ServiceInfo::new(
            "_rep._tcp.local.",
            &self.nombre(),
            &host,
            ips.as_slice(),
            self.puerto_http,
            properties,
        )
            && daemon.register(info).is_ok() {
                self.mdns_anunciando.store(true, Ordering::Relaxed);
                *self.mdns_daemon.lock().expect("mdns") = Some(daemon);
                return;
            }
        let _ = daemon.shutdown();
    }

    fn detener_mdns(&self) {
        self.mdns_anunciando.store(false, Ordering::Relaxed);
        if let Some(d) = self.mdns_daemon.lock().expect("mdns").take() {
            let _ = d.shutdown();
        }
    }

    // =========================================================================
    // Hotspot (nmcli en Linux)
    // =========================================================================

    pub fn sistema_operativo() -> &'static str {
        if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        }
    }

    pub fn instrucciones_hotspot() -> &'static str {
        match Self::sistema_operativo() {
            "windows" => {
                "Windows: Configuración › Red e Internet › Zona con cobertura inalámbrica móvil. Active «Compartir mi conexión», elija Wi-Fi, y anote el nombre y la contraseña de red para los demás equipos. Funciona aunque no haya internet."
            }
            "macos" => {
                "macOS: Ajustes del Sistema › General › Compartir › Compartir Internet. También puede usar un router o punto de acceso."
            }
            _ => {
                "Linux: requiere NetworkManager (nmcli) y una tarjeta Wi-Fi que admita modo punto de acceso."
            }
        }
    }

    pub fn hotspot_soportado(&self) -> bool {
        if !self.hotspot_permitido || !cfg!(target_os = "linux") {
            return false;
        }
        find_nmcli().is_some()
    }

    pub async fn estado_hotspot(&self) -> Value {
        let soportado = self.hotspot_soportado();
        let mut map = serde_json::Map::new();
        map.insert("permitido".into(), Value::Bool(self.hotspot_permitido));
        map.insert("sistema".into(), Value::String(Self::sistema_operativo().into()));
        map.insert("soportado".into(), Value::Bool(soportado));
        if soportado {
            let activo = self.hotspot_activo().await;
            map.insert("activo".into(), Value::Bool(activo));
        }
        map.insert(
            "instrucciones".into(),
            Value::String(Self::instrucciones_hotspot().into()),
        );
        Value::Object(map)
    }

    async fn hotspot_activo(&self) -> bool {
        let Some(nmcli) = find_nmcli() else {
            return false;
        };
        let fut = tokio::process::Command::new(nmcli)
            .args(["-t", "-f", "NAME", "connection", "show", "--active"])
            .output();
        match tokio::time::timeout(Duration::from_secs(30), fut).await {
            Ok(Ok(out)) if out.status.success() => String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|l| l.trim() == "Hotspot"),
            _ => false,
        }
    }

    pub async fn activar_hotspot(&self, ssid: Option<&str>, clave: Option<&str>) -> AppResult<()> {
        if !self.hotspot_soportado() {
            return Err(AppError::new(ErrorCode::HOTSPOT_NO_SOPORTADO));
        }
        let ssid = validar_ssid(ssid)?;
        let clave = validar_clave_hotspot(clave)?;
        let nmcli = find_nmcli().ok_or_else(|| AppError::new(ErrorCode::HOTSPOT_NO_SOPORTADO))?;

        let fut = tokio::process::Command::new(nmcli)
            .args([
                "device", "wifi", "hotspot", "con-name", "Hotspot", "ssid", &ssid, "password",
                &clave,
            ])
            .output();

        match tokio::time::timeout(Duration::from_secs(30), fut).await {
            Ok(Ok(out)) if out.status.success() => Ok(()),
            _ => Err(AppError::new(ErrorCode::HOTSPOT_FALLO)),
        }
    }

    pub async fn desactivar_hotspot(&self) -> AppResult<()> {
        if !self.hotspot_soportado() {
            return Err(AppError::new(ErrorCode::HOTSPOT_NO_SOPORTADO));
        }
        let nmcli = find_nmcli().ok_or_else(|| AppError::new(ErrorCode::HOTSPOT_NO_SOPORTADO))?;

        let fut = tokio::process::Command::new(nmcli)
            .args(["connection", "down", "Hotspot"])
            .output();

        match tokio::time::timeout(Duration::from_secs(30), fut).await {
            Ok(Ok(out)) if out.status.success() => Ok(()),
            _ => Err(AppError::new(ErrorCode::HOTSPOT_FALLO)),
        }
    }
}

pub fn es_consulta_descubrimiento(texto: &str) -> bool {
    let t = texto.trim();
    t == "REP?" || (t.starts_with('{') && t.contains("\"rep\"") && t.contains("\"buscar\""))
}

pub fn clasificar_interfaz(nombre: &str, descripcion: &str) -> TipoInterfaz {
    static RE_VIRTUAL: OnceLock<Regex> = OnceLock::new();
    static RE_BT: OnceLock<Regex> = OnceLock::new();
    static RE_HOTSPOT: OnceLock<Regex> = OnceLock::new();
    static RE_WIFI: OnceLock<Regex> = OnceLock::new();
    static RE_ETH: OnceLock<Regex> = OnceLock::new();

    let combined = format!("{nombre} {descripcion}").to_ascii_lowercase();

    let re_virtual = RE_VIRTUAL.get_or_init(|| {
        Regex::new(r"(docker|veth|br-|virbr|vmnet|vbox|virtualbox|hyper-v|tun|tap|tailscale|zerotier|wg\d)").unwrap()
    });
    if re_virtual.is_match(&combined) {
        return TipoInterfaz::Virtual;
    }

    let re_bt = RE_BT.get_or_init(|| Regex::new(r"(bnep|bluetooth|bt-pan|btpan)").unwrap());
    if re_bt.is_match(&combined) {
        return TipoInterfaz::Bluetooth;
    }

    let re_hs = RE_HOTSPOT.get_or_init(|| {
        Regex::new(r"(wi-fi direct|hosted network|hotspot|ap\d|uap|local area connection\*)")
            .unwrap()
    });
    if re_hs.is_match(&combined) {
        return TipoInterfaz::Hotspot;
    }

    let re_wifi =
        RE_WIFI.get_or_init(|| Regex::new(r"(wlan|wlp|wifi|wi-fi|wireless|802\.11)").unwrap());
    if re_wifi.is_match(&combined) {
        return TipoInterfaz::Wifi;
    }

    let re_eth = RE_ETH
        .get_or_init(|| Regex::new(r"(eth|enp|eno|ens|en\d|ethernet|realtek|intel.*gigabit)").unwrap());
    if re_eth.is_match(&combined) {
        return TipoInterfaz::Ethernet;
    }

    TipoInterfaz::Otra
}

pub fn validar_ssid(ssid: Option<&str>) -> AppResult<String> {
    static RE_SSID: OnceLock<Regex> = OnceLock::new();
    let re = RE_SSID.get_or_init(|| Regex::new(r"^[\p{L}\p{N} ._-]{1,32}$").unwrap());
    let s = ssid.unwrap_or("").trim();
    if !re.is_match(s) {
        let mut details = BTreeMap::new();
        details.insert(
            "ssid".to_string(),
            Value::String("1 a 32 caracteres: letras, números, espacio, punto, guion".into()),
        );
        return Err(AppError::with_details(
            ErrorCode::CAMPOS_INVALIDOS,
            None,
            details,
        ));
    }
    Ok(s.to_string())
}

pub fn validar_clave_hotspot(clave: Option<&str>) -> AppResult<String> {
    let s = clave.unwrap_or("");
    let ok = (8..=63).contains(&s.len())
        && s.bytes().all(|b| {
            (0x21..=0x7E).contains(&b) && !matches!(b, b'"' | b'\'' | b'\\' | b'`' | b'$')
        });
    if !ok {
        let mut details = BTreeMap::new();
        details.insert(
            "clave".to_string(),
            Value::String(r"8 a 63 caracteres, sin comillas, \, ` ni $".into()),
        );
        return Err(AppError::with_details(
            ErrorCode::CAMPOS_INVALIDOS,
            None,
            details,
        ));
    }
    Ok(s.to_string())
}

fn find_nmcli() -> Option<std::path::PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join("nmcli");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn bind_udp_discovery_socket(port: u16) -> std::io::Result<std::net::UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    let _ = sock.set_reuse_address(true);
    let _ = sock.set_broadcast(true);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    sock.bind(&addr.into())?;
    let _ = sock.set_nonblocking(true);
    let std_sock: std::net::UdpSocket = sock.into();
    let _ = std_sock.join_multicast_v4(&MULTICAST_GROUP, &Ipv4Addr::UNSPECIFIED);
    Ok(std_sock)
}
