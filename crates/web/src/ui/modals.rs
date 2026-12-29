use gloo_net::http::Method;
use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::*;
use serde_json::{Value, json};

use super::common::*;
use super::menus;
use super::server_settings::{ChannelSettings, GuildSettings};
use super::settings::UserSettings;
use crate::store::{Modal, Store, store};
use crate::{api, platform, util, voice};

#[component]
pub fn ModalHost() -> impl IntoView {
    let s = store();
    // Modal não implementa PartialEq; reconstrói apenas quando o sinal muda
    move || {
        s.modal.get().map(|m| match m {
            Modal::CreateGuild => view! { <CreateGuild/> }.into_any(),
            Modal::Invite(channel) => view! { <InviteDialog channel=channel/> }.into_any(),
            Modal::JoinInvite(code) => view! { <JoinInvite code=code/> }.into_any(),
            Modal::CreateChannel { guild, parent, kind } => {
                view! { <CreateChannel guild=guild parent=parent initial=kind/> }.into_any()
            }
            Modal::ChannelSettings(id) => view! { <ChannelSettings channel=id/> }.into_any(),
            Modal::GuildSettings(id) => view! { <GuildSettings guild=id/> }.into_any(),
            Modal::UserSettings => view! { <UserSettings/> }.into_any(),
            Modal::Profile(id) => view! { <Profile user=id/> }.into_any(),
            Modal::Confirm { title, text, button, action } => view! {
                <Dialog title=title class="small">
                    <p>{text}</p>
                    <footer>
                        <button class="btn" on:click=move |_| s.modal.set(None)>"Cancelar"</button>
                        <button class="btn danger" on:click=move |_| { s.modal.set(None); action.run(()) }>{button}</button>
                    </footer>
                </Dialog>
            }
            .into_any(),
            Modal::Prompt { title, label, initial, button, action } => {
                view! { <PromptDialog title=title label=label initial=initial button=button action=action/> }.into_any()
            }
            Modal::NewDm { group } => view! { <NewDm group=group/> }.into_any(),
            Modal::ScreenShare => view! { <ScreenShare/> }.into_any(),
            Modal::Image(url) => view! {
                <div class="overlay lightbox" on:click=move |_| s.modal.set(None)>
                    <img src=url.clone() alt="" on:click=|e| e.stop_propagation()/>
                    <a href=url.clone() target="_blank" rel="noopener noreferrer" on:click=|e| e.stop_propagation()>
                        "Abrir original"
                    </a>
                </div>
            }
            .into_any(),
            Modal::QuickSwitcher => view! { <QuickSwitcher/> }.into_any(),
            Modal::CreatePoll(channel) => view! { <CreatePoll channel=channel/> }.into_any(),
        })
    }
}

#[component]
fn PromptDialog(title: String, label: String, initial: String, button: String, action: Callback<String>) -> impl IntoView {
    let s = store();
    let value = RwSignal::new(initial);
    view! {
        <Dialog title=title class="small">
            <form on:submit=move |e| {
                e.prevent_default();
                let v = value.get_untracked();
                s.modal.set(None);
                action.run(v);
            }>
                <label>{label}
                    <input autofocus prop:value=move || value.get() on:input=move |e| value.set(event_target_value(&e))/>
                </label>
                <footer>
                    <button type="button" class="btn" on:click=move |_| s.modal.set(None)>"Cancelar"</button>
                    <button class="btn primary">{button}</button>
                </footer>
            </form>
        </Dialog>
    }
}

/// Aceita o código puro ou o link inteiro.
fn invite_code(input: &str) -> String {
    input.trim().trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned()
}

