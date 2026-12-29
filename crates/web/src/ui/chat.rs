//! Cabeçalho do canal e lista de mensagens.

use gloo_net::http::Method;
use leptos::html;
use leptos::prelude::*;
use mental_protocol::*;
use serde_json::json;
use wasm_bindgen::JsCast;

use super::call::CallView;
use super::common::*;
use super::composer::{self, Composer, EmojiPicker, Uploads};
use super::menus;
use crate::store::{Modal, Panel, Route, Store, store};
use crate::{api, js, markdown, util, voice};

#[component]
pub fn MainView() -> impl IntoView {
    let s = store();
    let target = Memo::new(move |_| (s.route.get(), s.current_channel()));
    move || match target.get() {
        (Route::Friends(_), _) => view! { <super::friends::FriendsView/> }.into_any(),
        (_, Some(c)) => view! { <ChannelView channel=c/> }.into_any(),
        _ => view! {
            <main class="main">
                <header class="topbar"><MenuButton/><h1>"Mental"</h1></header>
                <div class="empty">"Este servidor ainda não tem canais que você possa ver."</div>
            </main>
        }
        .into_any(),
    }
}

/// Abre a navegação em telas estreitas.
#[component]
pub fn MenuButton() -> impl IntoView {
    let s = store();
    view! { <IconButton name="menu" title="Navegação" class="drawer-btn" on_click=move |_| s.drawer.set(true)/> }
}

#[component]
fn ChannelView(channel: Id) -> impl IntoView {
    let s = store();
    let u = voice::ui();
    let uploads = Uploads::new();
    let dragging = RwSignal::new(false);
    let chat_open = RwSignal::new(false);
    let info = Memo::new(move |_| {
        s.channel(channel).map(|c| (s.channel_title(&c), c.topic.clone(), c.kind, c.my_perms, c.guild_id))
    });
    let kind = move || info.get().map(|i| i.2).unwrap_or_default();
    let private = move || kind().is_private();
    let call_here = move || s.voice_states.with(|v| v.values().any(|v| v.channel_id == channel));
    let in_this = move || u.channel.get() == Some(channel);
    let show_call = move || kind() == ChannelKind::Voice || (private() && (call_here() || in_this()));
    let show_chat = move || kind() != ChannelKind::Voice || chat_open.get();

    let drop_files = move |e: web_sys::DragEvent| {
        e.prevent_default();
        dragging.set(false);
        let can = info.get_untracked().is_some_and(|i| i.3.has(Perms::ATTACH_FILES));
        let files = composer::files_of(e.data_transfer().and_then(|d| d.files()));
        if can && !files.is_empty() {
            uploads.add(s, files);
        }
    };

    view! {
        <main class="main" class:dragging=move || dragging.get()
              on:dragover=move |e| { e.prevent_default(); dragging.set(true) }
              on:dragleave=move |e: web_sys::DragEvent| if e.related_target().is_none() { dragging.set(false) }
              on:drop=drop_files>
            <header class="topbar">
                <MenuButton/>
                {move || match kind() {
                    ChannelKind::Voice => view! { <Icon name="speaker"/> }.into_any(),
                    ChannelKind::Thread => view! { <Icon name="thread"/> }.into_any(),
                    ChannelKind::Dm => view! { <b class="at">"@"</b> }.into_any(),
                    ChannelKind::Group => view! { <Icon name="users"/> }.into_any(),
                    _ => view! { <Icon name="hash"/> }.into_any(),
                }}
                <h1>{move || info.get().map(|i| i.0)}</h1>
                <p class="topic" title=move || info.get().map(|i| i.1)>{move || info.get().map(|i| i.1)}</p>
                <div class="tools">
                    <Show when=move || private() && !in_this()>
                        <IconButton name="phone" title="Ligar" on_click=move |_| menus::start_call(channel)/>
                        <IconButton name="video" title="Ligar com vídeo" on_click=move |_| {
                            menus::start_call(channel);
                            gloo_timers::callback::Timeout::new(900, voice::toggle_camera).forget();
                        }/>
                    </Show>
                    <Show when=move || kind() == ChannelKind::Voice>
                        <IconButton name="message" title="Conversa do canal" active=chat_open
                                    on_click=move |_| chat_open.update(|c| *c = !*c)/>
                    </Show>
                    <IconButton name="pin" title="Mensagens fixadas"
                        active=Signal::derive(move || s.panel.get() == Some(Panel::Pins))
                        on_click=move |_| toggle_panel(s, Panel::Pins)/>
                    <Show when=move || kind() == ChannelKind::Text>
                        <IconButton name="thread" title="Tópicos"
                            active=Signal::derive(move || s.panel.get() == Some(Panel::Threads))
                            on_click=move |_| toggle_panel(s, Panel::Threads)/>
                    </Show>
                    <IconButton name="search" title="Buscar"
                        active=Signal::derive(move || s.panel.get() == Some(Panel::Search))
                        on_click=move |_| toggle_panel(s, Panel::Search)/>
                    <Show when=move || { kind() != ChannelKind::Dm }>
                        <IconButton name="users" title="Lista de membros"
                            active=Signal::derive(move || s.prefs.with(|p| p.show_members))
                            on_click=move |_| { s.panel.set(None); s.set_prefs(|p| p.show_members = !p.show_members) }/>
                    </Show>
                </div>
            </header>
            <Show when=show_call>
                <CallView channel=channel compact=Signal::derive(move || private() || chat_open.get())/>
            </Show>
            <Show when=show_chat>
                <Messages channel=channel uploads=uploads/>
                <Composer channel=channel uploads=uploads/>
            </Show>
        </main>
    }
}

