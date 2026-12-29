mod common;

use common::*;
use mental_protocol::{MessageKind, ServerEvent, Status};
use serde_json::{Value, json};

fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap_or_else(|| panic!("sem id: {v}"))
}

fn channel(guild: &Value, kind: &str) -> i64 {
    id(guild["channels"].as_array().unwrap().iter().find(|c| c["kind"] == kind).unwrap())
}

/// Cria um servidor do dono e faz os outros entrarem por convite.
async fn guild_with(owner: &Client, others: &[&Client]) -> (i64, Value) {
    let guild = owner.ok("POST", "/api/guilds", Some(json!({ "name": "Teste" }))).await;
    let text = channel(&guild, "text");
    let invite = owner
        .ok("POST", &format!("/api/channels/{text}/invites"), Some(json!({ "max_age": 0, "max_uses": 0 })))
        .await;
    let code = invite["code"].as_str().unwrap();
    for c in others {
        c.ok("POST", &format!("/api/invites/{code}"), None).await;
    }
    (id(&guild), guild)
}

#[tokio::test]
async fn accounts_and_sessions() {
    let s = server().await;
    let ana = Client::register(&s, "ana").await;

    let (st, v) = ana
        .call("POST", "/api/auth/register", Some(json!({ "username": "ANA", "password": "outra-senha-1", "display_name": "x" })))
        .await;
    assert_eq!(st, 409, "{v}");

    let (st, _) = ana
        .call("POST", "/api/auth/login", Some(json!({ "username": "ana", "password": "errada-123" })))
        .await;
    assert_eq!(st, 401);

    let second = ana.ok("POST", "/api/auth/login", Some(json!({ "username": "Ana", "password": "senha-bem-forte" }))).await;
    let sessions = ana.ok("GET", "/api/auth/sessions", None).await;
    assert_eq!(sessions.as_array().unwrap().len(), 2);

    // trocar a senha derruba as outras sessões
    ana.ok("POST", "/api/auth/password", Some(json!({ "old": "senha-bem-forte", "new": "nova-senha-123" }))).await;
    let other = Client { token: second["token"].as_str().unwrap().into(), ..ana.clone() };
    assert_eq!(other.call("GET", "/api/auth/sessions", None).await.0, 401);

    let me = ana.ok("PATCH", "/api/me", Some(json!({ "bio": "olá", "accent": "#AA00ff", "status": "dnd" }))).await;
    assert_eq!(me["accent"], "#aa00ff");
    assert_eq!(me["preferred_status"], "dnd");

    let totp = ana.ok("POST", "/api/auth/totp/setup", None).await;
    assert!(totp["uri"].as_str().unwrap().starts_with("otpauth://totp/"));
    assert_eq!(ana.call("POST", "/api/auth/totp/enable", Some(json!({ "code": "000000x" }))).await.0, 400);

    ana.ok("POST", "/api/auth/logout", None).await;
    assert_eq!(ana.call("GET", "/api/auth/sessions", None).await.0, 401);
}

