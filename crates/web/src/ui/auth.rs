use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::api::AuthResponse;
use serde_json::json;

use crate::store::{Session, store};
use crate::{api, gateway, platform};

#[component]
pub fn AuthScreen() -> impl IntoView {
    let s = store();
    let register = RwSignal::new(false);
    let username = RwSignal::new(String::new());
    let display = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let totp = RwSignal::new(String::new());
    let need_totp = RwSignal::new(false);
    let server = RwSignal::new(api::base());
    let show_server = RwSignal::new(platform::is_app());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(String::new());

    let submit = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        if busy.get_untracked() {
            return;
        }
        if show_server.get_untracked() {
            api::set_base(&server.get_untracked());
        }
        busy.set(true);
        error.set(String::new());
        let is_register = register.get_untracked();
        let (path, body) = if is_register {
            (
                "/auth/register",
                json!({
                    "username": username.get_untracked(),
                    "display_name": display.get_untracked(),
                    "password": password.get_untracked(),
                }),
            )
        } else {
            (
                "/auth/login",
                json!({
                    "username": username.get_untracked(),
                    "password": password.get_untracked(),
                    "totp": totp.get_untracked(),
                }),
            )
        };
        spawn_local(async move {
            match api::post::<AuthResponse>(path, body).await {
                Ok(r) => {
                    api::set_token(Some(&r.token));
                    s.session.set(Session::Connecting);
                    platform::request_notifications();
                    gateway::start(s);
                }
                Err(e) if e.code == "totp_required" => need_totp.set(true),
                Err(e) => error.set(e.message),
            }
            busy.set(false);
        });
    };

    view! {
        <div class="auth">
            <form class="auth-card" on:submit=submit>
                <img src="/logo.svg" alt="" class="auth-logo"/>
                <h1>"Mental"</h1>
                <p class="muted">
                    {move || if register.get() { "Crie sua conta" } else { "Que bom te ver de novo" }}
                </p>
                <Show when=move || show_server.get()>
                    <label>"Servidor"
                        <input type="url" placeholder="http://192.168.0.10:7700" prop:value=move || server.get()
                               on:input=move |e| server.set(event_target_value(&e))/>
                    </label>
                </Show>
                <label>"Usuário"
                    <input autocomplete="username" autocapitalize="none" spellcheck="false" required
                           prop:value=move || username.get() on:input=move |e| username.set(event_target_value(&e))/>
                </label>
                <Show when=move || register.get()>
                    <label>"Nome de exibição (opcional)"
                        <input prop:value=move || display.get() on:input=move |e| display.set(event_target_value(&e))/>
                    </label>
                </Show>
                <label>"Senha"
                    <input type="password" required minlength="8"
                           autocomplete=move || if register.get() { "new-password" } else { "current-password" }
                           prop:value=move || password.get() on:input=move |e| password.set(event_target_value(&e))/>
                </label>
                <Show when=move || need_totp.get() && !register.get()>
                    <label>"Código de verificação (6 dígitos)"
                        <input inputmode="numeric" autocomplete="one-time-code" maxlength="6"
                               prop:value=move || totp.get() on:input=move |e| totp.set(event_target_value(&e))/>
                    </label>
                </Show>
                <div class="form-error" role="alert">{move || error.get()}</div>
                <button class="btn primary wide" type="submit" disabled=move || busy.get()>
                    {move || match (busy.get(), register.get()) {
                        (true, _) => "Aguarde…",
                        (_, true) => "Criar conta",
                        _ => "Entrar",
                    }}
                </button>
                <button type="button" class="link" on:click=move |_| { register.update(|r| *r = !*r); error.set(String::new()) }>
                    {move || if register.get() { "Já tenho uma conta" } else { "Criar uma conta" }}
                </button>
                <Show when=move || !show_server.get()>
                    <button type="button" class="link subtle" on:click=move |_| show_server.set(true)>
                        "Usar outro servidor"
                    </button>
                </Show>
            </form>
        </div>
    }
}
