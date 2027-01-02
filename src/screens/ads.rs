use freya::prelude::*;

use super::chapters::play_from;
use crate::{
    ads::{Ads, Edge, Segment},
    engine::Engine,
    fmt, icons,
    library::EpisodeView,
    player::Command,
    store::EpisodeId,
    ui::*,
};

const STEP_MS: i64 = 1000;

/// Where the ads of a downloaded episode are marked and sent from.
#[derive(PartialEq)]
pub struct AdsScreen {
    pub id: u64,
}

impl Component for AdsScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let player = use_consume::<Playing>().0;
        let id = engine.current_episode(EpisodeId(self.id));
        let screen = rect()
            .expanded()
            .content(Content::flex())
            .child(header("Ads", true, vec![]));
        let view = loaded(engine.episode(id)).filter(EpisodeView::can_mark_ads);
        let Some(view) = view else {
            return screen.child(empty(
                "Ads can only be marked in downloaded episodes of RSS and nostr podcasts.",
            ));
        };
        let ads = loaded(engine.library().ads(id));
        let player = player.read();
        let is_on = player.from_file && player.now.as_ref().is_some_and(|now| now.episode == id);

        let mut content = vec![
            label()
                .font_size(17.)
                .font_weight(FontWeight::BOLD)
                .max_lines(2)
                .text_overflow(TextOverflow::Ellipsis)
                .text(view.episode.title.clone())
                .into_element(),
        ];
        if is_on {
            let controls = rect()
                .horizontal()
                .width(Size::fill())
                .main_align(Alignment::center())
                .cross_align(Alignment::center())
                .spacing(24.)
                .child(SkipButton {
                    back: true,
                    size: 52.,
                })
                .child(play_button(&engine, &player, 60.))
                .child(SkipButton {
                    back: false,
                    size: 52.,
                });
            content.push(SeekBar.into_element());
            content.push(controls.into_element());
            content.push(marker(&engine, id, &ads).into_element());
        } else {
            let engine = engine.clone();
            content.push(
                wrapped(vec![
                    text_button("Play to mark ads", true, move || {
                        engine.player().send(Command::Play(id))
                    })
                    .into_element(),
                ])
                .into_element(),
            );
        }
        content.extend(ads.segments.iter().enumerate().map(|(i, segment)| {
            card(&engine, &view, i, *segment)
                .key(("ad", i))
                .into_element()
        }));
        if !ads.segments.is_empty() {
            let sender = engine.clone();
            let (text, can_send) = match (engine.is_sending_ads(id), ads.sent) {
                (true, _) => ("Sending…", false),
                (false, true) => ("Sent", false),
                (false, false) => ("Send", true),
            };
            content.push(
                wrapped(vec![
                    text_button(text, can_send, move || {
                        if can_send {
                            sender.send_ads(id);
                        }
                    })
                    .into_element(),
                ])
                .into_element(),
            );
            content.push(
                label()
                    .font_size(13.)
                    .color(colors.dim)
                    .text(
                        "This publishes these times with the podcast, the episode, the address \
                         the file was downloaded from and its hash, to help detect ads.",
                    )
                    .into_element(),
            );
        }
        screen.child(
            rect()
                .width(Size::fill())
                .height(Size::flex(1.))
                .child(page(content)),
        )
    }
}

fn marker(engine: &Engine, id: EpisodeId, ads: &Ads) -> Rect {
    let text = match ads.started_ms {
        None => "An ad starts here".to_owned(),
        Some(ms) => format!("The ad from {} ends here", fmt::clock(ms)),
    };
    let (marker, canceller) = (engine.clone(), engine.clone());
    rect()
        .width(Size::fill())
        .cross_align(Alignment::center())
        .spacing(8.)
        .child(text_button(text, true, move || {
            marker.player().send(Command::MarkAd(id))
        }))
        .maybe(ads.started_ms.is_some(), |el| {
            el.child(text_button("Cancel", false, move || {
                canceller.change(|library| library.change_ads(id, |ads| ads.started_ms = None))
            }))
        })
}

fn card(engine: &Engine, view: &EpisodeView, index: usize, segment: Segment) -> Rect {
    let colors = colors();
    let (id, duration) = (view.episode.id, view.duration_ms);
    let edge = |edge: Edge, ms: u64| {
        let step = |glyph: Bytes, by: i64| {
            let engine = engine.clone();
            round_button(glyph, 32., colors.text, colors.raised, move || {
                engine.change(|library| {
                    library.change_ads(id, |ads| ads.shift(index, edge, by, duration))
                })
            })
        };
        let player = engine.clone();
        rect()
            .horizontal()
            .cross_align(Alignment::center())
            .child(step(icons::remove(), -STEP_MS))
            .child(
                rect()
                    .width(Size::px(58.))
                    .height(Size::px(32.))
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| play_from(&player, id, ms))
                    .child(line(fmt::clock(ms), 14., accent())),
            )
            .child(step(icons::add(), STEP_MS))
    };
    let remover = engine.clone();
    rect()
        .horizontal()
        .width(Size::fill())
        .main_align(Alignment::SpaceBetween)
        .cross_align(Alignment::center())
        .padding((10., 8.))
        .corner_radius(16.)
        .background(colors.surface)
        .child(edge(Edge::Start, segment.start_ms))
        .child(edge(Edge::End, segment.end_ms))
        .child(icon_button(icons::trash(), colors.dim, move || {
            remover.change(|library| library.change_ads(id, |ads| ads.remove(index)))
        }))
}
