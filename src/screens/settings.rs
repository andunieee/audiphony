use freya::prelude::*;

use crate::{
    app::{Route, open},
    engine::Engine,
    fmt, icons,
    state::{Accent, Settings},
    system,
    ui::*,
};

const ENDINGS: [(u16, &str); 5] = [
    (0, "Off"),
    (15, "15 s"),
    (30, "30 s"),
    (60, "1 min"),
    (120, "2 min"),
];

#[derive(PartialEq)]
pub struct SettingsScreen;

impl Component for SettingsScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let settings = engine.library().settings();
        let ending = ENDINGS
            .iter()
            .position(|(secs, _)| *secs == settings.played_left_secs);
        let mut content = vec![
            setting(
                "Playback speed",
                "For podcasts without a speed of their own",
                speed_stepper(settings.speed, set(&engine, |s, speed| s.speed = speed)),
            )
            .into_element(),
            SpeedPresets.into_element(),
            setting(
                "Skip back",
                "",
                skip_stepper(
                    settings.back_secs,
                    set(&engine, |s, secs| s.back_secs = secs),
                ),
            )
            .into_element(),
            setting(
                "Skip forward",
                "",
                skip_stepper(
                    settings.forward_secs,
                    set(&engine, |s, secs| s.forward_secs = secs),
                ),
            )
            .into_element(),
            setting(
                "Rewind when resuming",
                "3 to 20 seconds, the longer it was paused",
                toggle(settings.rewind, set(&engine, |s, on| s.rewind = on)),
            )
            .into_element(),
            choice(
                "Count as played",
                "When you leave an episode this close to its end",
                &ENDINGS.map(|(_, name)| name),
                ending,
                set(&engine, |s, i: usize| s.played_left_secs = ENDINGS[i].0),
            )
            .into_element(),
            setting(
                "Play without downloading",
                "Streams what is not downloaded, except YouTube",
                toggle(settings.stream, set(&engine, |s, on| s.stream = on)),
            )
            .into_element(),
            setting(
                "Delete downloads once played",
                if settings.favorite_episodes {
                    "Favorites are kept"
                } else {
                    ""
                },
                toggle(
                    settings.delete_played,
                    set(&engine, |s, on| s.delete_played = on),
                ),
            )
            .into_element(),
            setting(
                "Remove from the queue once played",
                "Or else episodes stay in it, marked as played",
                toggle(
                    settings.unqueue_played,
                    set(&engine, |s, on| s.unqueue_played = on),
                ),
            )
            .into_element(),
            setting(
                "Favorite episodes",
                "Shows a star on each episode to mark it with",
                toggle(
                    settings.favorite_episodes,
                    set(&engine, |s, on| s.favorite_episodes = on),
                ),
            )
            .into_element(),
        ];
        content.push(colors_choice(&engine, settings.accent).into_element());
        content.push(
            setting(
                "Swiping episodes",
                "What it does to the left and to the right in each list",
                text_button("Change", false, || open(Route::Swipes)),
            )
            .into_element(),
        );
        content.push(
            setting(
                "Log",
                "Checks for new episodes and downloads, with what went wrong",
                text_button("Open", false, || open(Route::Log)),
            )
            .into_element(),
        );
        #[cfg(target_os = "android")]
        content.push(
            setting(
                "Notify of new episodes",
                "Checked about every hour",
                toggle(settings.notify, {
                    let set = set(&engine, |s: &mut Settings, on| s.notify = on);
                    move |on| {
                        set(on);
                        if on {
                            crate::android::call_activity(jni::jni_str!("askToNotify"));
                        }
                    }
                }),
            )
            .into_element(),
        );
        content.push(subscriptions(&engine).into_element());
        content.push(antennapod(&engine).into_element());
        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Settings", !use_wide(), vec![]))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(page(content)),
            )
    }
}

#[derive(PartialEq)]
struct SpeedPresets;

impl Component for SpeedPresets {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let speed = use_state(|| 175);
        let presets = engine.library().settings().speed_presets;
        let names: Vec<_> = presets.iter().map(|speed| fmt::speed(*speed)).collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let adder = engine.clone();
        choice(
            "Speed presets",
            "To switch between while playing. Press one to remove it",
            &names,
            None,
            move |i: usize| engine.change(|library| library.remove_speed_preset(presets[i])),
        )
        .child(
            rect()
                .horizontal()
                .cross_align(Alignment::center())
                .spacing(12.)
                .child(speed_stepper(speed(), move |to| speed.clone().set(to)))
                .child(text_button("Add", false, move || {
                    adder.change(|library| library.add_speed_preset(speed()))
                })),
        )
    }
}

fn colors_choice(engine: &Engine, picked: Accent) -> Rect {
    let pick = set(engine, |s, accent| s.accent = accent);
    let detail = if cfg!(target_os = "android") {
        "The icon on the home screen changes too, once you leave the app"
    } else {
        ""
    };
    let swatches = ACCENTS.into_iter().map(|(accent, name, color)| {
        let pick = pick.clone();
        rect()
            .key(name)
            .width(Size::px(38.))
            .height(Size::px(38.))
            .corner_radius(19.)
            .center()
            .background(color)
            .a11y_alt(name)
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| pick(accent))
            .maybe(accent == picked, |el| {
                el.child(icon(icons::check(), 22., Color::WHITE))
            })
            .into_element()
    });
    choice("Color", detail, &[], None, |_: usize| {}).child(wrapped(swatches.collect()))
}

fn set<T: 'static>(
    engine: &Engine,
    set: fn(&mut Settings, T),
) -> impl Fn(T) + Clone + 'static + use<T> {
    let engine = engine.clone();
    move |value| engine.change(|library| library.change_settings(|s| set(s, value)))
}

fn subscriptions(engine: &Engine) -> Rect {
    let (importer, exporter) = (engine.clone(), engine.clone());
    let import = move || {
        let engine = importer.clone();
        spawn(async move {
            match system::pick_text().await {
                Some(Ok(text)) => engine.import(&text),
                Some(Err(e)) => engine.notice(format!("{e:#}"), true),
                None => {}
            }
        });
    };
    let export = move || {
        let engine = exporter.clone();
        spawn(async move {
            let done = match engine.export() {
                Ok(text) => system::save_text("audiphony.opml", text).await,
                Err(e) => Some(Err(e)),
            };
            match done {
                Some(Ok(())) => engine.notice("Subscriptions exported", false),
                Some(Err(e)) => engine.notice(format!("{e:#}"), true),
                None => {}
            }
        });
    };
    let colors = colors();
    rect()
        .width(Size::fill())
        .padding(16.)
        .spacing(12.)
        .corner_radius(16.)
        .background(colors.surface)
        .child(line("Subscriptions", 15., colors.text))
        .child(
            label()
                .font_size(13.)
                .color(colors.dim)
                .text("As an OPML file, which other podcast apps read and write"),
        )
        .child(
            rect()
                .horizontal()
                .spacing(10.)
                .child(text_button("Import", false, import))
                .child(text_button("Export", false, export)),
        )
}

fn antennapod(engine: &Engine) -> Rect {
    let engine = engine.clone();
    setting(
        "AntennaPod",
        "Brings podcasts, progress, queue and favorites from a database it exported",
        text_button("Import", false, move || {
            let engine = engine.clone();
            spawn(async move {
                match system::pick_copy().await {
                    Some(Ok((path, is_copy))) => engine.import_antennapod(path, is_copy),
                    Some(Err(e)) => engine.notice(format!("{e:#}"), true),
                    None => {}
                }
            });
        }),
    )
}