#[component]
fn CreateGuild() -> impl IntoView {
    let s = store();
    let name = RwSignal::new(s.me.get_untracked().map(|m| format!("Servidor de {}", m.user.display_name)).unwrap_or_default());
    let code = RwSignal::new(String::new());
    view! {
        <Dialog title="Adicionar servidor" class="small">
            <form on:submit=move |e| {
                e.prevent_default();
                s.modal.set(None);
                s.send_then(Method::POST, "/guilds".into(), Some(json!({ "name": name.get_untracked() })), move |v| {
                    if let Ok(g) = serde_json::from_value::<Guild>(v) {
                        let id = g.id;
                        if s.guilds.with_untracked(|x| !x.iter().any(|y| y.id == id)) {
                            s.guilds.update(|x| x.push(g));
                        }
                        s.go_guild(id);
                    }
                });
            }>
                <label>"Criar o seu"
                    <input required maxlength="80" prop:value=move || name.get()
                           on:input=move |e| name.set(event_target_value(&e))/>
                </label>
                <button class="btn primary wide">"Criar servidor"</button>
            </form>
            <hr/>
            <form on:submit=move |e| {
                e.prevent_default();
                s.modal.set(Some(Modal::JoinInvite(invite_code(&code.get_untracked()))));
            }>
                <label>"Entrar com um convite"
                    <input required placeholder="código ou link" prop:value=move || code.get()
                           on:input=move |e| code.set(event_target_value(&e))/>
                </label>
                <button class="btn wide">"Entrar"</button>
            </form>
        </Dialog>
    }
}

#[component]
fn JoinInvite(code: String) -> impl IntoView {
    let s = store();
    let invite = RwSignal::new(None::<Result<Invite, String>>);
    let path = format!("/invites/{}", String::from(js_sys::encode_uri_component(&code)));
    let fetch = path.clone();
    spawn_local(async move {
        let _ = invite.try_set(Some(api::get::<Invite>(&fetch).await.map_err(|e| e.message)));
    });
    let accept = move |_| {
        let path = path.clone();
        s.modal.set(None);
        s.send_then(Method::POST, path, None, move |v| {
            let (Some(g), Some(c)) = (v["guild_id"].as_i64(), v["channel_id"].as_i64()) else { return };
            // o GuildSync pode chegar um instante depois da resposta
            gloo_timers::callback::Timeout::new(250, move || {
                s.go_guild(g);
                s.go_channel(c);
            })
            .forget();
        });
    };
    view! {
        <Dialog title="Convite" class="small">
            {move || match invite.get() {
                None => view! { <p>"Carregando…"</p> }.into_any(),
                Some(Err(e)) => view! { <p class="form-error">{e}</p> }.into_any(),
                Some(Ok(i)) => view! {
                    <div class="invite-card">
                        {match &i.guild_icon {
                            Some(u) => view! { <img src=api::file(u) alt=""/> }.into_any(),
                            None => view! { <span class="initials">{util::initials(&i.guild_name)}</span> }.into_any(),
                        }}
                        <p class="muted">{format!("{} convidou você para", i.inviter.display_name)}</p>
                        <h3>{i.guild_name.clone()}</h3>
                        <p class="muted">{format!("{} membro(s)", i.member_count)}</p>
                        <button class="btn primary wide" on:click=accept.clone()>"Aceitar convite"</button>
                    </div>
                }.into_any(),
            }}
        </Dialog>
    }
}

#[component]
fn InviteDialog(channel: Id) -> impl IntoView {
    let s = store();
    let code = RwSignal::new(String::new());
    let max_age = RwSignal::new(7 * 86_400u64);
    let max_uses = RwSignal::new(0u32);
    let copied = RwSignal::new(false);
    let generation = StoredValue::new(0u32);
    let generate = move || {
        let n = generation.get_value() + 1;
        generation.set_value(n);
        // enquanto o novo convite é criado, não mostra um link incompleto
        let _ = code.try_set(String::new());
        let _ = copied.try_set(false);
        let body = json!({ "max_age": max_age.get_untracked(), "max_uses": max_uses.get_untracked() });
        spawn_local(async move {
            match api::post::<Invite>(&format!("/channels/{channel}/invites"), body).await {
                Ok(i) => {
                    if generation.get_value() == n {
                        let _ = code.try_set(i.code);
                    }
                }
                Err(e) => {
                    if generation.get_value() == n {
                        s.fail(e);
                    }
                }
            }
        });
    };
    generate();
    let link = move || {
        let c = code.get();
        if c.is_empty() { String::new() } else { format!("{}/invite/{}", api::base(), c) }
    };
    view! {
        <Dialog title="Convidar pessoas" class="small">
            <label>"Link do convite"
                <div class="row">
                    <input readonly prop:value=link placeholder="Gerando convite…"/>
                    <button class="btn primary"
                        disabled=move || code.get().is_empty()
                        on:click=move |_| {
                            let l = link();
                            if !l.is_empty() {
                                platform::copy(&l);
                                copied.set(true);
                            }
                        }>
                        {move || if copied.get() { "Copiado!" } else { "Copiar" }}
                    </button>
                </div>
            </label>
            <p class="muted">"Código: " <b>{move || code.get()}</b></p>
            <div class="row">
                <label>"Expira em"
                    <select on:change=move |e| { max_age.set(event_target_value(&e).parse().unwrap_or(0)); generate() }>
                        <option value="1800">"30 minutos"</option>
                        <option value="3600">"1 hora"</option>
                        <option value="86400">"1 dia"</option>
                        <option value="604800" selected>"7 dias"</option>
                        <option value="0">"Nunca"</option>
                    </select>
                </label>
                <label>"Usos"
                    <select on:change=move |e| { max_uses.set(event_target_value(&e).parse().unwrap_or(0)); generate() }>
                        <option value="0">"Ilimitado"</option>
                        <option value="1">"1"</option>
                        <option value="5">"5"</option>
                        <option value="25">"25"</option>
                        <option value="100">"100"</option>
                    </select>
                </label>
            </div>
        </Dialog>
    }
}

