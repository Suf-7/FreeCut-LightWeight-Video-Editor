#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code)]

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

fn main() {
    ff::own_children();
    ff::locate();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = cli::run(&args) {
        std::process::exit(code);
    }
}

#[cfg(test)]
mod tests;
