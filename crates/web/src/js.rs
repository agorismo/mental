//! Pontes para APIs do navegador que o `web-sys` não cobre (ou só como instáveis).

use js_sys::{Array, Function, Object, Promise, Reflect};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

pub fn window() -> web_sys::Window {
    web_sys::window().expect("sem window")
}

pub fn document() -> web_sys::Document {
    window().document().expect("sem document")
}

pub fn get(target: &JsValue, key: &str) -> JsValue {
    if target.is_undefined() || target.is_null() {
        return JsValue::UNDEFINED;
    }
    Reflect::get(target, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

/// `get` encadeado: `path(v, "a.b.c")`.
pub fn path(target: &JsValue, p: &str) -> JsValue {
    p.split('.').fold(target.clone(), |v, k| get(&v, k))
}

pub fn set(target: &JsValue, key: &str, value: impl Into<JsValue>) {
    let _ = Reflect::set(target, &JsValue::from_str(key), &value.into());
}

pub fn object(pairs: &[(&str, JsValue)]) -> JsValue {
    let o = Object::new();
    for (k, v) in pairs {
        set(&o, k, v.clone());
    }
    o.into()
}

pub fn has(target: &JsValue, key: &str) -> bool {
    !get(target, key).is_undefined()
}

/// Chama `target[method](...args)`.
pub fn call(target: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let f: Function = get(target, method).dyn_into()?;
    let list = Array::new();
    for a in args {
        list.push(a);
    }
    f.apply(target, &list)
}

/// Chama um método sem esperar o resultado; se ele devolver uma Promise,
/// engole uma eventual rejeição (ex.: `play()` interrompido ao remover o elemento).
pub fn fire(target: &JsValue, method: &str, args: &[JsValue]) {
    if let Ok(v) = call(target, method, args)
        && v.is_instance_of::<Promise>()
    {
        let noop = Closure::once_into_js(|_: JsValue| {});
        let _ = call(&v, "catch", &[noop]);
    }
}

/// Chama um método que devolve Promise e espera o resultado.
pub async fn call_async(target: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let v = call(target, method, args)?;
    JsFuture::from(Promise::resolve(&v)).await
}

pub fn error_name(e: &JsValue) -> String {
    get(e, "name").as_string().unwrap_or_default()
}

pub fn error_text(e: &JsValue) -> String {
    get(e, "message").as_string().or_else(|| e.as_string()).unwrap_or_else(|| format!("{e:?}"))
}

/// Registra um ouvinte que vive enquanto a página viver.
pub fn listen<E: wasm_bindgen::convert::FromWasmAbi + 'static>(
    target: &web_sys::EventTarget,
    event: &str,
    f: impl FnMut(E) + 'static,
) {
    let c = Closure::<dyn FnMut(E)>::new(f);
    let _ = target.add_event_listener_with_callback(event, c.as_ref().unchecked_ref());
    c.forget();
}

pub fn now() -> f64 {
    js_sys::Date::now()
}