#[component]
fn CreateChannel(guild: Id, parent: Option<Id>, initial: ChannelKind) -> impl IntoView {
    let s = store();
    let kind = RwSignal::new(initial);
    let name = RwSignal::new(String::new());
    let private = RwSignal::new(false);
    let category = initial == ChannelKind::Category;
    let title = if category { "Criar categoria" } else { "Criar canal" };
    view! {
        <Dialog title=title class="small">
            <form on:submit=move |e| {
                e.prevent_default();
                s.modal.set(None);
                let body = json!({
                    "name": name.get_untracked(), "kind": kind.get_untracked(),
                    "parent_id": parent, "private": private.get_untracked(),
                });
                s.send_then(Method::POST, format!("/guilds/{guild}/channels"), Some(body), move |v| {
                    if let Some(id) = v["id"].as_i64()
                        && v["kind"] == "text"
                    {
                        gloo_timers::callback::Timeout::new(200, move || s.go_channel(id)).forget();
                    }
                });
            }>
                {(!category).then(|| view! {
                    <div class="choices">
                        {[(ChannelKind::Text, "hash", "Texto", "Mensagens, arquivos, enquetes"),
                          (ChannelKind::Voice, "speaker", "Voz", "Voz, câmera e transmissão de tela")]
                            .map(|(k, icon, label, hint)| view! {
                                <button type="button" class:sel=move || kind.get() == k on:click=move |_| kind.set(k)>
                                    <Icon name=icon size=24/><span><b>{label}</b><small>{hint}</small></span>
                                </button>
                            }).collect_view()}
                    </div>
                })}
                <label>"Nome"
                    <input required maxlength="60" autofocus prop:value=move || name.get()
                           on:input=move |e| name.set(event_target_value(&e))/>
                </label>
                <Toggle label="Privado" hint="Só quem tiver permissão poderá ver" value=private
                        on_change=move |v| private.set(v)/>
                <footer>
                    <button type="button" class="btn" on:click=move |_| s.modal.set(None)>"Cancelar"</button>
                    <button class="btn primary">"Criar"</button>
                </footer>
            </form>
        </Dialog>
    }
}

