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
        let podcasts = loaded(engine.library().podcasts());
        let mut buttons = vec![
            icon_button(lucide::search(), colors().text, || open(Route::Episodes)).into_element(),
            icon_button(lucide::plus(), colors().text, || open(Route::Add)).into_element(),
            RefreshButton.into_element(),
        ];
        buttons.extend(settings_button(wide));
        let content = if podcasts.is_empty() {
            rect()
                .expanded()
                .center()
                .spacing(18.)
                .child(label().color(colors().dim).text("No podcasts yet."))
                .child(text_button("Add a podcast", true, || open(Route::Add)))
                .into_element()
        } else {
            VirtualScrollView::new_with_data(podcasts.clone(), |item, all: &Vec<PodcastView>| {
                rect()
                    .key(all[item.index].podcast.id.0)
                    .width(Size::fill())
                    .height(Size::px(item.size))
                    .child(PodcastRow {
                        view: all[item.index].clone(),
                    })
            })
            .length(podcasts.len())
            .item_size(80.)
            .into_element()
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
                    .child(line(podcast.title.clone(), 16., colors.text))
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
