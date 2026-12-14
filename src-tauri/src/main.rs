// Release builds use the GUI subsystem (no console window); debug keeps the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    std::process::exit(fluentos_lib::entry());
}
