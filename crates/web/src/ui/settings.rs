//! Configurações do usuário.

use gloo_net::http::Method;
use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::api::{SessionInfo, TotpSetup};
use mental_protocol::*;
use serde_json::{Value, json};
use web_sys::MediaDeviceKind;

use super::common::*;
use crate::store::{Modal, store};
use crate::{api, platform, util, voice};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Profile,
    Account,
    Voice,
    Appearance,
    Notifications,
    Keys,
}

#[component]
pub fn UserSettings() -> impl IntoView {
    let s = store();
    let tab = RwSignal::new(Tab::Profile);
    let tabs = [
        (Tab::Profile, "Meu perfil"),
        (Tab::Account, "Conta e segurança"),
        (Tab::Voice, "Voz e vídeo"),
        (Tab::Appearance, "Aparência"),
        (Tab::Notifications, "Notificações"),
        (Tab::Keys, "Atalhos"),
    ];
    view! {
        <Dialog title="Configurações" class="settings">
            <nav>
                {tabs.map(|(t, label)| view! {
                    <button class:active=move || tab.get() == t on:click=move |_| tab.set(t)>{label}</button>
                }).collect_view()}
                <button class="danger" on:click=move |_| s.confirm("Sair", "Encerrar a sessão neste aparelho?", "Sair",
                                                                   move || s.logout())>
                    "Sair da conta"
                </button>
            </nav>
            <div class="pane">
                {move || match tab.get() {
                    Tab::Profile => view! { <ProfileTab/> }.into_any(),
                    Tab::Account => view! { <AccountTab/> }.into_any(),
                    Tab::Voice => view! { <VoiceTab/> }.into_any(),
                    Tab::Appearance => view! { <AppearanceTab/> }.into_any(),
                    Tab::Notifications => view! { <NotificationsTab/> }.into_any(),
                    Tab::Keys => view! { <KeysTab/> }.into_any(),
                }}
            </div>
        </Dialog>
    }
}

/// Envia a imagem escolhida e devolve o id do upload.
pub fn pick_image(ev: &web_sys::Event, done: impl FnOnce(Id) + 'static) {
    let input: web_sys::HtmlInputElement = event_target(ev);
    let Some(file) = input.files().and_then(|f| f.get(0)) else { return };
    input.set_value("");
    let s = store();
    spawn_local(async move {
        match api::upload(&file).await {
            Ok(a) => done(a.id),
            Err(e) => s.fail(e),
        }
    });
}

#[component]
fn ProfileTab() -> impl IntoView {
    let s = store();
    let Some(me) = s.me.get_untracked() else { return ().into_any() };
    let display = RwSignal::new(me.user.display_name.clone());
    let custom = RwSignal::new(me.user.custom_status.clone());
    let bio = RwSignal::new(me.user.bio.clone());
    let accent = RwSignal::new(if me.user.accent.is_empty() { "#8b5cf6".to_owned() } else { me.user.accent.clone() });
    let status = me.preferred_status;
    let save = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        let body = json!({
            "display_name": display.get_untracked(), "custom_status": custom.get_untracked(),
            "bio": bio.get_untracked(), "accent": accent.get_untracked(),
        });
        s.send_then(Method::PATCH, "/me".into(), Some(body), move |_| s.toast("Perfil salvo.", false));
    };
    view! {
        <h3>"Meu perfil"</h3>
        <div class="avatar-edit">
            {move || s.me.get().map(|m| avatar(&m.user, 80, false))}
            <label class="btn">"Trocar foto"
                <input type="file" accept="image/*" hidden on:change=move |e| pick_image(&e, move |id| {
                    s.send(Method::PATCH, "/me".into(), Some(json!({ "avatar": id.to_string() })))
                })/>
            </label>
            <button class="link" on:click=move |_| s.send(Method::PATCH, "/me".into(), Some(json!({ "avatar": "" })))>
                "Remover"
            </button>
        </div>
        <label>"Status"
            <select on:change=move |e| {
                let v = event_target_value(&e);
                s.send(Method::PATCH, "/me".into(), Some(json!({ "status": v })))
            }>
                {[(Status::Online, "online"), (Status::Idle, "idle"), (Status::Dnd, "dnd"), (Status::Invisible, "invisible")]
                    .map(|(v, key)| view! { <option value=key selected=status == v>{status_label(v)}</option> })
                    .collect_view()}
            </select>
        </label>
        <form on:submit=save>
            <label>"Nome de exibição"
                <input required maxlength="32" prop:value=move || display.get()
                       on:input=move |e| display.set(event_target_value(&e))/>
            </label>
            <label>"Status personalizado"
                <input maxlength="100" prop:value=move || custom.get() on:input=move |e| custom.set(event_target_value(&e))/>
            </label>
            <label>"Sobre mim"
                <textarea rows="3" maxlength="300" prop:value=move || bio.get()
                          on:input=move |e| bio.set(event_target_value(&e))></textarea>
            </label>
            <label class="inline">"Cor do perfil"
                <input type="color" prop:value=move || accent.get() on:input=move |e| accent.set(event_target_value(&e))/>
            </label>
            <button class="btn primary">"Salvar"</button>
        </form>
    }
    .into_any()
}