#[tokio::test]
async fn messages_realtime_and_permissions() {
    let s = server().await;
    let ana = Client::register(&s, "ana").await;
    let bia = Client::register(&s, "bia").await;
    let eva = Client::register(&s, "eva").await;
    let (gid, guild) = guild_with(&ana, &[&bia]).await;
    let text = channel(&guild, "text");
    let msgs = format!("/api/channels/{text}/messages");

    let mut g = bia.gateway().await;
    let ready = g.wait("ready", |e| match e { ServerEvent::Ready(r) => Some(r), _ => None }).await;
    assert_eq!(ready.guilds.len(), 1);

    let sent = ana.ok("POST", &msgs, Some(json!({ "content": format!("oi <@{}> **tudo** bem?", bia.id), "nonce": "n1" }))).await;
    let m = g.wait("mensagem", |e| match e { ServerEvent::MessageCreate(m) if m.kind == MessageKind::Normal => Some(m), _ => None }).await;
    assert_eq!(m.mentions, vec![bia.id]);
    assert_eq!(m.author.status, Status::Offline, "ana não está conectada ao gateway");

    // quem está fora não vê nem escreve
    assert_eq!(eva.call("GET", &msgs, None).await.0, 404);
    assert_eq!(eva.call("POST", &msgs, Some(json!({ "content": "x" }))).await.0, 404);

    // só o autor edita; quem não modera não apaga
    let one = format!("{msgs}/{}", id(&sent));
    assert_eq!(bia.call("PATCH", &one, Some(json!({ "content": "hack" }))).await.0, 403);
    assert_eq!(bia.call("DELETE", &one, None).await.0, 403);
    let edited = ana.ok("PATCH", &one, Some(json!({ "content": "editada unicorn" }))).await;
    assert!(edited["edited_at"].is_i64());

    bia.ok("PUT", &format!("{one}/reactions/%F0%9F%91%8D"), None).await;
    bia.ok("PUT", &format!("/api/channels/{text}/ack/{}", id(&sent)), None).await;
    let reply = bia.ok("POST", &msgs, Some(json!({ "content": "resposta", "reply_to": id(&sent) }))).await;
    assert_eq!(reply["reply_to"]["content"], "editada unicorn");

    let found = bia.ok("GET", &format!("/api/search?guild_id={gid}&q=unicor"), None).await;
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(found[0]["reactions"][0]["users"][0].as_i64(), Some(bia.id));

    // fixar exige permissão
    assert_eq!(bia.call("PUT", &format!("/api/channels/{text}/pins/{}", id(&sent)), None).await.0, 403);
    ana.ok("PUT", &format!("/api/channels/{text}/pins/{}", id(&sent)), None).await;
    assert_eq!(bia.ok("GET", &format!("/api/channels/{text}/pins"), None).await.as_array().unwrap().len(), 1);

    let poll = ana
        .ok("POST", &msgs, Some(json!({ "poll": { "question": "Pizza?", "options": ["sim", "claro"], "multi": false } })))
        .await;
    let vote = format!("{msgs}/{}/poll", id(&poll));
    bia.ok("PUT", &format!("{vote}/0"), Some(json!({ "on": true }))).await;
    bia.ok("PUT", &format!("{vote}/1"), Some(json!({ "on": true }))).await;
    let page = bia.ok("GET", &format!("{msgs}?limit=1"), None).await;
    assert_eq!(page[0]["poll"]["options"][0]["voters"].as_array().unwrap().len(), 0);
    assert_eq!(page[0]["poll"]["options"][1]["voters"][0].as_i64(), Some(bia.id));

    let thread = bia.ok("POST", &format!("{msgs}/{}/threads", id(&sent)), Some(json!({ "name": "assunto" }))).await;
    ana.ok("POST", &format!("/api/channels/{}/messages", id(&thread)), Some(json!({ "content": "no tópico" }))).await;

    // canal privado some para quem não tem acesso
    let secret = ana
        .ok("POST", &format!("/api/guilds/{gid}/channels"), Some(json!({ "name": "Sala Secreta", "kind": "text", "private": true })))
        .await;
    assert_eq!(secret["name"], "sala-secreta");
    assert_eq!(bia.call("GET", &format!("/api/channels/{}/messages", id(&secret)), None).await.0, 404);
    // um cargo libera o acesso
    let role = ana.ok("POST", &format!("/api/guilds/{gid}/roles"), Some(json!({ "name": "vip" }))).await;
    ana.ok(
        "PUT",
        &format!("/api/channels/{}/overwrites/{}", id(&secret), id(&role)),
        Some(json!({ "kind": "role", "allow": 2, "deny": 0 })),
    )
    .await;
    ana.ok("PUT", &format!("/api/guilds/{gid}/members/{}/roles/{}", bia.id, id(&role)), None).await;
    bia.ok("GET", &format!("/api/channels/{}/messages", id(&secret)), None).await;
    assert_eq!(bia.call("PUT", &format!("/api/guilds/{gid}/members/{}/roles/{}", bia.id, id(&role)), None).await.0, 403);

    // castigo tira a permissão de falar
    ana.ok("PATCH", &format!("/api/guilds/{gid}/members/{}", bia.id), Some(json!({ "timeout_secs": 60 }))).await;
    assert_eq!(bia.call("POST", &msgs, Some(json!({ "content": "x" }))).await.0, 403);
    ana.ok("PATCH", &format!("/api/guilds/{gid}/members/{}", bia.id), Some(json!({ "timeout_secs": 0 }))).await;
    bia.ok("POST", &msgs, Some(json!({ "content": "voltei" }))).await;

    ana.ok("DELETE", &one, None).await;
    let page = ana.ok("GET", &format!("{msgs}?limit=100"), None).await;
    assert!(page.as_array().unwrap().iter().all(|m| id(m) != id(&sent)));
}

