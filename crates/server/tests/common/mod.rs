#![allow(dead_code)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mental_protocol::{ClientEvent, Id, ServerEvent};
use mental_server::{Config, Server};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

pub struct TestServer {
    pub addr: SocketAddr,
    dir: PathBuf,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub async fn server() -> TestServer {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mental-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let server = Server::bind(Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        media_port: 0,
        public_ip: "127.0.0.1".parse().unwrap(),
        data_dir: dir.clone(),
        web_dir: None,
        max_upload: 1024 * 1024,
        registration_open: true,
        ice_servers: Vec::new(),
    })
    .await
    .expect("iniciar servidor");
    let addr = server.addr;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    TestServer { addr, dir, stop: Some(stop) }
}

#[derive(Clone)]
pub struct Client {
    pub http: reqwest::Client,
    pub base: String,
    pub token: String,
    pub id: Id,
}

impl Client {
    pub async fn register(s: &TestServer, name: &str) -> Client {
        let http = reqwest::Client::new();
        let base = format!("http://{}", s.addr);
        let r: Value = http
            .post(format!("{base}/api/auth/register"))
            .json(&json!({ "username": name, "password": "senha-bem-forte", "display_name": name }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let token = r["token"].as_str().unwrap_or_else(|| panic!("registro falhou: {r}")).to_owned();
        let id = r["user"]["id"].as_i64().unwrap();
        Client { http, base, token, id }
    }

    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut req = self
            .http
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().await.unwrap();
        let status = res.status().as_u16();
        let text = res.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    /// Chamada que precisa dar certo.
    pub async fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, v) = self.call(method, path, body).await;
        assert!(status < 300, "{method} {path} -> {status}: {v}");
        v
    }

    pub async fn gateway(&self) -> Gateway {
        let url = format!("{}/gateway", self.base.replace("http://", "ws://"));
        let (ws, _) = connect_async(url).await.expect("conectar ao gateway");
        let mut g = Gateway { ws };
        g.send(ClientEvent::Identify { token: self.token.clone() }).await;
        g
    }
}

pub struct Gateway {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Gateway {
    pub async fn send(&mut self, ev: ClientEvent) {
        self.ws.send(Message::text(serde_json::to_string(&ev).unwrap())).await.unwrap();
    }

    pub async fn next(&mut self) -> Option<ServerEvent> {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(8), self.ws.next()).await.ok()??.ok()?;
            if let Message::Text(t) = msg {
                return Some(serde_json::from_str(&t).unwrap_or_else(|e| panic!("evento inválido {e}: {t}")));
            }
        }
    }

    /// Lê até encontrar o evento que `pick` reconhece.
    pub async fn wait<T>(&mut self, what: &str, mut pick: impl FnMut(ServerEvent) -> Option<T>) -> T {
        loop {
            let ev = self.next().await.unwrap_or_else(|| panic!("não chegou: {what}"));
            if let Some(v) = pick(ev) {
                return v;
            }
        }
    }
}
