use mental_server::{Config, Server};

const HELP: &str = "\
Servidor do Mental

Variáveis de ambiente:
  MENTAL_BIND           endereço HTTP              (padrão 0.0.0.0:7700)
  MENTAL_MEDIA_PORT     porta UDP de voz e vídeo   (padrão 7701)
  MENTAL_PUBLIC_IP      IP anunciado para a mídia  (padrão: IP da rede local)
  MENTAL_DATA_DIR       banco e arquivos           (padrão ./data)
  MENTAL_WEB_DIR        pasta da interface web compilada
  MENTAL_MAX_UPLOAD_MB  limite de anexo            (padrão 50)
  MENTAL_REGISTRATION   'closed' desliga novos cadastros
  MENTAL_STUN           URLs STUN separadas por vírgula
  MENTAL_TURN, MENTAL_TURN_USER, MENTAL_TURN_PASS
";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return Ok(());
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "mental_server=info,warn".into()),
        )
        .init();

    let server = Server::bind(Config::from_env()?).await?;
    tracing::info!("Mental no ar em http://localhost:{}", server.addr.port());
    tracing::info!("mídia (UDP) anunciada em {}", server.media_addr);
    if server.media_addr.ip().is_loopback() {
        tracing::warn!("IP de mídia é local; defina MENTAL_PUBLIC_IP para acesso de outras máquinas");
    }
    server
        .run(async {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("encerrando");
        })
        .await
}
