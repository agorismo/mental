//! Interface web estática, CORS e cabeçalhos de segurança.

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use tower::ServiceExt;
use tower_http::compression::CompressionLayer;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;

use crate::config::Config;

/// Um caminho que parece arquivo (tem ponto no último segmento) e não foi
/// encontrado deve dar 404, não a página inicial.
fn looks_like_file(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(|s| s.contains('.'))
}

#[cfg(feature = "embed-web")]
#[derive(rust_embed::Embed)]
#[folder = "../web/dist"]
struct Assets;

#[cfg(feature = "embed-web")]
async fn embedded(uri: axum::http::Uri) -> axum::response::Response {
    let path = uri.path().trim_start_matches('/');
    let (name, file) = match Assets::get(path) {
        Some(f) => (path, Some(f)),
        None if looks_like_file(path) => ("", None),
        None => ("index.html", Assets::get("index.html")),
    };
    match file {
        Some(f) => {
            let mime = mime_guess::from_path(name).first_or_octet_stream();
            ([(header::CONTENT_TYPE, mime.essence_str().to_owned())], f.data).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub fn layers(app: Router, config: &Config) -> Router {
    let app = match &config.web_dir {
        Some(dir) => {
            let dir = dir.clone();
            let files = ServeDir::new(&dir);
            let index = dir.join("index.html");
            // Arquivos existentes saem pelo ServeDir; rotas da interface (sem
            // extensão) recebem o index.html; assets inexistentes dão 404.
            app.fallback(move |req: Request| {
                let files = files.clone();
                let index = index.clone();
                async move {
                    let path = req.uri().path().to_owned();
                    if looks_like_file(&path) {
                        return match files.oneshot(req).await {
                            Ok(res) => res.map(axum::body::Body::new),
                            Err(never) => match never {},
                        };
                    }
                    let res = files.oneshot(req).await;
                    match res {
                        Ok(r) if r.status() != StatusCode::NOT_FOUND => r.map(axum::body::Body::new),
                        _ => match tokio::fs::read(&index).await {
                            Ok(bytes) => (
                                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                                bytes,
                            )
                                .into_response(),
                            Err(_) => (StatusCode::NOT_FOUND, "index.html não encontrado").into_response(),
                        },
                    }
                }
            })
        }
        None => {
            #[cfg(feature = "embed-web")]
            {
                app.fallback(embedded)
            }
            #[cfg(not(feature = "embed-web"))]
            {
                app.fallback(|| async {
                    "Servidor Mental no ar. Defina MENTAL_WEB_DIR (ou compile com --features embed-web) para servir a interface."
                })
            }
        }
    };

    let set = |name: HeaderName, value: &'static str| {
        SetResponseHeaderLayer::if_not_present(name, HeaderValue::from_static(value))
    };

    // Os apps de desktop e Android carregam a interface de outra origem. A API
    // usa token no cabeçalho (sem cookies), então CORS aberto não expõe sessões.
    app.layer(CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any))
        .layer(CompressionLayer::new())
        .layer(set(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(set(header::REFERRER_POLICY, "no-referrer"))
        .layer(set(header::X_FRAME_OPTIONS, "DENY"))
        .layer(set(
            HeaderName::from_static("permissions-policy"),
            "camera=(self), microphone=(self), display-capture=(self)",
        ))
}
