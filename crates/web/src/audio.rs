//! Sons de interface sintetizados (nenhum arquivo externo).

use std::cell::RefCell;

use web_sys::{AudioContext, OscillatorType};

#[derive(Clone, Copy)]
pub enum Sound {
    Join,
    Leave,
    Mute,
    Unmute,
    Message,
    StreamStart,
}

thread_local! {
    static CTX: RefCell<Option<AudioContext>> = const { RefCell::new(None) };
    static RING: RefCell<Option<gloo_timers::callback::Interval>> = const { RefCell::new(None) };
}

/// Um único contexto de áudio para a página (o mesmo usado nas chamadas).
pub fn context() -> Option<AudioContext> {
    CTX.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            *c = AudioContext::new().ok();
        }
        if let Some(ctx) = c.as_ref() {
            let _ = ctx.resume();
        }
        c.clone()
    })
}

fn tone(freq: f32, delay: f64, length: f64, volume: f32) {
    let Some(ctx) = context() else { return };
    let (Ok(osc), Ok(gain)) = (ctx.create_oscillator(), ctx.create_gain()) else { return };
    let t = ctx.current_time() + delay;
    osc.set_type(OscillatorType::Sine);
    osc.frequency().set_value(freq);
    let g = gain.gain();
    let _ = g.set_value_at_time(0.0001, t);
    let _ = g.exponential_ramp_to_value_at_time(volume, t + 0.012);
    let _ = g.exponential_ramp_to_value_at_time(0.0001, t + length);
    let _ = osc.connect_with_audio_node(&gain);
    let _ = gain.connect_with_audio_node(&ctx.destination());
    let _ = osc.start_with_when(t);
    let _ = osc.stop_with_when(t + length + 0.02);
}

pub fn play(sound: Sound) {
    let notes: &[(f32, f64)] = match sound {
        Sound::Join => &[(523.25, 0.0), (783.99, 0.09)],
        Sound::Leave => &[(783.99, 0.0), (523.25, 0.09)],
        Sound::Mute => &[(392.0, 0.0), (293.66, 0.06)],
        Sound::Unmute => &[(293.66, 0.0), (392.0, 0.06)],
        Sound::Message => &[(880.0, 0.0), (1174.66, 0.07)],
        Sound::StreamStart => &[(587.33, 0.0), (739.99, 0.07), (987.77, 0.14)],
    };
    for &(f, d) in notes {
        tone(f, d, 0.16, 0.12);
    }
}

pub fn start_ringing() {
    let ring = || {
        for (i, f) in [659.25, 830.61, 987.77, 830.61].into_iter().enumerate() {
            tone(f, i as f64 * 0.16, 0.22, 0.14);
        }
    };
    ring();
    RING.with(|r| *r.borrow_mut() = Some(gloo_timers::callback::Interval::new(2000, ring)));
}

pub fn stop_ringing() {
    RING.with(|r| r.borrow_mut().take());
}
