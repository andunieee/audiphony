use freya::prelude::*;

use super::chapters::{Chapters, play_from};
use super::row::{DownloadButton, PlayButton, QueueButton, summary};
use crate::{
    app::{Route, open},
    downloads::DownloadState,
    engine::Engine,
    fmt, icons,
    library::EpisodeView,
    player::Command,
    previews::is_preview,
    store::{EpisodeId, NotesFormat},
    system,
    ui::*,
};

#[derive(PartialEq)]
pub struct EpisodeScreen {
    pub id: u64,
}

impl Component for EpisodeScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let play = use_play();
        let colors = colors();
        let id = engine.current_episode(EpisodeId(self.id));
        use_hook(|| {
            let unseen = loaded(engine.episode(id)).is_some_and(|v| !v.episode.seen);
            if unseen {
                engine.change(|library| library.see(id));
            }
        });
        let Some(view) = loaded(engine.episode(id)) else {
            return rect()
                .expanded()
                .child(header("Episode", true, vec![]))
                .child(empty("This episode is gone."));
        };
        let notes = loaded(engine.notes(id)).map(|(format, text)| match format {
            NotesFormat::Html => fmt::html_to_text(&text),
            NotesFormat::Markdown => fmt::markdown_to_text(&text),
        });
        let podcast = view.episode.podcast.0;
        let played = view.episode.played;
        let download = view.download.as_ref().map(|d| d.state.clone());

        let stars = engine.library().settings().favorite_episodes;
        let top = rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .cross_align(Alignment::center())
            .spacing(16.)
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| open(Route::Podcast { id: podcast }))
            .child(cover(&engine, view.cover.as_deref(), 92.))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(5.)
                    .child(line(view.podcast.clone(), 15., colors.text))
                    .child(line(summary(&view, false, stars), 13., colors.dim)),
            );
        let favorite = view.episode.favorite;
        let star = engine.clone();
        let mark = engine.clone();
        let remove = engine.clone();
        let buttons = rect()
            .horizontal()
            .width(Size::fill())
            .cross_align(Alignment::center())
            .spacing(8.)
            .child(PlayButton { id, size: 36. })
            .child(QueueButton {
                view: view.clone(),
                size: 36.,
            })
            .maybe(!view.is_local(), |el| {
                el.child(DownloadButton {
                    view: view.clone(),
                    size: 36.,
                })
            })
            .maybe(stars, |el| {
                el.child(icon_button(
                    icons::star(),
                    if favorite { accent() } else { colors.dim },
                    move || {
                        star.act(id, move |engine, id| {
                            engine.change(|library| {
                                library.change_episode(id, |e| e.favorite = !favorite)
                            })
                        })
                    },
                ))
            })
            .child(text_button(
                if played {
                    "Mark as unplayed"
                } else {
                    "Mark as played"
                },
                false,
                move || mark.act(id, move |engine, id| engine.set_played(id, !played)),
            ));

        let mut content = vec![
            top.into_element(),
            label()
                .font_size(20.)
                .font_weight(FontWeight::BOLD)
                .text(view.episode.title.clone())
                .into_element(),
            buttons.into_element(),
        ];
        content.push(links(&engine, &view).into_element());
        match download {
            Some(DownloadState::Done) => content.push(
                text_button("Delete the download", false, move || {
                    remove.remove_download(id)
                })
                .into_element(),
            ),
            Some(DownloadState::Failed { reason }) => content.push(
                label()
                    .font_size(13.)
                    .color(colors.error)
                    .text(format!("The download failed: {reason}"))
                    .into_element(),
            ),
            _ => {}
        }
        content.push(Chapters { episode: id }.into_element());
        if let Some(notes) = notes.filter(|notes| !notes.is_empty()) {
            content.push(shown_notes(&engine, &play, &view, &notes).into_element());
        }
        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Episode", true, vec![]))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(page(content)),
            )
    }
}

/// The notes, where pressing a time plays from it.
fn shown_notes(engine: &Engine, play: &Play, view: &EpisodeView, notes: &str) -> Prose {
    let id = view.episode.id;
    let pieces = fmt::split_times(notes).into_iter().map(|(piece, ms)| {
        let ms = ms.filter(|ms| view.duration_ms.is_none_or(|all| *ms < all));
        let Some(ms) = ms else {
            return Piece::Text(piece.to_owned());
        };
        let (engine, play) = (engine.clone(), play.clone());
        Piece::Inline(
            rect()
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    play_from(&engine, &play, id, ms);
                })
                .child(line(piece, 15., accent()))
                .into_element(),
        )
    });
    Prose {
        pieces: pieces.collect(),
        size: 15.,
    }
}

/// The page of the episode, and a way to pass it on.
fn links(engine: &Engine, view: &EpisodeView) -> Rect {
    let page = view.episode.link.clone();
    let shared = (page.clone())
        .or_else(|| view.episode.audio.first().map(|a| a.url.clone()))
        .filter(|_| !view.is_local());
    let (id, hidden) = (view.episode.id, view.hidden);
    let hider = engine.clone();
    let streamer = engine.clone();
    let streams = view.can_stream() && !view.is_downloaded() && !engine.library().settings().stream;
    let (engine, title) = (engine.clone(), view.episode.title.clone());
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::wrap_spacing(8.))
        .spacing(8.)
        .maybe(streams, |el| {
            el.child(text_button("Stream", false, move || {
                streamer.act(id, |engine, id| engine.player().send(Command::Stream(id)))
            }))
        })
        .map(page, |el, page| {
            el.child(text_button("Open page", false, move || {
                system::open_url(&page)
            }))
        })
        .map(shared, |el, url| {
            el.child(text_button("Share", false, move || {
                system::share(&engine, &title, &url)
            }))
        })
        .maybe(!is_preview(view.episode.podcast.0), |el| {
            let text = if hidden { "Unhide" } else { "Hide" };
            el.child(text_button(text, false, move || {
                hider.change(|library| library.set_hidden(&[id], !hidden))
            }))
        })
}