#[component]
fn AccountTab() -> impl IntoView {
    let s = store();
    let old = RwSignal::new(String::new());
    let new = RwSignal::new(String::new());
    let sessions = RwSignal::new(Vec::<SessionInfo>::new());
    let setup = RwSignal::new(None::<TotpSetup>);
    let code = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let load = move || {
        spawn_local(async move {
            if let Ok(v) = api::get::<Vec<SessionInfo>>("/auth/sessions").await {
                let _ = sessions.try_set(v);
            }
        });
    };
    load();
    let totp = move || s.me.get().is_some_and(|m| m.totp_enabled);
    let username = move || s.me.get().map(|m| m.user.username).unwrap_or_default();

    view! {
        <h3>"Conta e segurança"</h3>
        <p class="muted">"Usuário: " <b>{username}</b></p>

        <h4>"Senha"</h4>
        <form on:submit=move |e| {
            e.prevent_default();
            let body = json!({ "old": old.get_untracked(), "new": new.get_untracked() });
            s.send_then(Method::POST, "/auth/password".into(), Some(body), move |_| {
                old.set(String::new());
                new.set(String::new());
                s.toast("Senha alterada. Os outros aparelhos foram desconectados.", false);
                load();
            });
        }>
            <label>"Senha atual"
                <input type="password" required autocomplete="current-password" prop:value=move || old.get()
                       on:input=move |e| old.set(event_target_value(&e))/>
            </label>
            <label>"Nova senha"
                <input type="password" required minlength="8" autocomplete="new-password" prop:value=move || new.get()
                       on:input=move |e| new.set(event_target_value(&e))/>
            </label>
            <button class="btn">"Alterar senha"</button>
        </form>

        <h4>"Verificação em duas etapas"</h4>
        <Show when=totp fallback=move || view! {
            {move || match setup.get() {
                None => view! {
                    <p class="muted">"Proteja a conta com um código do seu aplicativo autenticador."</p>
                    <button class="btn primary" on:click=move |_| spawn_local(async move {
                        match api::post::<TotpSetup>("/auth/totp/setup", json!({})).await {
                            Ok(t) => setup.set(Some(t)),
                            Err(e) => s.fail(e),
                        }
                    })>"Ativar"</button>
                }.into_any(),
                Some(t) => view! {
                    <p>"Adicione esta chave no autenticador (ou abra o link no celular):"</p>
                    <code class="secret">{t.secret.clone()}</code>
                    <p><a href=t.uri.clone()>"Abrir no autenticador"</a></p>
                    <div class="row">
                        <input placeholder="Código de 6 dígitos" inputmode="numeric" maxlength="6"
                               prop:value=move || code.get() on:input=move |e| code.set(event_target_value(&e))/>
                        <button class="btn primary" on:click=move |_| s.send_then(
                            Method::POST, "/auth/totp/enable".into(), Some(json!({ "code": code.get_untracked() })),
                            move |_| { setup.set(None); s.toast("Verificação em duas etapas ativada.", false) })>
                            "Confirmar"
                        </button>
                    </div>
                }.into_any(),
            }}
        }>
            <p class="success">"Ativada."</p>
            <div class="row">
                <input type="password" placeholder="Sua senha" prop:value=move || password.get()
                       on:input=move |e| password.set(event_target_value(&e))/>
                <button class="btn" on:click=move |_| s.send_then(
                    Method::POST, "/auth/totp/disable".into(), Some(json!({ "password": password.get_untracked() })),
                    move |_| { password.set(String::new()); s.toast("Verificação desativada.", false) })>
                    "Desativar"
                </button>
            </div>
        </Show>

        <h4>"Aparelhos conectados"</h4>
        <ul class="sessions">
            {move || sessions.get().into_iter().map(|x| {
                let id = x.id;
                view! {
                    <li>
                        <span class="two">
                            <span>{x.device.chars().take(80).collect::<String>()}</span>
                            <small>{if x.current { "Este aparelho".to_owned() }
                                    else { format!("Último acesso: {}", util::stamp(x.last_seen)) }}</small>
                        </span>
                        {(!x.current).then(|| view! {
                            <IconButton name="x" title="Desconectar" class="danger" on_click=move |_| s.send_then(
                                Method::DELETE, format!("/auth/sessions/{id}"), None, move |_| load())/>
                        })}
                    </li>
                }
            }).collect_view()}
        </ul>

        <h4>"Zona de perigo"</h4>
        <button class="btn danger" on:click=move |_| s.prompt("Apagar conta",
            "Digite sua senha para apagar a conta. Não há como desfazer.", "", "Apagar conta", move |password| {
                s.send_then(Method::POST, "/me/delete".into(), Some(json!({ "password": password })),
                            move |_| s.session_expired())
            })>
            "Apagar minha conta"
        </button>
    }
}

