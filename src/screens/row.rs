use freya::{icons::lucide, prelude::*};

use crate::{
    app::{Route, open},
    downloads::DownloadState,
    engine::Engine,
    fmt,
    library::{EpisodeView, Move},
    player::{Command, Status},
    store::EpisodeId,
    ui::*,
};

const WIDE_HEIGHT: f32 = 76.;
const NARROW_HEIGHT: f32 = 114.;

/// What the list is for, which decides the buttons of its rows.
#[derive(Clone, Copy, PartialEq)]
pub enum ListKind {
    Inbox,
    Podcast,
    Episodes,
    Queue,
    Downloads,
    History,
}

#[derive(PartialEq)]
pub struct EpisodeList {
    pub episodes: Vec<EpisodeView>,
    pub kind: ListKind,
}

impl Component for EpisodeList {
    fn render(&self) -> impl IntoElement {
        let kind = self.kind;
        let height = if use_wide() {
            WIDE_HEIGHT
        } else {
            NARROW_HEIGHT
        };
        VirtualScrollView::new_with_data(self.episodes.clone(), move |item, episodes| {
            let view = episodes[item.index].clone();
            rect()
                .key(view.episode.id.0)
                .width(Size::fill())
                .height(Size::px(item.size))
                .child(EpisodeRow { view, kind })
        })
        .length(self.episodes.len())
        .item_size(height)
    }
}

#[derive(PartialEq)]
struct EpisodeRow {
    view: EpisodeView,
    kind: ListKind,
}

impl Component for EpisodeRow {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let wide = use_wide();
        let id = self.view.episode.id;
        let unseen = !self.view.episode.seen && self.kind != ListKind::Inbox;
        let stars = engine.library().settings().favorite_episodes;
        let texts = rect()
            .width(Size::flex(1.))
            .spacing(4.)
            .child(
                label()
                    .font_size(15.)
                    .color(if self.view.episode.played {
                        colors.dim
                    } else {
                        colors.text
                    })
                    .max_lines(if wide { 1 } else { 2 })
                    .text_overflow(TextOverflow::Ellipsis)
                    .text(self.view.episode.title.clone()),
            )
            .child(
                line(
                    summary(&self.view, self.kind != ListKind::Podcast, stars),
                    12.,
                    colors.dim,
                )
                .maybe(unseen, |el| el.color(ACCENT)),
            );
        let buttons = Buttons {
            view: self.view.clone(),
            kind: self.kind,
        };
        let row = rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .cross_align(Alignment::center())
            .spacing(12.)
            .child(cover(&engine, self.view.cover.as_deref(), 52.))
            .child(texts);
        let outer = rect()
            .expanded()
            .main_align(Alignment::center())
            .padding((0., 12., 0., 20.))
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| open(Route::Episode { id: id.0 }));
        if wide {
            outer.child(row.child(buttons))
        } else {
            outer.child(row).child(
                rect()
                    .width(Size::fill())
                    .cross_align(Alignment::end())
                    .child(buttons),
            )
        }
    }
}

/// `Show · 3 Jan · 25 min left`.
pub fn summary(view: &EpisodeView, with_podcast: bool, stars: bool) -> String {
    let mut parts = vec![];
    if stars && view.episode.favorite {
        parts.push("★".into());
    }
    if with_podcast {
        parts.push(view.podcast.clone());
    }
    if view.episode.published > 0 {
        parts.push(fmt::day(view.episode.published));
    }
    if view.episode.played {
        parts.push("Played".into());
    } else if let Some(duration) = view.duration_ms {
        parts.push(if view.episode.position_ms > 0 {
            let left = duration.saturating_sub(view.episode.position_ms);
            format!("{} left", fmt::length(left))
        } else {
            fmt::length(duration)
        });
    }
    parts.join(" · ")
}

#[derive(PartialEq)]
struct Buttons {
    view: EpisodeView,
    kind: ListKind,
}

