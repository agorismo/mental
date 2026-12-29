use std::time::Duration;

use axum::Json;
use axum::extract::{Multipart, Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use mental_protocol::{Attachment, Id};
use rusqlite::{Connection, params};
use tokio::io::AsyncWriteExt;
use tower_http::services::ServeFile;

use super::*;
use crate::auth::{Auth, random_token};
use crate::db::new_id;
use crate::views::file_url;

/// Tipos que o navegador pode exibir na própria página sem risco de executar código.
pub fn is_image(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/avif" | "image/bmp")
}

fn is_inline(mime: &str) -> bool {
    is_image(mime) || mime.starts_with("video/") || mime.starts_with("audio/") || mime == "text/plain"
}

/// Converte o id de um upload do próprio usuário em URL de imagem; vazio remove.
pub fn own_image(conn: &Connection, user: Id, value: &str) -> Result<Option<String>> {
    if value.is_empty() {
        return Ok(None);
    }
    let id: Id = value.parse().map_err(|_| Error::bad("Imagem inválida."))?;
    let (key, name, mime, size, owner): (String, String, String, i64, Id) = conn.query_row(
        "SELECT key, name, mime, size, uploader_id FROM uploads WHERE id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    if owner != user || !is_image(&mime) || size > 8 * 1024 * 1024 {
        return Err(Error::bad("Use uma imagem de até 8 MB."));
    }
    Ok(Some(file_url(id, &key, &name)))
}

pub async fn upload(State(st): S, a: Auth, mut form: Multipart) -> Result<Json<Attachment>> {
    if !st.limiter.check(&format!("upload:{}", a.user_id), 20, Duration::from_secs(60)) {
        return Err(Error::rate_limited("Muitos envios de arquivo. Aguarde um pouco."));
    }
    let limit = st.config.max_upload / 1024 / 1024;
    let too_large = move || {
        Error::new(axum::http::StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("O arquivo passa de {limit} MB."))
    };
    let bad = move |e: axum::extract::multipart::MultipartError| {
        if e.status() == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
            too_large()
        } else {
            Error::bad("Envio de arquivo inválido.")
        }
    };
    while let Some(mut field) = form.next_field().await.map_err(bad)? {
        let Some(name) = field.file_name().map(str::to_owned) else { continue };
        let name: String = name.chars().filter(|c| !c.is_control() && !"/\\".contains(*c)).take(120).collect();
        let name = if name.trim().is_empty() { "arquivo".to_owned() } else { name };
        let id = new_id();
        let path = st.files_dir().join(id.to_string());
        let mut file = tokio::fs::File::create(&path).await?;
        let mut size = 0usize;
        let written: Result<()> = async {
            while let Some(chunk) = field.chunk().await.map_err(bad)? {
                size += chunk.len();
                if size > st.config.max_upload {
                    return Err(too_large());
                }
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            Ok(())
        }
        .await;
        if let Err(e) = written {
            drop(file);
            let _ = tokio::fs::remove_file(&path).await;
            return Err(e);
        }
        let mime = mime_guess::from_path(&name).first_or_octet_stream().essence_str().to_owned();
        let key = random_token()[..24].to_owned();
        st.db.lock().execute(
            "INSERT INTO uploads(id, key, uploader_id, name, size, mime) VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, key, a.user_id, name, size as i64, mime],
        )?;
        return Ok(Json(Attachment { id, url: file_url(id, &key, &name), name, size: size as u64, mime }));
    }
    Err(Error::bad("Nenhum arquivo enviado."))
}

/// A chave aleatória na URL é o que autoriza o acesso.
pub async fn download(State(st): S, Path((id, key, _name)): Path<(Id, String, String)>, req: Request) -> Result<Response> {
    let (real, name, mime): (String, String, String) = st.db.lock().query_row(
        "SELECT key, name, mime FROM uploads WHERE id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if real != key {
        return Err(Error::not_found());
    }
    let parsed = mime.parse().unwrap_or(mime_guess::mime::APPLICATION_OCTET_STREAM);
    let mut res = ServeFile::new_with_mime(st.files_dir().join(id.to_string()), &parsed)
        .try_call(req)
        .await?
        .into_response();
    let h = res.headers_mut();
    let kind = if is_inline(&mime) { "inline" } else { "attachment" };
    let ascii: String = name.chars().map(|c| if c.is_ascii_graphic() && c != '"' { c } else { '_' }).collect();
    if let Ok(v) = HeaderValue::from_str(&format!("{kind}; filename=\"{ascii}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; media-src 'self'; img-src 'self'; sandbox"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable"));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("cross-origin"));
    Ok(res)
}