#[component]
fn DeviceSelect(
    label: &'static str,
    devices: RwSignal<Vec<(String, String, String)>>,
    kind: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(into)] on_change: Callback<String>,
) -> impl IntoView {
    view! {
        <label>{label}
            <select on:change=move |e| on_change.run(event_target_value(&e))>
                <option value="">"Padrão do sistema"</option>
                {move || devices.get().into_iter().filter(|d| d.0 == kind).map(|(_, id, name)| {
                    let selected = value.get_untracked() == id;
                    view! { <option value=id selected=selected>{name}</option> }
                }).collect_view()}
            </select>
        </label>
    }
}

#[component]
fn VoiceTab() -> impl IntoView {
    let s = store();
    let u = voice::ui();
    let devices = RwSignal::new(Vec::<(String, String, String)>::new());
    let testing = RwSignal::new(false);
    let load = move || {
        spawn_local(async move {
            let list = voice::devices()
                .await
                .into_iter()
                .map(|(kind, id, name)| {
                    let kind = match kind {
                        MediaDeviceKind::Audioinput => "in",
                        MediaDeviceKind::Audiooutput => "out",
                        _ => "cam",
                    };
                    (kind.to_owned(), id, name)
                })
                .collect();
            let _ = devices.try_set(list);
        });
    };
    load();
    on_cleanup(move || voice::mic_test(false));
    let pref = move |f: fn(&crate::store::Prefs) -> String| Signal::derive(move || s.prefs.with(f));
    let flag = move |f: fn(&crate::store::Prefs) -> bool| Signal::derive(move || s.prefs.with(f));
    let mode = move || s.prefs.with(|p| p.input_mode.clone());
    let percent = |db: f64| ((db + 100.0) * 100.0 / 80.0).clamp(0.0, 100.0);

    view! {
        <h3>"Voz e vídeo"</h3>
        <DeviceSelect label="Microfone" devices=devices kind="in" value=pref(|p| p.input_device.clone())
            on_change=move |v| { s.set_prefs(|p| p.input_device = v); voice::restart_mic() }/>
        <DeviceSelect label="Saída de áudio" devices=devices kind="out" value=pref(|p| p.output_device.clone())
            on_change=move |v: String| { voice::set_output_device(&v); s.set_prefs(|p| p.output_device = v) }/>
        <DeviceSelect label="Câmera" devices=devices kind="cam" value=pref(|p| p.camera_device.clone())
            on_change=move |v| s.set_prefs(|p| p.camera_device = v)/>
        <label>{move || format!("Volume geral — {:.0}%", s.prefs.with(|p| p.output_volume) * 100.0)}
            <input type="range" min="0" max="200" value=(s.prefs.get_untracked().output_volume * 100.0).to_string()
                on:input=move |e| {
                    let v: f64 = event_target_value(&e).parse().unwrap_or(100.0);
                    s.set_prefs(|p| p.output_volume = v / 100.0);
                    voice::apply_volumes();
                }/>
        </label>

        <h4>"Modo de entrada"</h4>
        <label>"Como ativar o microfone"
            <select on:change=move |e| { s.set_prefs(|p| p.input_mode = event_target_value(&e)); voice::refresh_gate() }>
                {[("vad", "Atividade de voz"), ("ptt", "Apertar para falar"), ("open", "Sempre aberto")].map(|(v, l)| view! {
                    <option value=v selected=s.prefs.get_untracked().input_mode == v>{l}</option>
                }).collect_view()}
            </select>
        </label>
        <Show when=move || mode() == "vad">
            <label>{move || format!("Sensibilidade — {:.0} dB", s.prefs.with(|p| p.vad_threshold))}
                <input type="range" min="-90" max="-25" value=s.prefs.get_untracked().vad_threshold.to_string()
                    on:input=move |e| {
                        s.set_prefs(|p| p.vad_threshold = event_target_value(&e).parse().unwrap_or(-55.0));
                        voice::refresh_gate();
                    }/>
            </label>
            <div class="meter" title="Nível do microfone">
                <i style:width=move || format!("{}%", percent(u.level.get()))></i>
                <b style:left=move || format!("{}%", percent(s.prefs.with(|p| p.vad_threshold)))></b>
            </div>
        </Show>
        <Show when=move || mode() == "ptt">
            <p class="muted">"Tecla atual: " <b>{move || s.prefs.with(|p| p.ptt_key.clone())}</b>
               " — altere na aba Atalhos."</p>
        </Show>
        <Show when=move || u.channel.get().is_none()>
            <button class="btn" on:click=move |_| {
                let on = !testing.get_untracked();
                testing.set(on);
                voice::mic_test(on);
                // os nomes dos dispositivos só aparecem depois da permissão
                gloo_timers::callback::Timeout::new(1200, load).forget();
            }>{move || if testing.get() { "Parar teste" } else { "Testar microfone" }}</button>
        </Show>

        <h4>"Processamento"</h4>
        <Toggle label="Cancelamento de eco" value=flag(|p| p.echo_cancel)
            on_change=move |v| { s.set_prefs(|p| p.echo_cancel = v); voice::restart_mic() }/>
        <Toggle label="Redução de ruído" value=flag(|p| p.noise_suppression)
            on_change=move |v| { s.set_prefs(|p| p.noise_suppression = v); voice::restart_mic() }/>
        <Toggle label="Ganho automático" value=flag(|p| p.auto_gain)
            on_change=move |v| { s.set_prefs(|p| p.auto_gain = v); voice::restart_mic() }/>
    }
}

