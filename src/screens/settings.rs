use freya::prelude::*;

use crate::ui::*;

#[derive(PartialEq)]
pub struct SettingsScreen;

impl Component for SettingsScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let speed = loaded(engine.library().speed());
        rect()
            .expanded()
            .child(header("Settings", !use_wide(), vec![]))
            .child(page(vec![
                setting(
                    "Playback speed",
                    "For podcasts without a speed of their own",
                    speed_stepper(speed, move |speed| {
                        engine.change(|library| library.set_speed(speed))
                    }),
                )
                .into_element(),
            ]))
    }
}