fn toggle_panel(s: Store, p: Panel) {
    s.panel.update(|x| *x = if *x == Some(p) { None } else { Some(p) });
}

#[component]
fn Messages(channel: Id, uploads: Uploads) -> impl IntoView {
    let _ = uploads;
    let s = store();
    let scroller: NodeRef<html::Div> = NodeRef::new();
    let at_bottom = RwSignal::new(true);
    // onde a leitura estava quando o canal foi aberto
    let unread_after = s.reads.with_untracked(|r| r.get(&channel).map(|r| r.last_read));
    let ids = Memo::new(move |_| {
        s.logs.with(|l| l.get(&channel).map(|l| l.list.iter().map(|m| m.id).collect::<Vec<_>>()).unwrap_or_default())
    });
    let flags = Memo::new(move |_| {
        s.logs.with(|l| {
            l.get(&channel).map(|l| (l.loaded, l.loading, l.has_more, l.at_latest)).unwrap_or((false, true, false, true))
        })
    });
    // busca quando ainda não há mensagens (primeira vez ou depois de reconectar)
    Effect::new(move |_| {
        let missing = s.logs.with(|l| !l.contains_key(&channel));
        if missing {
            untrack(|| s.load_latest(channel));
        }
    });

    // primeiro id e altura anterior, para manter a posição ao carregar antigas
    let anchor = StoredValue::new((0i64, 0i32));
    Effect::new(move |_| {
        let list = ids.get();
        let highlight = s.highlight.get();
        let Some(el) = scroller.get() else { return };
        request_animation_frame(move || {
            if let Some(h) = highlight
                && let Ok(Some(row)) = el.query_selector(&format!("[data-id=\"{h}\"]"))
            {
                at_bottom.set(false);
                let opts = js::object(&[("block", "center".into())]);
                let _ = js::call(&row, "scrollIntoView", &[opts]);
                gloo_timers::callback::Timeout::new(2500, move || {
                    if s.highlight.get_untracked() == Some(h) {
                        s.highlight.set(None);
                    }
                })
                .forget();
            } else if at_bottom.get_untracked() {
                el.set_scroll_top(el.scroll_height());
            } else {
                let (first, height) = anchor.get_value();
                if list.first().is_some_and(|f| *f != first) && list.contains(&first) {
                    el.set_scroll_top(el.scroll_top() + el.scroll_height() - height);
                }
            }
            anchor.set_value((list.first().copied().unwrap_or(0), el.scroll_height()));
            if at_bottom.get_untracked() && flags.get_untracked().3 && js::document().has_focus().unwrap_or(false) {
                s.ack(channel);
            }
        });
    });

    let scroll = move |_| {
        let Some(el) = scroller.get_untracked() else { return };
        let distance = el.scroll_height() - el.scroll_top() - el.client_height();
        let bottom = distance < 40;
        if bottom != at_bottom.get_untracked() {
            at_bottom.set(bottom);
        }
        anchor.update_value(|a| a.1 = el.scroll_height());
        if el.scroll_top() < 300 {
            s.load_older(channel);
        }
        if distance < 300 {
            s.load_newer(channel);
        }
        if bottom && flags.get_untracked().3 {
            s.ack(channel);
        }
    };
    // imagens carregando mudam a altura
    let loaded_media = move |_: web_sys::Event| {
        if at_bottom.get_untracked()
            && let Some(el) = scroller.get_untracked()
        {
            el.set_scroll_top(el.scroll_height());
        }
    };
    Effect::new(move |_| {
        let Some(el) = scroller.get() else { return };
        let c = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::new(loaded_media);
        // o evento `load` não sobe, então escutamos na fase de captura
        let _ = el.add_event_listener_with_callback_and_bool("load", c.as_ref().unchecked_ref(), true);
        c.forget();
    });

    let jump_present = move |_| {
        at_bottom.set(true);
        if !flags.get_untracked().3 {
            s.logs.update(|l| {
                l.remove(&channel);
            });
        } else if let Some(el) = scroller.get_untracked() {
            el.set_scroll_top(el.scroll_height());
        }
        s.ack(channel);
    };

    view! {
        <div class="messages-wrap">
            <div class="messages" node_ref=scroller on:scroll=scroll>
                <div class="spacer"></div>
                {move || {
                    let (loaded, loading, has_more, _) = flags.get();
                    if loading {
                        view! { <div class="loading">"Carregando…"</div> }.into_any()
                    } else if loaded && !has_more {
                        view! { <Welcome channel=channel/> }.into_any()
                    } else {
                        ().into_any()
                    }
                }}
                <For each=move || ids.get() key=|id| *id
                     children=move |id| view! { <MessageRow channel=channel id=id unread_after=unread_after/> }/>
            </div>
            <Show when=move || !at_bottom.get() || !flags.get().3>
                <button class="jump" on:click=jump_present>"Ir para as mensagens recentes ↓"</button>
            </Show>
        </div>
    }
}