#[component]
fn Profile(user: Id) -> impl IntoView {
    let s = store();
    let data = RwSignal::new(None::<Value>);
    spawn_local(async move {
        if let Ok(v) = api::get::<Value>(&format!("/users/{user}")).await {
            let _ = data.try_set(Some(v));
        }
    });
    let guild = s.current_guild();
    let info = move || {
        data.get()
            .and_then(|d| serde_json::from_value::<User>(d["user"].clone()).ok())
            .or_else(|| s.find_user(user))
    };
    let member = guild.and_then(|g| {
        s.guilds.with_untracked(|gs| {
            gs.iter().find(|x| x.id == g).and_then(|g| {
                g.members.iter().find(|m| m.user.id == user).map(|m| {
                    let roles: Vec<Role> = g.roles.iter().filter(|r| r.id != g.id && m.roles.contains(&r.id)).cloned().collect();
                    (m.clone(), roles)
                })
            })
        })
    });
    let me = user == s.my_id();
    let volume = move || s.prefs.with(|p| p.user_volumes.get(&user).copied().unwrap_or(1.0));
    let in_call_with = move || {
        let channel = voice::ui().channel.get();
        !me && channel.is_some() && s.voice_states.with(|v| v.get(&user).map(|v| v.channel_id)) == channel
    };

    view! {
        <Dialog title="Perfil" class="profile">
            {move || info().map(|u| {
                let accent = if u.accent.is_empty() { util::color_for(u.id) } else { u.accent.clone() };
                view! {
                    <div class="banner" style:background=accent></div>
                    <div class="profile-head">{avatar(&u, 80, true)}</div>
                    <h3>{u.display_name.clone()}</h3>
                    <p class="muted">"@" {u.username.clone()} " · " {status_label(u.status)}</p>
                    {(!u.custom_status.is_empty()).then(|| view! { <p>{u.custom_status.clone()}</p> })}
                    {(!u.bio.is_empty()).then(|| view! { <h5>"Sobre mim"</h5><p class="bio">{u.bio.clone()}</p> })}
                }
            })}
            {member.clone().map(|(m, roles)| view! {
                <h5>"Membro desde"</h5>
                <p>{util::day_label(m.joined_at)}</p>
                {m.timeout_until.map(|t| view! { <p class="form-error">{format!("Castigado até {}", util::stamp(t))}</p> })}
                {(!roles.is_empty()).then(|| view! {
                    <h5>"Cargos"</h5>
                    <div class="roles">
                        {roles.iter().map(|r| view! {
                            <span class="role-chip"><i style:background=r.color.clone()></i>{r.name.clone()}</span>
                        }).collect_view()}
                    </div>
                })}
            })}
            <h5>"Conta criada em"</h5>
            <p>{util::id_date(user)}</p>
            {move || {
                let list: Vec<(Id, String)> = data.get()
                    .and_then(|d| serde_json::from_value(d["mutual_guilds"].clone()).ok()).unwrap_or_default();
                (!me && !list.is_empty()).then(|| view! {
                    <h5>{format!("Servidores em comum — {}", list.len())}</h5>
                    <div class="roles">
                        {list.into_iter().map(|(id, name)| view! {
                            <button class="role-chip" on:click=move |_| { s.modal.set(None); s.go_guild(id) }>{name}</button>
                        }).collect_view()}
                    </div>
                })
            }}
            <Show when=in_call_with>
                <h5>{move || format!("Volume — {:.0}%", volume() * 100.0)}</h5>
                <input type="range" min="0" max="200" prop:value=move || (volume() * 100.0).to_string()
                    on:input=move |e| {
                        let v: f64 = event_target_value(&e).parse().unwrap_or(100.0);
                        s.set_prefs(|p| { p.user_volumes.insert(user, v / 100.0); });
                        voice::apply_volumes();
                    }/>
            </Show>
            <footer>
                {if me {
                    view! { <button class="btn primary" on:click=move |_| s.modal.set(Some(Modal::UserSettings))>"Editar perfil"</button> }.into_any()
                } else {
                    view! {
                        <button class="btn" on:click=move |e: web_sys::MouseEvent|
                            s.open_menu(&e, menus::user_menu(s, user, guild), None)>"Mais…"</button>
                        <button class="btn" on:click=move |_| menus::call_user(s, user)>"Ligar"</button>
                        <button class="btn primary" on:click=move |_| s.open_dm(user)>"Mensagem"</button>
                    }.into_any()
                }}
            </footer>
        </Dialog>
    }
}

