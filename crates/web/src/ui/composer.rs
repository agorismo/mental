//! Campo de mensagem, seletor de emojis e conversão de menções.

use std::cell::RefCell;
use std::collections::HashMap;

use gloo_net::http::Method;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::*;
use serde_json::json;
use wasm_bindgen::JsCast;

use super::common::*;
use crate::store::{Modal, Store, store};
use crate::{api, emoji, js, platform, util};

thread_local! {
    static DRAFTS: RefCell<HashMap<Id, String>> = RefCell::new(HashMap::new());
}

/// Quem pode ser mencionado no canal: (id, usuário, nome exibido).
fn people(s: Store, c: &Channel) -> Vec<(Id, String, String)> {
    match c.guild_id.and_then(|g| s.guild(g)) {
        Some(g) => g.members.iter().map(|m| (m.user.id, m.user.username.clone(), m.name().to_owned())).collect(),
        None => c.recipients.iter().map(|u| (u.id, u.username.clone(), u.display_name.clone())).collect(),
    }
}

/// Troca `@usuario`, `@Cargo`, `#canal` e `:emoji:` pelos marcadores com id.
pub fn encode(s: Store, c: &Channel, text: &str) -> String {
    let guild = c.guild_id.and_then(|g| s.guild(g));
    let mut marks: Vec<(String, String)> =
        people(s, c).into_iter().map(|(id, user, _)| (format!("@{user}"), format!("<@{id}>"))).collect();
    if let Some(g) = &guild {
        marks.extend(g.roles.iter().filter(|r| r.id != g.id).map(|r| (format!("@{}", r.name), format!("<@&{}>", r.id))));
        marks.extend(
            g.channels
                .iter()
                .filter(|c| c.kind.has_text() && c.kind != ChannelKind::Voice)
                .map(|c| (format!("#{}", c.name), format!("<#{}>", c.id))),
        );
        marks.extend(g.emojis.iter().map(|e| (format!(":{}:", e.name), format!("<:{}:{}>", e.name, e.id))));
    }
    // os mais longos primeiro, para `@ana.maria` não virar `@ana` + `.maria`
    marks.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));

    let mut out = String::new();
    let mut i = 0;
    let mut in_code = false;
    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with('`') {
            in_code = !in_code;
        }
        let found = (!in_code)
            .then(|| {
                marks.iter().find(|(k, _)| {
                    if rest.len() < k.len() || !rest.is_char_boundary(k.len()) || !rest[..k.len()].eq_ignore_ascii_case(k) {
                        return false;
                    }
                    k.ends_with(':')
                        || rest[k.len()..]
                            .chars()
                            .next()
                            .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
                })
            })
            .flatten();
        match found {
            Some((k, v)) => {
                out.push_str(v);
                i += k.len();
            }
            None => {
                let ch = rest.chars().next().unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

/// Caminho inverso, para editar uma mensagem existente.
pub fn decode(s: Store, c: &Channel, content: &str) -> String {
    let mut out = content.to_owned();
    for (id, user, _) in people(s, c) {
        out = out.replace(&format!("<@{id}>"), &format!("@{user}"));
    }
    if let Some(g) = c.guild_id.and_then(|g| s.guild(g)) {
        for r in &g.roles {
            out = out.replace(&format!("<@&{}>", r.id), &format!("@{}", r.name));
        }
        for x in &g.channels {
            out = out.replace(&format!("<#{}>", x.id), &format!("#{}", x.name));
        }
        for e in &g.emojis {
            out = out.replace(&format!("<:{}:{}>", e.name, e.id), &format!(":{}:", e.name));
        }
    }
    out
}

#[component]
pub fn EmojiPicker(guild: Option<Id>, #[prop(into)] on_pick: Callback<String>) -> impl IntoView {
    let s = store();
    let term = RwSignal::new(String::new());
    let custom = move || {
        let t = term.get().to_lowercase();
        guild
            .and_then(|g| s.guild(g))
            .map(|g| g.emojis.into_iter().filter(|e| e.name.to_lowercase().contains(&t)).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let button = move |ch: &'static str, name: &'static str| {
        view! { <button type="button" title=format!(":{name}:") on:click=move |_| on_pick.run(ch.to_owned())>{ch}</button> }
    };
    view! {
        <div class="emoji-picker" on:mousedown=|e| e.stop_propagation() on:click=|e| e.stop_propagation()>
            <input placeholder="Buscar emoji" prop:value=move || term.get()
                   on:input=move |e| term.set(event_target_value(&e))/>
            <div class="emoji-scroll">
                <Show when=move || !custom().is_empty()>
                    <h5>"Deste servidor"</h5>
                    <div class="grid">
                        {move || custom().into_iter().map(|e| {
                            let code = format!(":{}:{}", e.name, e.id);
                            view! {
                                <button type="button" title=format!(":{}:", e.name)
                                        on:click=move |_| on_pick.run(code.clone())>
                                    <img src=api::file(&e.url) alt=e.name.clone()/>
                                </button>
                            }
                        }).collect_view()}
                    </div>
                </Show>
                {move || {
                    let t = term.get();
                    if t.is_empty() {
                        emoji::GROUPS.iter().map(|(_, title, data)| view! {
                            <h5>{*title}</h5>
                            <div class="grid">{emoji::entries(data).map(|(c, n)| button(c, n)).collect_view()}</div>
                        }).collect_view().into_any()
                    } else {
                        view! { <div class="grid">{emoji::search(&t, 80).into_iter().map(|(c, n)| button(c, n)).collect_view()}</div> }
                            .into_any()
                    }
                }}
            </div>
        </div>
    }
}

#[derive(Clone, PartialEq)]
struct Suggestion {
    /// Texto que substitui o trecho digitado.
    insert: String,
    label: String,
    hint: String,
}

/// Sugestões para a palavra antes do cursor (`@`, `#`, `:`).
fn suggestions(s: Store, c: &Channel, word: &str) -> Vec<Suggestion> {
    let item = |insert: String, label: String, hint: String| Suggestion { insert, label, hint };
    let mut out = Vec::new();
    if let Some(q) = word.strip_prefix('@') {
        let q = q.to_lowercase();
        for (_, user, name) in people(s, c) {
            if user.to_lowercase().starts_with(&q) || name.to_lowercase().starts_with(&q) {
                out.push(item(format!("@{user}"), name, user));
            }
        }
        if let Some(g) = c.guild_id.and_then(|g| s.guild(g)) {
            for r in g.roles.iter().filter(|r| r.id != g.id && r.name.to_lowercase().starts_with(&q)) {
                out.push(item(format!("@{}", r.name), r.name.clone(), "cargo".into()));
            }
        }
        if c.my_perms.has(Perms::MENTION_EVERYONE) {
            for w in ["everyone", "here"] {
                if w.starts_with(&q) {
                    out.push(item(format!("@{w}"), format!("@{w}"), "avisar todos".into()));
                }
            }
        }
    } else if let Some(q) = word.strip_prefix('#') {
        if let Some(g) = c.guild_id.and_then(|g| s.guild(g)) {
            for x in g.channels.iter().filter(|x| matches!(x.kind, ChannelKind::Text | ChannelKind::Thread)) {
                if x.name.to_lowercase().contains(&q.to_lowercase()) {
                    out.push(item(format!("#{}", x.name), x.name.clone(), "canal".into()));
                }
            }
        }
    } else if let Some(q) = word.strip_prefix(':')
        && q.len() >= 2
    {
        if let Some(g) = c.guild_id.and_then(|g| s.guild(g)) {
            for e in g.emojis.iter().filter(|e| e.name.to_lowercase().contains(&q.to_lowercase())) {
                out.push(item(format!(":{}:", e.name), format!(":{}:", e.name), "servidor".into()));
            }
        }
        for (ch, name) in emoji::search(q, 8) {
            out.push(item(ch.to_owned(), format!("{ch} :{name}:"), String::new()));
        }
    }
    out.truncate(8);
    out
}

#[derive(Clone)]
struct Pending {
    key: u64,
    name: String,
    size: u64,
    preview: Option<String>,
    /// `None` enquanto está subindo.
    done: Option<Attachment>,
}

/// Arquivos esperando envio, compartilhados com a área de soltar do chat.
#[derive(Clone, Copy)]
pub struct Uploads(RwSignal<Vec<Pending>>);

impl Uploads {
    pub fn new() -> Uploads {
        Uploads(RwSignal::new(Vec::new()))
    }

    pub fn add(self, s: Store, files: Vec<web_sys::File>) {
        for file in files {
            if self.0.with_untracked(Vec::len) >= MAX_ATTACHMENTS {
                s.toast(format!("No máximo {MAX_ATTACHMENTS} arquivos por mensagem."), true);
                return;
            }
            let key = (js::now() * 1000.0) as u64 ^ (js_sys::Math::random() * 1e9) as u64;
            let pending = Pending { key, name: file.name(), size: file.size() as u64, preview: None, done: None };
            self.0.update(|p| p.push(pending));
            let list = self.0;
            spawn_local(async move {
                match api::upload(&file).await {
                    Ok(a) => list.update(|p| {
                        if let Some(x) = p.iter_mut().find(|x| x.key == key) {
                            x.preview = a.mime.starts_with("image/").then(|| api::file(&a.url));
                            x.done = Some(a);
                        }
                    }),
                    Err(e) => {
                        list.update(|p| p.retain(|x| x.key != key));
                        s.fail(e);
                    }
                }
            });
        }
    }
}

pub fn files_of(list: Option<web_sys::FileList>) -> Vec<web_sys::File> {
    let Some(list) = list else { return Vec::new() };
    (0..list.length()).filter_map(|i| list.get(i)).collect()
}

#[component]
pub fn Composer(channel: Id, uploads: Uploads) -> impl IntoView {
    let s = store();
    let text = RwSignal::new(DRAFTS.with_borrow(|d| d.get(&channel).cloned().unwrap_or_default()));
    let suggest = RwSignal::new(Vec::<Suggestion>::new());
    let selected = RwSignal::new(0usize);
    let picker = RwSignal::new(false);
    let cooldown = RwSignal::new(0u32);
    let last_typing = StoredValue::new(0.0f64);
    let area: NodeRef<html::Textarea> = NodeRef::new();
    let file_input: NodeRef<html::Input> = NodeRef::new();
    let info = Memo::new(move |_| {
        s.channel(channel).map(|c| (s.channel_title(&c), c.my_perms, c.slowmode, c.kind))
    });
    let can_send = move || info.get().is_some_and(|i| i.1.has(Perms::SEND_MESSAGES));
    let can_attach = move || info.get().is_some_and(|i| i.1.has(Perms::ATTACH_FILES));

    // salva o rascunho ao trocar de canal
    on_cleanup(move || {
        let t = text.get_untracked();
        DRAFTS.with_borrow_mut(|d| d.insert(channel, t));
    });

    let resize = move || {
        if let Some(a) = area.get_untracked() {
            let el: &web_sys::HtmlElement = &a;
            let style = el.style();
            let _ = style.set_property("height", "auto");
            let h = a.scroll_height().min(220);
            let _ = style.set_property("height", &format!("{h}px"));
        }
    };
    let focus = move || {
        if let Some(a) = area.get_untracked()
            && !platform::is_mobile()
        {
            let _ = a.focus();
        }
    };
    Effect::new(move |_| {
        area.get();
        s.reply_to.get();
        focus();
    });

    // posição do cursor em bytes e a palavra que termina nele
    let word_at_cursor = move || -> Option<(usize, usize, String)> {
        let a = area.get_untracked()?;
        let utf16 = a.selection_end().ok().flatten()? as usize;
        let value = a.value();
        let mut units = 0;
        let cursor = value
            .char_indices()
            .find(|(_, c)| {
                let at = units >= utf16;
                units += c.len_utf16();
                at
            })
            .map(|(i, _)| i)
            .unwrap_or(value.len());
        let start = value[..cursor].rfind(char::is_whitespace).map(|i| i + 1).unwrap_or(0);
        Some((start, cursor, value[start..cursor].to_owned()))
    };

    let refresh_suggestions = move || {
        let list = match (word_at_cursor(), s.channel_untracked(channel)) {
            (Some((_, _, w)), Some(c)) => untrack(|| suggestions(s, &c, &w)),
            _ => Vec::new(),
        };
        selected.set(0);
        suggest.set(list);
    };

    let apply_suggestion = move |i: usize| {
        let Some(sg) = suggest.get_untracked().get(i).cloned() else { return };
        let Some((start, cursor, _)) = word_at_cursor() else { return };
        text.update(|t| t.replace_range(start..cursor, &format!("{} ", sg.insert)));
        suggest.set(Vec::new());
        if let Some(a) = area.get_untracked() {
            a.set_value(&text.get_untracked());
            let pos = text.with_untracked(|t| t[..start].encode_utf16().count()) + sg.insert.encode_utf16().count() + 1;
            let _ = a.set_selection_range(pos as u32, pos as u32);
            let _ = a.focus();
        }
    };

    let submit = move || {
        if !can_send() || cooldown.get_untracked() > 0 {
            return;
        }
        let raw = text.get_untracked().trim_end().to_owned();
        let files = uploads.0.get_untracked();
        if raw.trim().is_empty() && files.is_empty() {
            return;
        }
        if files.iter().any(|f| f.done.is_none()) {
            return s.toast("Aguarde o envio dos arquivos terminar.", false);
        }
        let Some(c) = s.channel_untracked(channel) else { return };
        let content = untrack(|| encode(s, &c, &raw));
        if content.chars().count() > MAX_MESSAGE_LEN {
            return s.toast(format!("A mensagem passa de {MAX_MESSAGE_LEN} caracteres."), true);
        }
        let reply = s.reply_to.get_untracked();
        let nonce = format!("{}", js::now() as u64);
        let attachments: Vec<Attachment> = files.iter().filter_map(|f| f.done.clone()).collect();
        let body = json!({
            "content": content,
            "reply_to": reply.as_ref().map(|r| r.id),
            "attachments": attachments.iter().map(|a| a.id).collect::<Vec<_>>(),
            "nonce": nonce,
        });
        // mostra na hora; o eco do servidor substitui
        if let Some(me) = s.me.get_untracked() {
            let temp = Message {
                id: i64::MAX - (js::now() as i64 % 1_000_000),
                channel_id: channel,
                guild_id: c.guild_id,
                author: me.user,
                kind: MessageKind::Normal,
                content,
                edited_at: None,
                reply_to: reply.map(|r| ReplyPreview { id: r.id, author: r.author, content: r.content }),
                attachments,
                reactions: Vec::new(),
                mentions: Vec::new(),
                mention_roles: Vec::new(),
                mention_everyone: false,
                pinned: false,
                poll: None,
                thread_id: None,
                nonce: Some(nonce.clone()),
            };
            s.logs.update(|l| {
                if let Some(l) = l.get_mut(&channel).filter(|l| l.at_latest) {
                    l.list.push(temp);
                }
            });
        }
        text.set(String::new());
        uploads.0.set(Vec::new());
        s.reply_to.set(None);
        suggest.set(Vec::new());
        picker.set(false);
        if let Some(a) = area.get_untracked() {
            a.set_value("");
        }
        resize();
        if c.slowmode > 0 && !c.my_perms.has(Perms::MANAGE_MESSAGES) && !c.my_perms.has(Perms::MANAGE_CHANNELS) {
            cooldown.set(c.slowmode);
            tick(cooldown);
        }
        spawn_local(async move {
            let path = format!("/channels/{channel}/messages");
            if let Err(e) = api::request::<Message>(Method::POST, &path, Some(body)).await {
                s.logs.update(|l| {
                    if let Some(l) = l.get_mut(&channel) {
                        l.list.retain(|m| m.nonce.as_ref() != Some(&nonce));
                    }
                });
                // devolve o texto para não se perder
                if text.try_get_untracked().is_some_and(|t| t.is_empty()) {
                    text.set(raw);
                }
                s.fail(e);
            } else if s.logs.with_untracked(|l| l.get(&channel).is_some_and(|l| !l.at_latest)) {
                s.logs.update(|l| {
                    l.remove(&channel);
                });
                s.load_latest(channel);
            }
        });
    };

    let edit_last = move || {
        let me = s.my_id();
        let last = s.logs.with_untracked(|l| {
            l.get(&channel).and_then(|l| {
                l.list.iter().rev().find(|m| m.author.id == me && m.kind == MessageKind::Normal && m.nonce.is_none()).map(|m| m.id)
            })
        });
        s.editing.set(last);
    };

    let keydown = move |e: web_sys::KeyboardEvent| {
        let n = suggest.with_untracked(Vec::len);
        if n > 0 {
            match e.key().as_str() {
                "ArrowDown" => {
                    e.prevent_default();
                    selected.update(|i| *i = (*i + 1) % n);
                    return;
                }
                "ArrowUp" => {
                    e.prevent_default();
                    selected.update(|i| *i = (*i + n - 1) % n);
                    return;
                }
                "Enter" | "Tab" => {
                    e.prevent_default();
                    apply_suggestion(selected.get_untracked());
                    return;
                }
                "Escape" => {
                    e.prevent_default();
                    e.stop_propagation();
                    suggest.set(Vec::new());
                    return;
                }
                _ => {}
            }
        }
        match e.key().as_str() {
            // no celular o Enter quebra linha; envia-se pelo botão
            "Enter" if !e.shift_key() && !e.is_composing() && !platform::is_mobile() => {
                e.prevent_default();
                submit();
            }
            "ArrowUp" if text.with_untracked(String::is_empty) => {
                e.prevent_default();
                edit_last();
            }
            "Escape" if s.reply_to.with_untracked(Option::is_some) => {
                e.stop_propagation();
                s.reply_to.set(None);
            }
            _ => {}
        }
    };

    let input = move |e: web_sys::Event| {
        text.set(event_target_value(&e));
        resize();
        refresh_suggestions();
        if !text.with_untracked(String::is_empty) && js::now() - last_typing.get_value() > 4000.0 {
            last_typing.set_value(js::now());
            s.send(Method::POST, format!("/channels/{channel}/typing"), Some(json!({})));
        }
    };

    let paste = move |e: web_sys::ClipboardEvent| {
        let data = js::get(e.as_ref(), "clipboardData");
        let files = files_of(js::get(&data, "files").dyn_into().ok());
        if !files.is_empty() && can_attach() {
            e.prevent_default();
            uploads.add(s, files);
        }
    };

    let insert_emoji = move |value: String| {
        // emojis do servidor chegam como `:nome:id`
        let value = match value.strip_prefix(':').and_then(|v| v.split(':').next()) {
            Some(name) => format!(":{name}:"),
            None => value,
        };
        text.update(|t| t.push_str(&value));
        if let Some(a) = area.get_untracked() {
            a.set_value(&text.get_untracked());
        }
        picker.set(false);
        focus();
    };

    let placeholder = move || match info.get() {
        Some((title, p, _, kind)) if p.has(Perms::SEND_MESSAGES) => {
            if kind.is_private() { format!("Conversar com {title}") } else { format!("Conversar em #{title}") }
        }
        _ => "Você não pode enviar mensagens aqui".to_owned(),
    };
    let typing = move || {
        let mut names: Vec<String> = s
            .typing
            .with(|t| t.keys().filter(|k| k.0 == channel).map(|k| k.1).collect::<Vec<_>>())
            .into_iter()
            .map(|u| s.name_in(untrack(|| s.current_guild()), u))
            .collect();
        names.sort();
        match names.as_slice() {
            [] => String::new(),
            [a] => format!("{a} está digitando…"),
            [a, b] => format!("{a} e {b} estão digitando…"),
            _ => "Várias pessoas estão digitando…".into(),
        }
    };
    let guild = s.channel_untracked(channel).and_then(|c| c.guild_id);

    view! {
        <div class="composer">
            <Show when=move || !suggest.with(Vec::is_empty)>
                <ul class="suggest">
                    {move || suggest.get().into_iter().enumerate().map(|(i, sg)| view! {
                        <li class:sel=move || selected.get() == i
                            on:mousedown=move |e| { e.prevent_default(); apply_suggestion(i) }>
                            <span>{sg.label}</span><small>{sg.hint}</small>
                        </li>
                    }).collect_view()}
                </ul>
            </Show>
            {move || s.reply_to.get().map(|m| view! {
                <div class="replying">
                    <span>"Respondendo a " <b>{m.author.display_name.clone()}</b></span>
                    <IconButton name="x" title="Cancelar resposta" size=14 on_click=move |_| s.reply_to.set(None)/>
                </div>
            })}
            <Show when=move || !uploads.0.with(Vec::is_empty)>
                <div class="pending">
                    <For each=move || uploads.0.get() key=|p| (p.key, p.done.is_some()) children=move |p| {
                        let key = p.key;
                        view! {
                            <div class="pending-file" class:loading=p.done.is_none()>
                                {match p.preview { Some(u) => view! { <img src=u alt=""/> }.into_any(),
                                                   None => view! { <Icon name="clip" size=28/> }.into_any() }}
                                <span>{p.name}</span>
                                <small>{if p.done.is_some() { util::size_label(p.size) } else { "enviando…".into() }}</small>
                                <IconButton name="x" title="Remover" size=14
                                    on_click=move |_| uploads.0.update(|l| l.retain(|x| x.key != key))/>
                            </div>
                        }
                    }/>
                </div>
            </Show>
            <div class="inputbar">
                <Show when=can_attach>
                    <IconButton name="clip" title="Anexar arquivo"
                        on_click=move |_| if let Some(f) = file_input.get_untracked() { f.click() }/>
                </Show>
                <input type="file" multiple hidden node_ref=file_input on:change=move |_| {
                    if let Some(f) = file_input.get_untracked() {
                        uploads.add(s, files_of(f.files()));
                        f.set_value("");
                    }
                }/>
                <textarea rows="1" node_ref=area maxlength="6000" aria-label="Mensagem"
                    placeholder=placeholder disabled=move || !can_send()
                    prop:value=move || text.get()
                    on:input=input on:keydown=keydown on:paste=paste
                    on:click=move |_| refresh_suggestions()
                    on:blur=move |_| suggest.set(Vec::new())></textarea>
                <Show when=can_send>
                    <IconButton name="poll" title="Criar enquete" class="optional"
                                on_click=move |_| s.modal.set(Some(Modal::CreatePoll(channel)))/>
                    <IconButton name="smile" title="Emojis" on_click=move |e: web_sys::MouseEvent| {
                        e.stop_propagation();
                        picker.update(|p| *p = !*p)
                    }/>
                    <IconButton name="send" title="Enviar" class="send" on_click=move |_| submit()/>
                </Show>
            </div>
            <Show when=move || picker.get()>
                <div class="picker-anchor">
                    <EmojiPicker guild=guild on_pick=insert_emoji/>
                </div>
            </Show>
            <div class="typing" aria-live="polite">
                <span>{typing}</span>
                {move || {
                    let c = cooldown.get();
                    let slow = info.get().map(|i| i.2).unwrap_or(0);
                    (slow > 0).then(|| view! {
                        <span class="slow">{if c > 0 { format!("Modo lento: {c}s") } else { "Modo lento ativo".into() }}</span>
                    })
                }}
                {move || {
                    let n = text.with(|t| t.chars().count());
                    (n > MAX_MESSAGE_LEN - 200).then(|| view! {
                        <span class:over=(n > MAX_MESSAGE_LEN)>{MAX_MESSAGE_LEN as i64 - n as i64}</span>
                    })
                }}
            </div>
        </div>
    }
}

fn tick(cooldown: RwSignal<u32>) {
    gloo_timers::callback::Timeout::new(1000, move || {
        if let Some(v) = cooldown.try_get_untracked()
            && v > 0
        {
            cooldown.set(v - 1);
            tick(cooldown);
        }
    })
    .forget();
}