#[component]
fn Welcome(channel: Id) -> impl IntoView {
    let s = store();
    let c = s.channel_untracked(channel);
    let (title, text) = match &c {
        Some(c) if c.kind.is_private() => (s.dm_name(c), "Este é o começo da conversa.".to_owned()),
        Some(c) => (format!("Boas-vindas a #{}", c.name), "Este é o começo do canal.".to_owned()),
        None => (String::new(), String::new()),
    };
    view! { <div class="welcome"><h2>{title}</h2><p>{text}</p></div> }
}

/// Como a linha se relaciona com a anterior.
#[derive(Clone, PartialEq)]
struct Row {
    message: Message,
    grouped: bool,
    new_day: bool,
    first_unread: bool,
}

#[component]
fn MessageRow(channel: Id, id: Id, unread_after: Option<Id>) -> impl IntoView {
    let s = store();
    let row = Memo::new(move |_| {
        s.logs.with(|l| {
            let list = &l.get(&channel)?.list;
            let i = list.iter().position(|m| m.id == id)?;
            let message = list[i].clone();
            let prev = i.checked_sub(1).map(|p| &list[p]);
            let time = if message.nonce.is_some() && message.id > (1 << 62) {
                js::now() as i64
            } else {
                id_timestamp(message.id)
            };
            let new_day = prev.is_none_or(|p| !util::same_day(id_timestamp(p.id), time));
            let first_unread = unread_after
                .is_some_and(|r| message.id > r && prev.is_some_and(|p| p.id <= r) && message.author.id != s.my_id());
            let grouped = !new_day
                && !first_unread
                && message.reply_to.is_none()
                && message.kind == MessageKind::Normal
                && prev.is_some_and(|p| {
                    p.author.id == message.author.id
                        && p.kind == MessageKind::Normal
                        && time - id_timestamp(p.id) < 7 * 60_000
                });
            Some(Row { message, grouped, new_day, first_unread })
        })
    });
    move || {
        row.get().map(|r| {
            let day = r.new_day.then(|| {
                let t = if r.message.nonce.is_some() && r.message.id > (1 << 62) {
                    js::now() as i64
                } else {
                    id_timestamp(r.message.id)
                };
                view! { <div class="divider"><span>{util::day_label(t)}</span></div> }
            });
            let unread = r.first_unread.then(|| view! { <div class="divider unread"><span>"Novas"</span></div> });
            let body = if r.message.kind == MessageKind::Normal {
                normal_message(s, r.message, r.grouped).into_any()
            } else {
                system_message(s, r.message).into_any()
            };
            view! { {day} {unread} {body} }
        })
    }
}

