mod api;
mod audio;
mod emoji;
mod gateway;
mod js;
mod markdown;
mod platform;
mod store;
mod ui;
mod util;
mod voice;

fn main() {
    console_error_panic_hook::set_once();
    platform::install_global_handlers();
    leptos::mount::mount_to_body(ui::app::App);
}
