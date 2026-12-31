#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod single_instance;
mod ui;
#[cfg(any(windows, test))]
mod updates;

use eframe::egui;
use iracing_shot_planner::storage;
use std::path::PathBuf;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let mut demo = !cfg!(windows);
    let mut root = storage::data_dir();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--demo") => demo = true,
            Some("--data-dir") => match args.next() {
                Some(path) => root = PathBuf::from(path),
                None => {
                    eprintln!("--data-dir needs a path");
                    std::process::exit(2);
                }
            },
            Some("--help" | "-h") => {
                println!(
                    "iRacing Shot Planner\n\nUsage: iracing-shot-planner [--demo] [--data-dir PATH]"
                );
                return Ok(());
            }
            _ => {
                eprintln!("Unrecognized argument: {}", arg.to_string_lossy());
                std::process::exit(2);
            }
        }
    }
    #[cfg(windows)]
    let instance = match single_instance::Instance::claim(&root) {
        Ok(Some(instance)) => instance,
        Ok(None) => return Ok(()),
        Err(error) => {
            single_instance::show_startup_error(&error);
            return Err(eframe::Error::AppCreation(Box::new(error)));
        }
    };
    #[cfg(windows)]
    let instance = &instance;
    let settings = storage::load_settings(&root.join("settings.json"));
    let (settings, notice) = match settings {
        Ok(settings) => (settings, None),
        Err(storage::StorageError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            (Default::default(), None)
        }
        Err(error) => (
            Default::default(),
            Some(format!("Could not load settings: {error}")),
        ),
    };
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/shot-planner.png"))
        .expect("the embedded window icon must be a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_inner_size(settings.window_size)
            .with_min_inner_size([570.0, 460.0])
            .with_window_level(if settings.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }),
        ..Default::default()
    };
    eframe::run_native(
        "iRacing Shot Planner",
        options,
        Box::new(move |context| {
            let planner = ui::Planner::new(context, root, settings, demo, notice)?;
            #[cfg(windows)]
            instance
                .register_window(context)
                .inspect_err(single_instance::show_startup_error)?;
            Ok(Box::new(planner))
        }),
    )
}