fn system_message(s: Store, m: Message) -> impl IntoView {
    let author = m.author.id;
    let guild = m.guild_id;
    let (icon, text) = match m.kind {
        MessageKind::Join => ("user-plus", "entrou na conversa.".to_owned()),
        MessageKind::Pin => ("pin", "fixou uma mensagem.".to_owned()),
        MessageKind::Call => ("phone", "iniciou uma chamada.".to_owned()),
        MessageKind::ThreadCreated => ("thread", format!("criou o tópico “{}”.", m.content)),
        MessageKind::Normal => ("message", m.content.clone()),
    };
    view! {
        <div class="msg system" data-id=m.id.to_string()>
            <span class="gutter"><Icon name=icon size=18/></span>
            <div class="body">
                <b class="author" style:color=s.color_in(guild, author)
                   on:click=move |_| s.modal.set(Some(Modal::Profile(author)))>{move || s.name_in(guild, author)}</b>
                " " {text}
                <time>{util::stamp(id_timestamp(m.id))}</time>
            </div>
        </div>
    }
}

fn attachment(s: Store, a: Attachment) -> AnyView {
    let url = api::file(&a.url);
    if a.mime.starts_with("image/") {
        let full = url.clone();
        view! {
            <button class="att-image" on:click=move |_| s.modal.set(Some(Modal::Image(full.clone())))>
                <img src=url alt=a.name loading="lazy"/>
            </button>
        }
        .into_any()
    } else if a.mime.starts_with("video/") {
        view! { <video class="att-video" src=url controls preload="metadata"></video> }.into_any()
    } else if a.mime.starts_with("audio/") {
        view! { <div class="att-audio"><span>{a.name}</span><audio src=url controls preload="metadata"></audio></div> }
            .into_any()
    } else {
        view! {
            <a class="att-file" href=url target="_blank" rel="noopener noreferrer" download=a.name.clone()>
                <Icon name="download" size=24/>
                <span><b>{a.name.clone()}</b><small>{util::size_label(a.size)}</small></span>
            </a>
        }
        .into_any()
    }
}

fn poll(s: Store, m: &Message, p: &Poll) -> impl IntoView + use<> {
    let me = s.my_id();
    let (channel, id) = (m.channel_id, m.id);
    let total: usize = p.options.iter().map(|o| o.voters.len()).sum();
    let multi = p.multi;
    let options = p
        .options
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let votes = o.voters.len();
            let pct = (votes * 100).checked_div(total).unwrap_or(0);
            let mine = o.voters.contains(&me);
            view! {
                <button class="poll-option" class:mine=mine on:click=move |_| s.send(
                    Method::PUT, format!("/channels/{channel}/messages/{id}/poll/{i}"), Some(json!({ "on": !mine })))>
                    <i style:width=format!("{pct}%")></i>
                    <span>{o.text.clone()}</span>
                    <small>{format!("{votes} · {pct}%")}</small>
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="poll">
            <b>{p.question.clone()}</b>
            <small class="muted">{if multi { "Escolha quantas quiser" } else { "Escolha uma" }}</small>
            {options}
            <small class="muted">{format!("{total} voto(s)")}</small>
        </div>
    }
}

fn reaction_path(channel: Id, message: Id, emoji: &str) -> String {
    format!("/channels/{channel}/messages/{message}/reactions/{}", js_sys::encode_uri_component(emoji))
}

