use freya::{icons::lucide, prelude::*};

use super::lists::{RefreshButton, settings_button};
use crate::{
    app::{Route, open},
    library::PodcastView,
    ui::*,
};

#[derive(PartialEq)]
pub struct PodcastsScreen;

impl Component for PodcastsScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let wide = use_wide();
        let mut podcasts = loaded(engine.library().podcasts());
        let all = podcasts.len();
        podcasts.retain(|view| !view.podcast.archived);
        let archived = all - podcasts.len();
        let searched = engine.clone();
        let add = move || {
            searched.forget_search();
            open(Route::Add);
        };
        let mut buttons = vec![
            icon_button(lucide::search(), colors().text, || open(Route::Episodes)).into_element(),
            icon_button(lucide::plus(), colors().text, add.clone()).into_element(),
            RefreshButton.into_element(),
        ];
        buttons.extend(settings_button(wide));
        let content = if podcasts.is_empty() {
            rect()
                .expanded()
                .center()
                .spacing(18.)
                .child(label().color(colors().dim).text("No podcasts yet."))
                .child(text_button("Add a podcast", true, add.clone()))
                .maybe(archived > 0, |el| el.child(archived_button(archived)))
                .into_element()
        } else {
            list(podcasts, archived).into_element()
        };
        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Podcasts", false, buttons))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(content),
            )
    }
}

#[derive(PartialEq)]
pub struct ArchivedScreen;

impl Component for ArchivedScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let mut podcasts = loaded(engine.library().podcasts());
        podcasts.retain(|view| view.podcast.archived);
        let content = if podcasts.is_empty() {
            empty("No archived podcasts.").into_element()
        } else {
            list(podcasts, 0).into_element()
        };
        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Archived", true, vec![]))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(content),
            )
    }
}

fn archived_button(count: usize) -> Rect {
    text_button(format!("Archived ({count})"), false, || {
        open(Route::Archived)
    })
}

/// The podcasts, then a way to the archived ones if there are any.
fn list(podcasts: Vec<PodcastView>, archived: usize) -> impl IntoElement {
    let length = podcasts.len() + usize::from(archived > 0);
    VirtualScrollView::new_with_data(podcasts, move |item, all: &Vec<PodcastView>| {
        let row = rect().width(Size::fill()).height(Size::px(item.size));
        match all.get(item.index) {
            Some(view) => row
                .key(view.podcast.id.0)
                .child(PodcastRow { view: view.clone() }),
            None => row
                .key("archived")
                .center()
                .child(archived_button(archived)),
        }
    })
    .length(length)
    .item_size(80.)
}

#[derive(PartialEq)]
struct PodcastRow {
    view: PodcastView,
}

impl Component for PodcastRow {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let podcast = &self.view.podcast;
        let id = podcast.id.0;
        let (detail, color) = match &podcast.error {
            Some(error) => (error.clone(), colors.error),
            None => (podcast.author.clone().unwrap_or_default(), colors.dim),
        };
        let title = if podcast.favorite {
            format!("★ {}", podcast.title)
        } else {
            podcast.title.clone()
        };
        rect()
            .horizontal()
            .expanded()
            .content(Content::flex())
            .cross_align(Alignment::center())
            .padding((0., 20.))
            .spacing(14.)
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| open(Route::Podcast { id }))
            .child(cover(&engine, podcast.image.as_deref(), 60.))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(4.)
                    .child(line(title, 16., colors.text))
                    .child(line(detail, 13., color)),
            )
            .maybe(self.view.unseen > 0, |el| {
                el.child(
                    rect()
                        .padding((4., 9.))
                        .corner_radius(12.)
                        .background(ACCENT)
                        .child(line(self.view.unseen.to_string(), 12., Color::WHITE)),
                )
            })
    }
}