#[component]
fn NewDm(group: Option<Id>) -> impl IntoView {
    let s = store();
    let chosen = RwSignal::new(Vec::<Id>::new());
    let name = RwSignal::new(String::new());
    let existing: Vec<Id> = group
        .and_then(|g| s.channel_untracked(g))
        .map(|c| c.recipients.iter().map(|u| u.id).collect())
        .unwrap_or_default();
    let friends: Vec<User> = s
        .relationships
        .get_untracked()
        .into_iter()
        .filter(|r| r.state == FriendState::Friend && !existing.contains(&r.user.id))
        .map(|r| r.user)
        .collect();
    let empty = friends.is_empty();
    let submit = move |_| {
        let ids = chosen.get_untracked();
        s.modal.set(None);
        match group {
            Some(g) => ids.into_iter().for_each(|u| s.send(Method::PUT, format!("/dms/{g}/members/{u}"), None)),
            None => s.send_then(
                Method::POST,
                "/dms".into(),
                Some(json!({ "user_ids": ids, "name": name.get_untracked() })),
                move |v| {
                    if let Ok(c) = serde_json::from_value::<Channel>(v) {
                        let id = c.id;
                        s.upsert_dm(c);
                        s.go_channel(id);
                    }
                },
            ),
        }
    };
    view! {
        <Dialog title=if group.is_some() { "Adicionar ao grupo" } else { "Nova conversa" } class="small">
            {empty.then(|| view! { <p class="muted">"Adicione amigos primeiro, na tela Amigos."</p> })}
            <ul class="people pick">
                {friends.into_iter().map(|u| {
                    let id = u.id;
                    view! {
                        <li>
                            <label>
                                {avatar(&u, 32, true)}
                                <span class="name">{u.display_name.clone()}</span>
                                <input type="checkbox" on:change=move |e| {
                                    let on = event_target_checked(&e);
                                    chosen.update(|c| if on { c.push(id) } else { c.retain(|x| *x != id) })
                                }/>
                            </label>
                        </li>
                    }
                }).collect_view()}
            </ul>
            <Show when=move || group.is_none() && (chosen.with(Vec::len) > 1)>
                <label>"Nome do grupo (opcional)"
                    <input maxlength="50" prop:value=move || name.get() on:input=move |e| name.set(event_target_value(&e))/>
                </label>
            </Show>
            <footer>
                <button class="btn primary" disabled=move || chosen.with(Vec::is_empty) on:click=submit>
                    {move || if group.is_some() { "Adicionar" } else if chosen.with(Vec::len) > 1 { "Criar grupo" } else { "Abrir conversa" }}
                </button>
            </footer>
        </Dialog>
    }
}

#[component]
fn ScreenShare() -> impl IntoView {
    let s = store();
    let p = s.prefs.get_untracked();
    let android = platform::is_app() && platform::is_android();
    view! {
        <Dialog title="Transmitir a tela" class="small">
            <label>"Resolução"
                <select on:change=move |e| s.set_prefs(|p| p.screen_height = event_target_value(&e).parse().unwrap_or(1080))>
                    {[(720, "720p"), (1080, "1080p"), (1440, "1440p"), (2160, "4K (fonte)")].map(|(v, l)| view! {
                        <option value=v.to_string() selected=p.screen_height == v>{l}</option>
                    }).collect_view()}
                </select>
            </label>
            <label>"Quadros por segundo"
                <select on:change=move |e| s.set_prefs(|p| p.screen_fps = event_target_value(&e).parse().unwrap_or(30))>
                    {[(5, "5 (texto e slides)"), (15, "15"), (30, "30"), (60, "60 (jogos)")].map(|(v, l)| view! {
                        <option value=v.to_string() selected=p.screen_fps == v>{l}</option>
                    }).collect_view()}
                </select>
            </label>
            {(!android).then(|| view! {
                <Toggle label="Transmitir o áudio" hint="Disponível para abas e, no Windows, para a tela inteira"
                        value=Signal::derive(move || s.prefs.with(|p| p.screen_audio))
                        on_change=move |v| s.set_prefs(|p| p.screen_audio = v)/>
            })}
            <footer>
                <button class="btn" on:click=move |_| s.modal.set(None)>"Cancelar"</button>
                <button class="btn primary" on:click=move |_| { voice::start_screen(); s.modal.set(None) }>"Transmitir"</button>
            </footer>
        </Dialog>
    }
}

