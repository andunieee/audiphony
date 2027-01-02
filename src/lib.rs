mod ads;
#[cfg(target_os = "android")]
mod android;
pub mod antennapod;
mod app;
#[cfg(any(test, target_os = "android"))]
mod car;
mod downloads;
mod engine;
mod feed;
mod fmt;
mod icons;
mod insets;
mod library;
mod player;
mod previews;
mod screens;
#[cfg(test)]
mod shots;
mod state;
mod store;
mod system;
mod ui;
mod user_agent;

pub use app::{app, start_engine};
pub use engine::Engine;

const USER_AGENT: &str = "Audiphony/0.1";

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(droid_app: winit::platform::android::activity::AndroidApp) {
    use freya::{
        android::AndroidPlugin,
        prelude::{LaunchConfig, WindowConfig, launch},
    };
    use winit::{event_loop::EventLoop, platform::android::EventLoopBuilderExtAndroid};

    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    android::install_app(droid_app.clone());

    let mut event_loop_builder = EventLoop::builder();
    event_loop_builder.with_android_app(droid_app.clone());
    let event_loop = match event_loop_builder.build() {
        Ok(event_loop) => event_loop,
        Err(err) => {
            log::error!("Failed to build event loop: {err}");
            return;
        }
    };

    let engine = start_engine();
    launch(
        LaunchConfig::new()
            .with_plugin(AndroidPlugin::new(droid_app))
            .with_window(WindowConfig::new(move || app(engine.clone())))
            .with_event_loop(event_loop)
            .with_task(|handle| async move {
                android::install_handle(handle);
            }),
    )
}
