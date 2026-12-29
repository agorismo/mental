//! Servidor do Mental.

pub mod config;

mod api;
mod auth;
mod db;
mod error;
mod gateway;
mod hub;
mod sfu;
mod state;
mod views;
mod voice;
mod web;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use tokio::net::TcpListener;

pub use config::Config;
use state::AppState;

pub struct Server {
    pub addr: SocketAddr,
    pub media_addr: SocketAddr,
    listener: TcpListener,
    app: axum::Router,
}

impl Server {
    pub async fn bind(config: Config) -> anyhow::Result<Server> {
        std::fs::create_dir_all(config.data_dir.join("files"))
            .with_context(|| format!("criando {}", config.data_dir.display()))?;
        let db = db::Db::open(&config.data_dir.join("mental.db"))?;
        let (events, sfu_events) = tokio::sync::mpsc::unbounded_channel();
        let sfu = sfu::start(config.media_port, config.public_ip, events)
            .with_context(|| format!("abrindo a porta UDP {}", config.media_port))?;
        let media_addr = sfu.media_addr;
        let listener = TcpListener::bind(config.bind)
            .await
            .with_context(|| format!("abrindo {}", config.bind))?;
        let addr = listener.local_addr()?;
        let state = Arc::new(AppState {
            config,
            db,
            hub: hub::Hub::default(),
            limiter: auth::RateLimiter::default(),
            voice: voice::Voice::new(sfu),
        });
        tokio::spawn(voice::pump(state.clone(), sfu_events));
        let app = web::layers(api::router(state.clone()), &state.config);
        Ok(Server { addr, media_addr, listener, app })
    }

    pub async fn run(self, shutdown: impl Future<Output = ()> + Send + 'static) -> anyhow::Result<()> {
        axum::serve(self.listener, self.app.into_make_service_with_connect_info::<SocketAddr>())
            .with_graceful_shutdown(shutdown)
            .await?;
        Ok(())
    }
}