#[component]
fn CreatePoll(channel: Id) -> impl IntoView {
    let s = store();
    let question = RwSignal::new(String::new());
    let options = RwSignal::new(vec![String::new(), String::new()]);
    let multi = RwSignal::new(false);
    view! {
        <Dialog title="Criar enquete" class="small">
            <form on:submit=move |e| {
                e.prevent_default();
                let body = json!({ "poll": {
                    "question": question.get_untracked(), "options": options.get_untracked(), "multi": multi.get_untracked(),
                }});
                s.modal.set(None);
                s.send(Method::POST, format!("/channels/{channel}/messages"), Some(body));
            }>
                <label>"Pergunta"
                    <input required maxlength="300" autofocus prop:value=move || question.get()
                           on:input=move |e| question.set(event_target_value(&e))/>
                </label>
                {move || (0..options.with(Vec::len)).map(|i| view! {
                    <input placeholder=format!("Opção {}", i + 1) maxlength="100" required=i < 2
                        value=options.with_untracked(|o| o[i].clone())
                        on:input=move |e| options.update_untracked(|o| o[i] = event_target_value(&e))/>
                }).collect_view()}
                <Show when=move || options.with(|o| o.len() < 10)>
                    <button type="button" class="link" on:click=move |_| options.update(|o| o.push(String::new()))>
                        "+ adicionar opção"
                    </button>
                </Show>
                <Toggle label="Permitir várias respostas" value=multi on_change=move |v| multi.set(v)/>
                <footer><button class="btn primary">"Publicar"</button></footer>
            </form>
        </Dialog>
    }
}

/// (rótulo, detalhe, ícone, ação)
type Hit = (String, String, &'static str, Callback<()>);

fn hits(s: Store, term: &str) -> Vec<Hit> {
    let t = term.to_lowercase();
    let mut out: Vec<Hit> = Vec::new();
    for c in s.dms.get_untracked() {
        let name = untrack(|| s.dm_name(&c));
        let id = c.id;
        out.push((name, "conversa".into(), "message", Callback::new(move |_| s.go_channel(id))));
    }
    for g in s.guilds.get_untracked() {
        let gid = g.id;
        out.push((g.name.clone(), "servidor".into(), "users", Callback::new(move |_| s.go_guild(gid))));
        for c in g.channels.iter().filter(|c| c.kind != ChannelKind::Category) {
            let (id, voice_channel) = (c.id, c.kind == ChannelKind::Voice);
            let icon = if voice_channel { "speaker" } else { "hash" };
            out.push((c.name.clone(), g.name.clone(), icon, Callback::new(move |_| {
                if voice_channel {
                    voice::join(id);
                }
                s.go_channel(id);
            })));
        }
    }
    for r in s.relationships.get_untracked().into_iter().filter(|r| r.state == FriendState::Friend) {
        let id = r.user.id;
        out.push((r.user.display_name, format!("@{}", r.user.username), "users", Callback::new(move |_| s.open_dm(id))));
    }
    out.retain(|h| h.0.to_lowercase().contains(&t) || h.1.to_lowercase().contains(&t));
    out.truncate(12);
    out
}

#[component]
fn QuickSwitcher() -> impl IntoView {
    let s = store();
    let term = RwSignal::new(String::new());
    let selected = RwSignal::new(0usize);
    let list = move || hits(s, &term.get());
    let pick = move |i: usize| {
        let found = untrack(list).into_iter().nth(i);
        s.modal.set(None);
        if let Some(h) = found {
            h.3.run(());
        }
    };
    let input: NodeRef<leptos::html::Input> = NodeRef::new();
    Effect::new(move |_| {
        if let Some(i) = input.get() {
            let _ = i.focus();
        }
    });
    view! {
        <Dialog title="Ir para…" class="small">
            <input node_ref=input placeholder="Canal, conversa, amigo ou servidor" prop:value=move || term.get()
                on:input=move |e| { term.set(event_target_value(&e)); selected.set(0) }
                on:keydown=move |e| {
                    let n = untrack(list).len().max(1);
                    match e.key().as_str() {
                        "ArrowDown" => { e.prevent_default(); selected.update(|i| *i = (*i + 1) % n) }
                        "ArrowUp" => { e.prevent_default(); selected.update(|i| *i = (*i + n - 1) % n) }
                        "Enter" => { e.prevent_default(); pick(selected.get_untracked()) }
                        _ => {}
                    }
                }/>
            <ul class="hits">
                {move || list().into_iter().enumerate().map(|(i, h)| view! {
                    <li class:sel=move || selected.get() == i on:click=move |_| pick(i)>
                        <Icon name=h.2 size=16/><span>{h.0}</span><small>{h.1}</small>
                    </li>
                }).collect_view()}
            </ul>
        </Dialog>
    }
}
