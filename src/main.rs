#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use freya::prelude::{LaunchConfig, WindowConfig, launch};

fn main() {
    env_logger::init();
    let engine = audiphony::start_engine();
    let shown = engine.clone();
    launch(
        LaunchConfig::new().with_window(
            WindowConfig::new(move || audiphony::app(shown.clone()))
                .with_title("Audiphony")
                .with_app_id("dev.audiphony.app")
                .with_icon_bytes(include_bytes!("../packaging/icons/256.png"))
                .with_size(1000., 720.)
                .with_min_size(340., 480.),
        ),
    );
    if let Ok(engine) = engine {
        engine.shutdown();
    }
}
