use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;

use mental_protocol::IceServer;

#[derive(Clone, Debug)]
pub struct Config {
    /// Endereço HTTP(S).
    pub bind: SocketAddr,
    /// Porta UDP de mídia (voz/vídeo). 0 escolhe uma livre.
    pub media_port: u16,
    /// IP anunciado aos clientes para a mídia.
    pub public_ip: IpAddr,
    pub data_dir: PathBuf,
    pub web_dir: Option<PathBuf>,
    pub max_upload: usize,
    pub registration_open: bool,
    pub ice_servers: Vec<IceServer>,
}

/// IP da interface de rede usada para sair para a internet (não envia pacotes).
pub fn local_ip() -> IpAddr {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("192.0.2.1:9")?;
            s.local_addr()
        })
        .map(|a| a.ip())
        .unwrap_or(IpAddr::from([127, 0, 0, 1]))
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl Config {
    pub fn from_env() -> anyhow::Result<Config> {
        let bind = var("MENTAL_BIND").unwrap_or_else(|| "0.0.0.0:7700".into()).parse()?;
        let media_port = match var("MENTAL_MEDIA_PORT") {
            Some(v) => v.parse()?,
            None => 7701,
        };
        let public_ip = match var("MENTAL_PUBLIC_IP") {
            Some(v) => v.parse()?,
            None => local_ip(),
        };
        let data_dir = PathBuf::from(var("MENTAL_DATA_DIR").unwrap_or_else(|| "data".into()));
        let web_dir = var("MENTAL_WEB_DIR").map(PathBuf::from);
        let max_upload = var("MENTAL_MAX_UPLOAD_MB").map(|v| v.parse::<usize>()).transpose()?.unwrap_or(50)
            * 1024
            * 1024;
        let registration_open = var("MENTAL_REGISTRATION").as_deref() != Some("closed");

        let mut ice_servers = Vec::new();
        if let Some(stun) = var("MENTAL_STUN") {
            ice_servers.push(IceServer {
                urls: stun.split(',').map(str::to_owned).collect(),
                username: None,
                credential: None,
            });
        }
        if let Some(turn) = var("MENTAL_TURN") {
            ice_servers.push(IceServer {
                urls: turn.split(',').map(str::to_owned).collect(),
                username: var("MENTAL_TURN_USER"),
                credential: var("MENTAL_TURN_PASS"),
            });
        }

        Ok(Config {
            bind,
            media_port,
            public_ip,
            data_dir,
            web_dir,
            max_upload,
            registration_open,
            ice_servers,
        })
    }
}
