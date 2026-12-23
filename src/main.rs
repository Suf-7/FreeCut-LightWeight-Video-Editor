#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod cli;
mod decode;
mod edit;
mod engine;
mod export;
mod ff;
mod media;
mod model;
mod render;
mod store;
mod text;
mod ui;

fn main() {
    ff::own_children();
    ff::locate();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = cli::run(&args) {
        std::process::exit(code);
    }
    ff::mark_running();
    if let Err(e) = ui::run(args.first().map(Into::into)) {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("FreeCut could not start")
            .set_description(format!("{e}\n\nUpdating your graphics driver usually fixes this."))
            .show();
    }
}

#[cfg(test)]
mod tests;
