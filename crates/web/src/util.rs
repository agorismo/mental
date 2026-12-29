use js_sys::Date;
use mental_protocol::{Millis, id_timestamp};
use wasm_bindgen::JsValue;

fn date(ms: Millis) -> Date {
    Date::new(&JsValue::from_f64(ms as f64))
}

pub fn time_of(ms: Millis) -> String {
    let d = date(ms);
    format!("{:02}:{:02}", d.get_hours(), d.get_minutes())
}

fn day_key(d: &Date) -> (u32, u32, u32) {
    (d.get_full_year(), d.get_month(), d.get_date())
}

pub fn same_day(a: Millis, b: Millis) -> bool {
    day_key(&date(a)) == day_key(&date(b))
}

pub fn day_label(ms: Millis) -> String {
    const MONTHS: [&str; 12] = [
        "janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro",
        "novembro", "dezembro",
    ];
    let d = date(ms);
    let now = Date::now() as i64;
    if same_day(ms, now) {
        "Hoje".into()
    } else if same_day(ms, now - 86_400_000) {
        "Ontem".into()
    } else {
        format!("{} de {} de {}", d.get_date(), MONTHS[d.get_month() as usize], d.get_full_year())
    }
}

/// "Hoje às 14:03", "Ontem às 09:00" ou "02/03/2026 18:20".
pub fn stamp(ms: Millis) -> String {
    let d = date(ms);
    let now = Date::now() as i64;
    if same_day(ms, now) {
        format!("Hoje às {}", time_of(ms))
    } else if same_day(ms, now - 86_400_000) {
        format!("Ontem às {}", time_of(ms))
    } else {
        format!("{:02}/{:02}/{} {}", d.get_date(), d.get_month() + 1, d.get_full_year(), time_of(ms))
    }
}

pub fn id_date(id: i64) -> String {
    day_label(id_timestamp(id))
}

pub fn size_label(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{:.1} MB", b as f64 / 1_048_576.0),
    }
}

/// Iniciais para o ícone de quem não tem imagem.
pub fn initials(name: &str) -> String {
    name.split_whitespace().take(2).filter_map(|w| w.chars().next()).collect::<String>().to_uppercase()
}

/// Cor estável derivada do id, para avatares sem imagem.
pub fn color_for(id: i64) -> String {
    let hue = ((id as u64).wrapping_mul(2_654_435_761) >> 8) % 360;
    format!("hsl({hue} 55% 48%)")
}
