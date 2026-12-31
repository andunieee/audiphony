use freya::prelude::*;

use super::chapters::Chapters;
use crate::{
    app::{Route, open},
    engine::Engine,
    fmt, icons,
    player::{Command, Sleep},
    ui::*,
};

const SLEEP_MINUTES: [u64; 6] = [5, 15, 30, 45, 60, 90];

#[derive(PartialEq)]
pub struct PlayerScreen;

impl Component for PlayerScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let player = use_consume::<Playing>().0;
        let player = player.read();
        let Some(now) = &player.now else {
            return rect()
                .expanded()
                .child(header("Player", true, vec![]))
                .child(empty("Nothing is playing."));
        };
        let (episode, podcast) = (now.episode, now.podcast);
        let own = loaded(engine.library().podcast(podcast)).is_some_and(|p| p.speed.is_some());
        let speed = player.speed;
        let presets = engine.library().settings().speed_presets;
        let names: Vec<_> = presets.iter().map(|speed| fmt::speed(*speed)).collect();
        let picked = presets.iter().position(|preset| *preset == speed);
        let (pick, step, switch) = (engine.clone(), engine.clone(), engine.clone());

        let title = rect()
            .width(Size::fill())
            .cross_align(Alignment::center())
            .spacing(6.)
            .child(
                rect()
                    .width(Size::fill())
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| open(Route::Episode { id: episode.0 }))
                    .child(
                        label()
                            .width(Size::fill())
                            .font_size(19.)
                            .font_weight(FontWeight::BOLD)
                            .text_align(TextAlign::Center)
                            .max_lines(3)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(now.title.clone()),
                    ),
            )
            .child(
                rect()
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| open(Route::Podcast { id: podcast.0 }))
                    .child(line(player.subtitle(), 15., colors.dim)),
            )
            .map(player.error.clone(), |el, error| {
                el.child(label().font_size(14.).color(colors.error).text(error))
            });
        let controls = rect()
            .horizontal()
            .cross_align(Alignment::center())
            .spacing(14.)
            .child(command_button(&engine, icons::stop(), 44., || {
                Command::Stop
            }))
            .child(SkipButton {
                back: true,
                size: 52.,
            })
            .child(play_button(&engine, &player, 68.))
            .child(SkipButton {
                back: false,
                size: 52.,
            })
            .child(command_button(&engine, icons::next(), 44., || {
                Command::Next
            }));
        let speeds = rect()
            .width(Size::fill())
            .max_width(Size::px(420.))
            .cross_align(Alignment::center())
            .spacing(14.)
            .child(speed_stepper(speed, move |speed| {
                step.change(|library| library.change_speed(podcast, speed))
            }))
            .child(chips(&names, picked, move |i: usize| {
                switch.change(|library| library.change_speed(podcast, presets[i]))
            }))
            .child(segmented(
                &["All podcasts", "This podcast"],
                usize::from(own),
                move |i| {
                    pick.change(|library| {
                        library.set_podcast_speed(podcast, (i == 1).then_some(speed))
                    })
                },
            ));

        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Player", true, vec![]))
            .child(
                rect().width(Size::fill()).height(Size::flex(1.)).child(
                    ScrollView::new().child(
                        rect()
                            .width(Size::fill())
                            .padding((8., 20., 24., 20.))
                            .spacing(24.)
                            .cross_align(Alignment::center())
                            .child(cover(&engine, now.cover.as_deref(), 240.))
                            .child(title)
                            .child(SeekBar)
                            .child(controls)
                            .child(speeds)
                            .child(sleep_timer(&engine, player.sleep))
                            .child(Chapters { episode }),
                    ),
                ),
            )
    }
}

fn sleep_timer(engine: &Engine, sleep: Option<Sleep>) -> Rect {
    let mut options = vec!["Off".to_owned(), "End of episode".to_owned()];
    options.extend(SLEEP_MINUTES.map(|minutes| format!("{minutes} min")));
    let (picked, title) = match sleep {
        None => (Some(0), "Sleep timer".into()),
        Some(Sleep::EpisodeEnd) => (Some(1), "Stops after this episode".into()),
        Some(Sleep::After(ms)) => (None, format!("Stops in {}", fmt::clock(ms))),
    };
    let engine = engine.clone();
    rect()
        .width(Size::fill())
        .max_width(Size::px(420.))
        .spacing(12.)
        .child(line(title, 15., colors().text))
        .child(chips(&options, picked, move |i: usize| {
            engine.player().send(Command::Sleep(match i {
                0 => None,
                1 => Some(Sleep::EpisodeEnd),
                i => Some(Sleep::After(SLEEP_MINUTES[i - 2] * 60_000)),
            }))
        }))
}