fn reactions(s: Store, m: &Message) -> impl IntoView + use<> {
    let me = s.my_id();
    let (channel, id) = (m.channel_id, m.id);
    let guild = m.guild_id;
    m.reactions
        .iter()
        .map(|r| {
            let emoji = r.emoji.clone();
            let mine = r.users.contains(&me);
            let names: Vec<String> = r.users.iter().take(20).map(|u| s.name_in(guild, *u)).collect();
            let label = match emoji.strip_prefix(':').and_then(|e| e.rsplit_once(':')) {
                Some((name, eid)) => {
                    let eid: Id = eid.parse().unwrap_or(0);
                    let url = guild
                        .and_then(|g| s.guild(g))
                        .and_then(|g| g.emojis.into_iter().find(|e| e.id == eid))
                        .map(|e| api::file(&e.url));
                    match url {
                        Some(u) => view! { <img class="emoji" src=u alt=name.to_owned()/> }.into_any(),
                        None => format!(":{name}:").into_any(),
                    }
                }
                None => emoji.clone().into_any(),
            };
            let count = r.users.len();
            view! {
                <button class="reaction" class:mine=mine title=names.join(", ") on:click=move |_| s.send(
                    if mine { Method::DELETE } else { Method::PUT }, reaction_path(channel, id, &emoji), None)>
                    {label}<span>{count}</span>
                </button>
            }
        })
        .collect_view()
}

fn normal_message(s: Store, m: Message, grouped: bool) -> impl IntoView {
    let me = s.my_id();
    let (channel, id, guild) = (m.channel_id, m.id, m.guild_id);
    let author = m.author.id;
    let pending = m.nonce.is_some() && m.id > (1 << 62);
    let mentioned = m.mention_everyone || m.mentions.contains(&me);
    let time = if pending { js::now() as i64 } else { id_timestamp(m.id) };
    let picker = RwSignal::new(false);
    let editing = move || s.editing.get() == Some(id);

    let react = move |emoji: String| {
        picker.set(false);
        s.send(Method::PUT, reaction_path(channel, id, &emoji), None);
    };
    let menu_message = m.clone();
    let menu = move |e: web_sys::MouseEvent| {
        if !pending {
            s.open_menu(&e, menus::message_menu(s, menu_message.clone()), None)
        }
    };
    let menu_button = menu.clone();
    let reply_message = m.clone();
    let content = m.content.clone();
    let edit_source = m.content.clone();
    let poll_view = m.poll.as_ref().map(|p| poll(s, &m, p));
    let reaction_view = reactions(s, &m);
    let has_reactions = !m.reactions.is_empty();
    let can_react = s.channel_untracked(channel).is_some_and(|c| c.my_perms.has(Perms::ADD_REACTIONS));
    let thread = m.thread_id;
    let user = m.author.clone();

    view! {
        <article class="msg" class:grouped=grouped class:mentioned=mentioned class:pending=pending
                 class:highlight=move || s.highlight.get() == Some(id) data-id=id.to_string() on:contextmenu=menu>
            {m.reply_to.clone().map(|r| {
                let target = r.id;
                view! {
                    <button class="reply-line" on:click=move |_| if target != 0 { s.jump(channel, target) }>
                        {if target == 0 {
                            view! { <em>"mensagem apagada"</em> }.into_any()
                        } else {
                            view! {
                                <b style:color=s.color_in(guild, r.author.id)>{s.name_in(guild, r.author.id)}</b>
                                <span>{if r.content.is_empty() { "anexo".to_owned() } else {
                                    let c = s.channel_untracked(channel);
                                    c.map(|c| composer::decode(s, &c, &r.content)).unwrap_or(r.content.clone())
                                }}</span>
                            }.into_any()
                        }}
                    </button>
                }
            })}
            <span class="gutter">
                {if grouped {
                    view! { <time class="hover-time">{util::time_of(time)}</time> }.into_any()
                } else {
                    let current = untrack(|| s.find_user(author)).unwrap_or(user.clone());
                    view! {
                        <button class="plain" on:click=move |e| s.open_menu(&e, menus::user_menu(s, author, guild), None)>
                            {avatar(&current, 40, false)}
                        </button>
                    }.into_any()
                }}
            </span>
            <div class="body">
                {(!grouped).then(|| view! {
                    <div class="meta">
                        <b class="author" style:color=move || s.color_in(guild, author)
                           on:click=move |_| s.modal.set(Some(Modal::Profile(author)))
                           on:contextmenu=move |e| s.open_menu(&e, menus::user_menu(s, author, guild), None)>
                            {move || s.name_in(guild, author)}
                        </b>
                        <time>{util::stamp(time)}</time>
                        {m.pinned.then(|| view! { <span class="pinned" title="Fixada"><Icon name="pin" size=12/></span> })}
                    </div>
                })}
                <Show when=editing fallback={
                    let edited = m.edited_at;
                    move || view! {
                        {(!content.is_empty()).then(|| markdown::render(s, guild, &content))}
                        {edited.map(|t| view! { <small class="edited" title=util::stamp(t)>"(editado)"</small> })}
                    }
                }>
                    <EditBox channel=channel message=id content=edit_source.clone()/>
                </Show>
                {(!m.attachments.is_empty()).then(|| view! {
                    <div class="attachments">{m.attachments.iter().cloned().map(|a| attachment(s, a)).collect_view()}</div>
                })}
                {poll_view}
                {thread.map(|t| view! {
                    <button class="thread-link" on:click=move |_| s.go_channel(t)>
                        <Icon name="thread" size=14/>
                        {move || s.channel(t).map(|c| c.name).unwrap_or_else(|| "tópico".into())}
                        <span>"Abrir tópico ›"</span>
                    </button>
                })}
                {has_reactions.then(|| view! { <div class="reactions">{reaction_view}</div> })}
            </div>
            {(!pending).then(|| view! {
                <div class="msg-tools" class:open=move || picker.get()>
                    {can_react.then(|| ["👍", "❤️", "😂"].map(|e| view! {
                        <button class="iconbtn quick" title="Reagir" on:click=move |_| react(e.to_owned())>{e}</button>
                    }).collect_view())}
                    {can_react.then(|| view! {
                        <IconButton name="smile" title="Adicionar reação" size=18 on_click=move |e: web_sys::MouseEvent| {
                            e.stop_propagation();
                            picker.update(|p| *p = !*p)
                        }/>
                    })}
                    <IconButton name="reply" title="Responder" size=18
                                on_click=move |_| s.reply_to.set(Some(reply_message.clone()))/>
                    {(author == me).then(|| view! {
                        <IconButton name="edit" title="Editar" size=18 on_click=move |_| s.editing.set(Some(id))/>
                    })}
                    <IconButton name="more" title="Mais opções" size=18 on_click=menu_button.clone()/>
                    <Show when=move || picker.get()>
                        <div class="picker-anchor down" on:mouseleave=move |_| picker.set(false)>
                            <EmojiPicker guild=guild on_pick=react/>
                        </div>
                    </Show>
                </div>
            })}
        </article>
    }
}

