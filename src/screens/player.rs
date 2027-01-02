use freya::prelude::*;

use crate::{
    app::{Route, open},
    engine::Engine,
    fmt, icons,
    player::{Command, Sleep},
    ui::*,
};

const SLEEP_MINUTES: [u64; 6] = [5, 15, 30, 45, 60, 90];
/// Below this height the picture goes beside the rest.
const LOW: f32 = 420.;

#[derive(PartialEq)]
pub struct PlayerScreen;

impl Component for PlayerScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let mut timing = use_state(|| false);
        let mut area = use_state(|| (0f32, 0f32));
        let mut space = use_state(|| (0f32, 0f32));
        let player = use_consume::<Playing>().0;
        let player = player.read();
        let Some(now) = &player.now else {
            return rect()
                .expanded()
                .child(header("Playing", true, vec![]))
                .child(empty("Nothing is playing."));
        };
        let (episode, podcast) = (now.episode, now.podcast);
        let (width, height) = area();
        let beside = height < LOW && width > height;

        let toggler = engine.clone();
        let side = space().0.min(space().1).floor();
        let picture = rect()
            .key("picture")
            .center()
            .on_sized(move |e: Event<SizedEventData>| {
                space.set_if_modified((e.area.width(), e.area.height()));
            })
            .maybe(side > 0., |el| {
                el.child(
                    rect()
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| toggler.player().send(Command::Toggle))
                        .child(cover(&engine, now.cover.as_deref(), side)),
                )
            });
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
                            .max_lines(if beside { 2 } else { 3 })
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(now.title.clone()),
                    ),
            )
            .child(
                rect()
                    .padding((4., 12.))
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| open(Route::Podcast { id: podcast.0 }))
                    .child(line(player.subtitle(), 15., colors.dim)),
            )
            .map(player.error.clone(), |el, error| {
                el.child(
                    label()
                        .width(Size::fill())
                        .font_size(13.)
                        .color(colors.error)
                        .text_align(TextAlign::Center)
                        .max_lines(2)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(error),
                )
            });
        let controls = rect()
            .horizontal()
            .width(Size::fill())
            .max_width(Size::px(360.))
            .main_align(Alignment::SpaceBetween)
            .cross_align(Alignment::center())
            .child(speed_button(&engine, &player))
            .child(SkipButton {
                back: true,
                size: 52.,
            })
            .child(play_button(&engine, &player, 68.))
            .child(SkipButton {
                back: false,
                size: 52.,
            })
            .child(command_button(&engine, icons::next(), 52., || {
                Command::Next
            }));
        let rest = rect()
            .key("rest")
            .cross_align(Alignment::center())
            .spacing(if beside { 10. } else { 18. })
            .child(title)
            .child(SeekBar)
            .child(controls);
        let body = rect()
            .width(Size::fill())
            .height(Size::flex(1.))
            .content(Content::flex())
            .padding((4., 20., if beside { 8. } else { 24. }, 20.))
            .spacing(20.)
            .on_sized(move |e: Event<SizedEventData>| {
                area.set_if_modified((e.area.width(), e.area.height()));
            });
        let body = if beside {
            body.horizontal()
                .cross_align(Alignment::center())
                .child(picture.width(Size::flex(1.)).height(Size::fill()))
                .child(rest.width(Size::flex(1.6)))
        } else {
            body.child(picture.width(Size::fill()).height(Size::flex(1.)))
                .child(rest.width(Size::fill()))
        };
        let can_mark = loaded(engine.episode(episode)).is_some_and(|view| view.can_mark_ads());
        let mut buttons = vec![];
        if can_mark {
            let marker = icon_button(icons::ads(), colors.text, move || {
                open(Route::Ads { id: episode.0 })
            });
            buttons.push(marker.into_element());
        }
        let timer = icon_button(
            icons::clock(),
            if player.sleep.is_some() {
                accent()
            } else {
                colors.text
            },
            move || timing.set(true),
        );

        buttons.push(timer.into_element());

        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Playing", true, buttons))
            .child(body)
            .child(
                Popup::new()
                    .width(Size::px(320.))
                    .background(colors.surface)
                    .color(colors.text)
                    .on_close_request(move |_| timing.set(false))
                    .maybe(timing(), |popup| {
                        let (title, options) = sleep_timer(&engine, player.sleep, timing);
                        popup
                            .child(PopupTitle::new(title))
                            .child(PopupContent::new().child(options))
                    }),
            )
    }
}

fn sleep_timer(engine: &Engine, sleep: Option<Sleep>, mut timing: State<bool>) -> (String, Rect) {
    let mut options = vec!["Off".to_owned(), "End of episode".to_owned()];
    options.extend(SLEEP_MINUTES.map(|minutes| format!("{minutes} min")));
    let (picked, title) = match sleep {
        None => (Some(0), "Sleep timer".into()),
        Some(Sleep::EpisodeEnd) => (Some(1), "Stops after this episode".into()),
        Some(Sleep::After(ms)) => (None, format!("Stops in {}", fmt::clock(ms))),
    };
    let engine = engine.clone();
    let options = chips(&options, picked, move |i: usize| {
        engine.player().send(Command::Sleep(match i {
            0 => None,
            1 => Some(Sleep::EpisodeEnd),
            i => Some(Sleep::After(SLEEP_MINUTES[i - 2] * 60_000)),
        }));
        timing.set(false);
    });
    (title, options)
}