#[tokio::test]
async fn moderation() {
    let s = server().await;
    let ana = Client::register(&s, "ana").await;
    let bia = Client::register(&s, "bia").await;
    let leo = Client::register(&s, "leo").await;
    let (gid, guild) = guild_with(&ana, &[&bia, &leo]).await;
    let text = channel(&guild, "text");

    assert_eq!(bia.call("DELETE", &format!("/api/guilds/{gid}/members/{}", leo.id), None).await.0, 403);
    assert_eq!(bia.call("DELETE", &format!("/api/guilds/{gid}"), None).await.0, 403);

    // um moderador não alcança o dono nem concede o que não tem
    let kick_and_roles: u64 = (1 << 10) | (1 << 4);
    let role = ana
        .ok("POST", &format!("/api/guilds/{gid}/roles"), Some(json!({ "name": "mod", "permissions": kick_and_roles })))
        .await;
    ana.ok("PUT", &format!("/api/guilds/{gid}/members/{}/roles/{}", bia.id, id(&role)), None).await;
    assert_eq!(bia.call("DELETE", &format!("/api/guilds/{gid}/members/{}", ana.id), None).await.0, 403);
    let (st, _) = bia
        .call("PATCH", &format!("/api/guilds/{gid}/roles/{}", gid), Some(json!({ "permissions": 1 })))
        .await;
    assert_eq!(st, 403);
    bia.ok("DELETE", &format!("/api/guilds/{gid}/members/{}", leo.id), None).await;

    let invite = ana
        .ok("POST", &format!("/api/channels/{text}/invites"), Some(json!({ "max_age": 3600, "max_uses": 5 })))
        .await;
    let code = format!("/api/invites/{}", invite["code"].as_str().unwrap());
    leo.ok("POST", &code, None).await;
    ana.ok("PUT", &format!("/api/guilds/{gid}/bans/{}", leo.id), Some(json!({ "reason": "spam", "delete_message_days": 1 }))).await;
    let (st, v) = leo.call("POST", &code, None).await;
    assert_eq!((st, v["code"].as_str()), (403, Some("banned")));
    assert_eq!(ana.ok("GET", &format!("/api/guilds/{gid}/bans"), None).await[0]["reason"], "spam");
    ana.ok("DELETE", &format!("/api/guilds/{gid}/bans/{}", leo.id), None).await;
    leo.ok("POST", &code, None).await;

    let log = ana.ok("GET", &format!("/api/guilds/{gid}/audit-log"), None).await;
    assert!(log.as_array().unwrap().iter().any(|e| e["action"] == "member.ban"));
    ana.ok("DELETE", &format!("/api/guilds/{gid}"), None).await;
}