#[component]
fn EditBox(channel: Id, message: Id, content: String) -> impl IntoView {
    let s = store();
    let initial = s.channel_untracked(channel).map(|c| untrack(|| composer::decode(s, &c, &content))).unwrap_or(content);
    let text = RwSignal::new(initial.clone());
    let area: NodeRef<html::Textarea> = NodeRef::new();
    Effect::new(move |_| {
        if let Some(a) = area.get() {
            let _ = a.focus();
            let n = a.value().encode_utf16().count() as u32;
            let _ = a.set_selection_range(n, n);
        }
    });
    let save = move || {
        let raw = text.get_untracked();
        if raw.trim().is_empty() {
            s.confirm("Excluir mensagem", "A mensagem ficou vazia. Excluir?", "Excluir", move || {
                s.send(Method::DELETE, format!("/channels/{channel}/messages/{message}"), None)
            });
        } else if raw != initial
            && let Some(c) = s.channel_untracked(channel)
        {
            let content = untrack(|| composer::encode(s, &c, &raw));
            s.send(Method::PATCH, format!("/channels/{channel}/messages/{message}"), Some(json!({ "content": content })));
        }
        s.editing.set(None);
    };
    let save_key = save.clone();
    view! {
        <div class="editbox">
            <textarea node_ref=area rows="2" prop:value=move || text.get()
                on:input=move |e| text.set(event_target_value(&e))
                on:keydown=move |e| match e.key().as_str() {
                    "Escape" => { e.stop_propagation(); s.editing.set(None) }
                    "Enter" if !e.shift_key() => { e.prevent_default(); save_key() }
                    _ => {}
                }></textarea>
            <small>
                "Esc para " <button class="link" on:click=move |_| s.editing.set(None)>"cancelar"</button>
                " · Enter para " <button class="link" on:click=move |_| save()>"salvar"</button>
            </small>
        </div>
    }
}
