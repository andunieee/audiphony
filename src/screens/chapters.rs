use freya::prelude::*;

use crate::{engine::Engine, fmt, player::Command, store::EpisodeId, ui::*};

pub fn play_from(engine: &Engine, id: EpisodeId, ms: u64) {
    let now = engine
        .player()
        .state()
        .borrow()
        .now
        .as_ref()
        .map(|now| now.episode);
    if loaded(engine.episode(id)).is_some_and(|view| view.needs_download()) {
        return engine.notice("It has to be downloaded first", true);
    }
    engine.act(id, move |engine, id| {
        engine.player().send(if now == Some(id) {
            Command::SeekTo(ms)
        } else {
            Command::PlayFrom(id, ms)
        });
    });
}

/// The chapters of an episode, if it has them. Pressing one plays it.
#[derive(PartialEq)]
pub struct Chapters {
    pub episode: EpisodeId,
}

impl Component for Chapters {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let id = self.episode;
        use_side_effect_with_deps(&id, {
            let engine = engine.clone();
            move |id| engine.load_chapters(*id)
        });
        let chapters = loaded(engine.episode(id))
            .map(|view| view.episode.chapters)
            .unwrap_or_default();
        let player = use_consume::<Playing>().0;
        let player = player.read();
        let current = player.now.as_ref().is_some_and(|now| now.episode == id);
        let playing = current
            .then(|| {
                chapters
                    .iter()
                    .rposition(|c| c.start_ms <= player.position_ms)
            })
            .flatten();
        rect()
            .width(Size::fill())
            .maybe(!chapters.is_empty(), |el| {
                el.child(
                    line("Chapters", 15., colors.text)
                        .font_weight(FontWeight::BOLD)
                        .margin((0., 0., 8., 0.)),
                )
            })
            .children(chapters.into_iter().enumerate().map(|(i, chapter)| {
                let engine = engine.clone();
                let color = if playing == Some(i) {
                    accent()
                } else {
                    colors.text
                };
                rect()
                    .key(i)
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .padding((9., 0.))
                    .spacing(12.)
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| play_from(&engine, id, chapter.start_ms))
                    .child(line(fmt::clock(chapter.start_ms), 14., colors.dim).width(Size::px(58.)))
                    .child(
                        label()
                            .width(Size::flex(1.))
                            .font_size(14.)
                            .color(color)
                            .text(chapter.title),
                    )
                    .into_element()
            }))
    }
}
