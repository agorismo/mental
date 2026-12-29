//! Cliente HTTP da API.

use gloo_net::http::{Method, RequestBuilder};
use mental_protocol::{Attachment, api::ApiError};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{js, platform};

pub fn storage_get(key: &str) -> Option<String> {
    js::window().local_storage().ok().flatten()?.get_item(key).ok().flatten()
}

pub fn storage_set(key: &str, value: Option<&str>) {
    if let Ok(Some(s)) = js::window().local_storage() {
        let _ = match value {
            Some(v) => s.set_item(key, v),
            None => s.remove_item(key),
        };
    }
}

/// Endereço do servidor, sem barra no final.
pub fn base() -> String {
    if let Some(saved) = storage_get("mental.server") {
        return saved;
    }
    if platform::is_app() {
        return "http://localhost:7700".into();
    }
    js::window().location().origin().unwrap_or_default()
}

pub fn set_base(url: &str) {
    let mut url = url.trim().trim_end_matches('/').to_owned();
    if !url.is_empty() && !url.contains("://") {
        url = format!("http://{url}");
    }
    storage_set("mental.server", (!url.is_empty()).then_some(url.as_str()));
}

pub fn token() -> Option<String> {
    storage_get("mental.token")
}

pub fn set_token(token: Option<&str>) {
    storage_set("mental.token", token);
}

/// URL absoluta de um arquivo servido pelo servidor.
pub fn file(url: &str) -> String {
    if url.starts_with('/') { format!("{}{url}", base()) } else { url.to_owned() }
}

pub fn gateway_url() -> String {
    let b = base();
    let ws = b.replacen("https://", "wss://", 1).replacen("http://", "ws://", 1);
    format!("{ws}/gateway")
}

async fn parse<T: DeserializeOwned>(res: gloo_net::http::Response) -> Result<T, ApiError> {
    let fail = |code: &str, message: String| ApiError { code: code.into(), message };
    let status = res.status();
    if res.ok() {
        return res.json::<T>().await.map_err(|e| fail("decode", format!("Resposta inesperada do servidor: {e}")));
    }
    Err(res.json::<ApiError>().await.unwrap_or_else(|_| fail("http", format!("O servidor respondeu {status}."))))
}

fn offline() -> ApiError {
    ApiError { code: "offline".into(), message: "Não foi possível falar com o servidor.".into() }
}

fn builder(method: Method, path: &str) -> RequestBuilder {
    let mut req = RequestBuilder::new(&format!("{}/api{path}", base())).method(method);
    if let Some(t) = token() {
        req = req.header("Authorization", &format!("Bearer {t}"));
    }
    req
}

pub async fn request<T: DeserializeOwned>(method: Method, path: &str, body: Option<Value>) -> Result<T, ApiError> {
    let res = match body {
        Some(b) => builder(method, path).json(&b).map_err(|_| offline())?.send().await,
        None => builder(method, path).send().await,
    };
    parse(res.map_err(|_| offline())?).await
}

pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, ApiError> {
    request(Method::GET, path, None).await
}

pub async fn post<T: DeserializeOwned>(path: &str, body: Value) -> Result<T, ApiError> {
    request(Method::POST, path, Some(body)).await
}

pub async fn upload(file: &web_sys::File) -> Result<Attachment, ApiError> {
    let form = web_sys::FormData::new().map_err(|_| offline())?;
    form.append_with_blob_and_filename("file", file, &file.name()).map_err(|_| offline())?;
    let res = builder(Method::POST, "/upload").body(form).map_err(|_| offline())?.send().await.map_err(|_| offline())?;
    parse(res).await
}
