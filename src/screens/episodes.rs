use freya::{icons::lucide, prelude::*};

use super::row::{EpisodeList, ListKind};
use crate::{
    library::{Filter, arrange},
    store::Sort,
    ui::*,
};

const FILTERS: [(Filter, &str); 5] = [
    (Filter::All, "All"),
    (Filter::Unplayed, "Unplayed"),
    (Filter::Started, "Started"),
    (Filter::Downloaded, "Downloaded"),
    (Filter::Favorites, "Favorites"),
];
const SORTS: [(Sort, &str); 4] = [
    (Sort::Newest, "Newest first"),
    (Sort::Oldest, "Oldest first"),
    (Sort::Shortest, "Shortest first"),
    (Sort::Longest, "Longest first"),
];

/// Narrows down and orders a list of episodes.
#[derive(Clone, PartialEq)]
pub struct FindBar {
    pub query: State<String>,
    pub filter: State<Filter>,
    pub sort: Sort,
    pub on_sort: EventHandler<Sort>,
}

impl Component for FindBar {
    fn render(&self) -> impl IntoElement {
        let mut filter = self.filter;
        let stars = use_library().library().settings().favorite_episodes;
        let mut names = FILTERS.to_vec();
        names.retain(|(filter, _)| stars || *filter != Filter::Favorites);
        let names: Vec<_> = names.into_iter().map(|(_, name)| name).collect();
        let picked = FILTERS.iter().position(|(f, _)| *f == filter());
        let sort = SORTS.iter().position(|(s, _)| *s == self.sort).unwrap_or(0);
        let on_sort = self.on_sort.clone();
        rect()
            .width(Size::fill())
            .padding((0., 20., 10., 20.))
            .spacing(10.)
            .child(
                Input::new(self.query)
                    .placeholder("Search episodes")
                    .width(Size::fill()),
            )
            .child(chips(&names, picked, move |i: usize| {
                filter.set(FILTERS[i].0)
            }))
            .child(
                rect()
                    .horizontal()
                    .cross_align(Alignment::center())
                    .spacing(8.)
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| on_sort.call(SORTS[(sort + 1) % SORTS.len()].0))
                    .child(icon(lucide::arrow_up_down(), 16., ACCENT))
                    .child(line(SORTS[sort].1, 13., ACCENT)),
            )
    }
}

/// The episodes of every podcast.
#[derive(PartialEq)]
pub struct EpisodesScreen;

impl Component for EpisodesScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let query = use_state(String::new);
        let filter = use_state(Filter::default);
        let mut sort = use_state(|| Sort::Newest);
        let all = loaded(engine.library().all_episodes());
        let episodes = arrange(all, &query.read(), filter(), sort());
        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Episodes", true, vec![]))
            .child(FindBar {
                query,
                filter,
                sort: sort(),
                on_sort: EventHandler::new(move |to| sort.set(to)),
            })
            .child(rect().width(Size::fill()).height(Size::flex(1.)).child(
                if episodes.is_empty() {
                    empty("No episodes like that.").into_element()
                } else {
                    EpisodeList {
                        episodes,
                        kind: ListKind::Episodes,
                        older: None,
                    }
                    .into_element()
                },
            ))
    }
}