impl Component for Buttons {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let colors = colors();
        let id = self.view.episode.id;
        let act = |glyph: Bytes, act: fn(&Engine, EpisodeId)| {
            let engine = engine.clone();
            icon_button(glyph, colors.dim, move || act(&engine, id)).into_element()
        };
        let mut buttons = vec![];
        match self.kind {
            ListKind::Queue => {
                buttons.push(act(lucide::arrow_up_to_line(), |engine, id| {
                    engine.change(|library| library.move_in_queue(id, Move::Top))
                }));
                buttons.push(act(lucide::arrow_up(), |engine, id| {
                    engine.change(|library| library.move_in_queue(id, Move::Up))
                }));
                buttons.push(act(lucide::arrow_down(), |engine, id| {
                    engine.change(|library| library.move_in_queue(id, Move::Down))
                }));
                buttons.push(act(lucide::arrow_down_to_line(), |engine, id| {
                    engine.change(|library| library.move_in_queue(id, Move::Bottom))
                }));
                buttons.push(act(lucide::x(), |engine, id| {
                    engine.change(|library| library.unqueue(id))
                }));
            }
            ListKind::Inbox => buttons.push(act(lucide::check(), |engine, id| {
                engine.change(|library| library.see(id))
            })),
            _ => {}
        }
        if self.kind != ListKind::Queue {
            buttons.push(
                QueueButton {
                    view: self.view.clone(),
                }
                .into_element(),
            );
        }
        if !self.view.is_local() {
            buttons.push(
                DownloadButton {
                    view: self.view.clone(),
                }
                .into_element(),
            );
        }
        if self.kind == ListKind::Downloads {
            buttons.push(act(lucide::trash_2(), |engine, id| {
                engine.remove_download(id)
            }));
        }
        buttons.push(PlayButton { id }.into_element());
        rect()
            .horizontal()
            .cross_align(Alignment::center())
            .spacing(2.)
            .children(buttons)
    }
}

#[derive(PartialEq)]
pub struct QueueButton {
    pub view: EpisodeView,
}

impl Component for QueueButton {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let (id, queued) = (self.view.episode.id, self.view.queued);
        let (glyph, color) = if queued {
            (lucide::list_check(), ACCENT)
        } else {
            (lucide::list_plus(), colors().dim)
        };
        icon_button(glyph, color, move || {
            engine.change(|library| {
                if queued {
                    library.unqueue(id)
                } else {
                    library.enqueue(id, false)
                }
            })
        })
    }
}

#[derive(PartialEq)]
pub struct DownloadButton {
    pub view: EpisodeView,
}

impl Component for DownloadButton {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let colors = colors();
        let progress = use_consume::<Downloading>().0;
        let id = self.view.episode.id;
        let state = self.view.download.as_ref().map(|d| &d.state);
        match state {
            Some(DownloadState::Pending) => {
                let text = match progress.read().get(&id) {
                    Some((size, Some(total))) => format!("{}%", size * 100 / (*total).max(1)),
                    Some((size, None)) => fmt::bytes(*size),
                    None => "…".into(),
                };
                rect()
                    .horizontal()
                    .cross_align(Alignment::center())
                    .child(line(text, 12., ACCENT))
                    .child(icon_button(lucide::x(), ACCENT, move || {
                        engine.remove_download(id)
                    }))
            }
            Some(DownloadState::Done) => rect()
                .width(Size::px(36.))
                .height(Size::px(36.))
                .center()
                .child(icon(lucide::circle_check(), 18., ACCENT)),
            Some(DownloadState::Failed { .. }) => {
                icon_button(lucide::circle_alert(), colors.error, move || {
                    engine.download(id)
                })
            }
            None => icon_button(lucide::download(), colors.dim, move || engine.download(id)),
        }
    }
}

#[derive(PartialEq)]
pub struct PlayButton {
    pub id: EpisodeId,
}

impl Component for PlayButton {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let (current, status) = *use_consume::<Current>().0.read();
        let id = self.id;
        let is_current = current == Some(id);
        let running = is_current && matches!(status, Status::Playing | Status::Loading);
        let glyph = if running {
            lucide::pause()
        } else {
            lucide::play()
        };
        round_button(glyph, 36., ACCENT, ACCENT.with_a(30), move || {
            engine.player().send(if is_current {
                Command::Toggle
            } else {
                Command::Play(id)
            })
        })
    }
}