#[tokio::test]
async fn friends_dms_and_blocks() {
    let s = server().await;
    let ana = Client::register(&s, "ana").await;
    let bia = Client::register(&s, "bia").await;
    let leo = Client::register(&s, "leo").await;

    // sem amizade nem servidor em comum não há DM
    assert_eq!(ana.call("POST", "/api/dms", Some(json!({ "user_ids": [bia.id] }))).await.0, 403);
    ana.ok("POST", "/api/friends", Some(json!({ "username": "bia" }))).await;
    bia.ok("PUT", &format!("/api/friends/{}", ana.id), None).await;
    let dm = ana.ok("POST", "/api/dms", Some(json!({ "user_ids": [bia.id] }))).await;
    let again = bia.ok("POST", "/api/dms", Some(json!({ "user_ids": [ana.id] }))).await;
    assert_eq!(id(&dm), id(&again));
    let msgs = format!("/api/channels/{}/messages", id(&dm));
    ana.ok("POST", &msgs, Some(json!({ "content": "oi" }))).await;
    assert_eq!(leo.call("GET", &msgs, None).await.0, 404);

    ana.ok("POST", "/api/friends", Some(json!({ "username": "leo" }))).await;
    leo.ok("PUT", &format!("/api/friends/{}", ana.id), None).await;
    let group = ana.ok("POST", "/api/dms", Some(json!({ "user_ids": [bia.id, leo.id], "name": "trio" }))).await;
    assert_eq!(group["recipients"].as_array().unwrap().len(), 3);
    leo.ok("DELETE", &format!("/api/dms/{}", id(&group)), None).await;
    assert_eq!(leo.call("GET", &format!("/api/channels/{}/messages", id(&group)), None).await.0, 404);

    bia.ok("PUT", &format!("/api/blocks/{}", ana.id), None).await;
    assert_eq!(ana.call("POST", &msgs, Some(json!({ "content": "?" }))).await.0, 403);
    assert_eq!(ana.call("POST", "/api/friends", Some(json!({ "username": "bia" }))).await.0, 400);
}

#[tokio::test]
async fn uploads_and_emojis() {
    let s = server().await;
    let ana = Client::register(&s, "ana").await;
    let (gid, guild) = guild_with(&ana, &[]).await;
    let text = channel(&guild, "text");

    let upload = async |name: &str, bytes: Vec<u8>| {
        let form = reqwest::multipart::Form::new()
            .part("file", reqwest::multipart::Part::bytes(bytes).file_name(name.to_owned()));
        let res = ana
            .http
            .post(format!("{}/api/upload", ana.base))
            .bearer_auth(&ana.token)
            .multipart(form)
            .send()
            .await
            .unwrap();
        (res.status().as_u16(), res.json::<Value>().await.unwrap_or(Value::Null))
    };

    let (st, file) = upload("../../<x>.html", b"<script>alert(1)</script>".to_vec()).await;
    assert_eq!(st, 200, "{file}");
    let res = ana.http.get(format!("{}{}", ana.base, file["url"].as_str().unwrap())).send().await.unwrap();
    assert!(res.headers()["content-disposition"].to_str().unwrap().starts_with("attachment"));
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    assert_eq!(res.text().await.unwrap(), "<script>alert(1)</script>");
    let wrong = file["url"].as_str().unwrap().replacen(&format!("/files/{}/", id(&file)), &format!("/files/{}/x", id(&file)), 1);
    assert_eq!(ana.http.get(format!("{}{wrong}", ana.base)).send().await.unwrap().status(), 404);

    ana.ok("POST", &format!("/api/channels/{text}/messages"), Some(json!({ "attachments": [id(&file)] }))).await;
    // o mesmo upload não pode ir em duas mensagens
    let (st, _) = ana
        .call("POST", &format!("/api/channels/{text}/messages"), Some(json!({ "attachments": [id(&file)] })))
        .await;
    assert_eq!(st, 400);

    assert_eq!(upload("grande.bin", vec![0; 2 * 1024 * 1024]).await.0, 413);

    let (_, png) = upload("a.png", vec![0x89, b'P', b'N', b'G', 0, 0]).await;
    ana.ok("POST", &format!("/api/guilds/{gid}/emojis"), Some(json!({ "name": "rindo", "upload_id": id(&png) }))).await;
    ana.ok("PATCH", "/api/me", Some(json!({ "avatar": id(&png).to_string() }))).await;
}