#[component]
fn AppearanceTab() -> impl IntoView {
    let s = store();
    view! {
        <h3>"Aparência"</h3>
        <div class="themes">
            {[("dark", "Escuro"), ("light", "Claro"), ("amoled", "Preto puro")].map(|(v, l)| view! {
                <button class=format!("theme-card {v}") class:sel=move || s.prefs.with(|p| p.theme == v)
                        on:click=move |_| s.set_prefs(|p| p.theme = v.into())>{l}</button>
            }).collect_view()}
        </div>
        <Toggle label="Modo compacto" hint="Mensagens mais juntas" value=Signal::derive(move || s.prefs.with(|p| p.compact))
                on_change=move |v| s.set_prefs(|p| p.compact = v)/>
        <label>{move || format!("Tamanho do texto — {}%", s.prefs.with(|p| p.font_scale))}
            <input type="range" min="80" max="140" step="5" value=s.prefs.get_untracked().font_scale.to_string()
                on:change=move |e| s.set_prefs(|p| p.font_scale = event_target_value(&e).parse().unwrap_or(100))/>
        </label>
    }
}

#[component]
fn NotificationsTab() -> impl IntoView {
    let s = store();
    view! {
        <h3>"Notificações"</h3>
        <Toggle label="Notificações do sistema" hint="Menções e mensagens diretas"
                value=Signal::derive(move || s.prefs.with(|p| p.notifications))
                on_change=move |v| { s.set_prefs(|p| p.notifications = v); if v { platform::request_notifications() } }/>
        <Toggle label="Som de mensagem" value=Signal::derive(move || s.prefs.with(|p| p.sounds))
                on_change=move |v| s.set_prefs(|p| p.sounds = v)/>
        <p class="muted">"Silencie um canal ou servidor pelo menu dele."</p>
    }
}

