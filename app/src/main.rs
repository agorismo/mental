// No Windows, não abrir um console junto da janela em modo release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    mental_app_lib::run();
}
