use freya::{icons::lucide, prelude::*};

use super::{
    pull::Pull,
    row::{EpisodeList, ListKind},
};
use crate::{
    app::{Route, open},
    fmt,
    library::EpisodeView,
    store::{LogEntry, LogKind},
    ui::*,
};

fn episode_list(episodes: Vec<EpisodeView>, kind: ListKind, nothing: &str) -> Element {
    if episodes.is_empty() {
        empty(nothing).into_element()
    } else {
        EpisodeList {
            episodes,
            kind,
            older: None,
        }
        .into_element()
    }
}

fn under(header: Rect, content: impl IntoElement) -> Rect {
    rect()
        .expanded()
        .content(Content::flex())
        .child(header)
        .child(
            rect()
                .width(Size::fill())
                .height(Size::flex(1.))
                .child(content),
        )
}

/// The settings have no tab in the bottom bar.
pub fn settings_button(wide: bool) -> Option<Element> {
    (!wide).then(|| {
        icon_button(lucide::settings(), colors().text, || open(Route::Settings)).into_element()
    })
}

#[derive(PartialEq)]
pub struct InboxScreen;

impl Component for InboxScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let wide = use_wide();
        let episodes = loaded(engine.library().inbox());
        let mut buttons = vec![];
        if !episodes.is_empty() {
            let engine = engine.clone();
            buttons.push(
                icon_button(lucide::check_check(), colors().text, move || {
                    engine.change(|library| library.see_all())
                })
                .into_element(),
            );
        }
        buttons.extend(settings_button(wide));
        let nothing = "Nothing new. Episodes that come out from now on show up here.";
        under(
            header("Inbox", false, buttons),
            Pull {
                podcast: None,
                enabled: true,
                child: episode_list(episodes, ListKind::Inbox, nothing),
            },
        )
    }
}

#[derive(PartialEq)]
pub struct QueueScreen;

impl Component for QueueScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let mut clearing = use_state(|| false);
        let episodes = loaded(engine.library().queue());
        let mut buttons = vec![];
        if !episodes.is_empty() {
            let left = fmt::length(loaded(engine.library().queue_left_ms()));
            buttons.push(line(format!("{left} left"), 13., colors.dim).into_element());
            if clearing() {
                let engine = engine.clone();
                buttons.push(
                    text_button("Clear the queue", true, move || {
                        clearing.set(false);
                        engine.change(|library| library.clear_queue())
                    })
                    .into_element(),
                );
            }
            let glyph = if clearing() {
                lucide::x()
            } else {
                lucide::trash_2()
            };
            buttons.push(icon_button(glyph, colors.text, move || clearing.toggle()).into_element());
        }
        let nothing = "The queue is empty. What you add to it plays after the current episode.";
        under(
            header("Queue", false, buttons),
            episode_list(episodes, ListKind::Queue, nothing),
        )
    }
}

/// What was fetched, and what could not be.
#[derive(PartialEq)]
pub struct LogScreen;

impl Component for LogScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let log = loaded(engine.library().log());
        let top = rect().expanded().child(header("Log", true, vec![]));
        if log.is_empty() {
            return top.child(empty("The log is empty."));
        }
        top.child(
            VirtualScrollView::new_with_data(log.clone(), |item, log: &Vec<LogEntry>| {
                log_row(&log[item.index], item.size)
            })
            .length(log.len())
            .item_size(62.),
        )
    }
}

fn log_row(entry: &LogEntry, height: f32) -> Rect {
    let colors = colors();
    let glyph = match (entry.ok, entry.kind) {
        (false, _) => lucide::circle_alert(),
        (true, LogKind::Feed) => lucide::rss(),
        (true, LogKind::Audio) => lucide::download(),
    };
    let color = if entry.ok { colors.dim } else { colors.error };
    rect()
        .key(entry.id.0)
        .horizontal()
        .width(Size::fill())
        .height(Size::px(height))
        .content(Content::flex())
        .cross_align(Alignment::center())
        .padding((0., 20.))
        .spacing(14.)
        .child(icon(glyph, 20., color))
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(3.)
                .child(line(entry.title.clone(), 14., colors.text))
                .child(line(entry.detail.clone(), 12., color)),
        )
        .child(line(
            format!("{} {}", fmt::day(entry.at), fmt::time(entry.at)),
            12.,
            colors.dim,
        ))
}