#[component]
fn KeyCapture(label: &'static str, #[prop(into)] value: Signal<String>, #[prop(into)] on_change: Callback<String>) -> impl IntoView {
    let capturing = RwSignal::new(false);
    view! {
        <div class="keyrow">
            <span>{label}</span>
            <button class="btn" class:primary=move || capturing.get()
                on:click=move |_| capturing.set(true)
                on:blur=move |_| capturing.set(false)
                on:keydown=move |e| {
                    if !capturing.get_untracked() { return }
                    e.prevent_default();
                    e.stop_propagation();
                    capturing.set(false);
                    if e.code() != "Escape" { on_change.run(e.code()) }
                }>
                {move || if capturing.get() { "Pressione uma tecla…".to_owned() }
                         else if value.get().is_empty() { "Nenhuma".to_owned() } else { value.get() }}
            </button>
            <IconButton name="x" title="Limpar" size=14 on_click=move |_| on_change.run(String::new())/>
        </div>
    }
}

/// No app de desktop as teclas também funcionam com a janela em segundo plano.
pub fn sync_global_keys(ptt: String, mute: String) {
    if platform::is_app() && !platform::is_android() {
        spawn_local(async move {
            if let Err(e) = platform::invoke("set_shortcuts", &[("ptt", ptt.into()), ("mute", mute.into())]).await {
                web_sys_log(&e);
            }
        });
    }
}

fn web_sys_log(e: &str) {
    leptos::logging::warn!("atalhos globais: {e}");
}

#[component]
fn KeysTab() -> impl IntoView {
    let s = store();
    let apply = move || {
        let p = s.prefs.get_untracked();
        sync_global_keys(if p.input_mode == "ptt" { p.ptt_key } else { String::new() }, p.mute_key);
    };
    on_cleanup(apply);
    let _ = Value::Null;
    let _ = Modal::UserSettings;
    view! {
        <h3>"Atalhos de teclado"</h3>
        <KeyCapture label="Apertar para falar" value=Signal::derive(move || s.prefs.with(|p| p.ptt_key.clone()))
            on_change=move |v| s.set_prefs(|p| p.ptt_key = v)/>
        <KeyCapture label="Silenciar microfone" value=Signal::derive(move || s.prefs.with(|p| p.mute_key.clone()))
            on_change=move |v| s.set_prefs(|p| p.mute_key = v)/>
        <table class="shortcuts">
            <tbody>
                {[
                    ("Ctrl + K", "Ir para qualquer canal ou conversa"),
                    ("Alt + ↑ / ↓", "Canal anterior / próximo"),
                    ("Ctrl + Shift + M", "Silenciar o microfone"),
                    ("Ctrl + Shift + D", "Ensurdecer"),
                    ("Esc", "Fechar janelas e marcar como lido"),
                    ("↑ no campo vazio", "Editar sua última mensagem"),
                    ("Enter / Shift + Enter", "Enviar / quebrar linha"),
                ].map(|(k, d)| view! { <tr><td><kbd>{k}</kbd></td><td>{d}</td></tr> }).collect_view()}
            </tbody>
        </table>
        <h4>"Formatação"</h4>
        <p class="muted">"**negrito**  *itálico*  __sublinhado__  ~~riscado~~  ||spoiler||  `código`  > citação"</p>
    }
}
