use freya::{icons::lucide, prelude::*};

use super::row::{EpisodeList, ListKind};
use crate::{
    library::{Filters, arrange},
    store::Sort,
    ui::*,
};

/// A filter, with its names for both, only those that are not so and only those that are.
type Kind = (fn(&mut Filters) -> &mut Option<bool>, [&'static str; 3]);

const FAVORITES: usize = 4;
const FILTERS: [Kind; 5] = [
    (|f| &mut f.played, ["Played or not", "Unplayed", "Played"]),
    (
        |f| &mut f.downloaded,
        ["Downloaded or not", "Not downloaded", "Downloaded"],
    ),
    (|f| &mut f.hidden, ["Hidden or not", "Not hidden", "Hidden"]),
    (
        |f| &mut f.started,
        ["Started or not", "Not started", "Started"],
    ),
    (
        |f| &mut f.favorite,
        ["Favorite or not", "Not favorite", "Favorite"],
    ),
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
    pub filters: State<Filters>,
    /// What the filters are when left alone.
    pub usual: Filters,
    /// The name of the order the episodes come in, if that is one to choose.
    pub own_order: Option<&'static str>,
    /// None for their own order.
    pub sort: Option<Sort>,
    pub on_sort: EventHandler<Option<Sort>>,
    /// Whether the filters show, if they can be put away.
    pub folding: Option<State<bool>>,
}

impl Component for FindBar {
    fn render(&self) -> impl IntoElement {
        let mut filters = self.filters;
        let stars = use_library().library().settings().favorite_episodes;
        let shown = &FILTERS[..if stars { FILTERS.len() } else { FAVORITES }];
        let (mut now, usual) = (filters(), self.usual);
        let is_narrowed = now != usual;
        let chips = shown.iter().enumerate();
        let chips = chips.filter(|(_, (field, _))| *field(&mut usual.clone()) != Some(true));
        let chips = chips.map(|(i, (field, names))| {
            let wanted = *field(&mut now);
            let name = names[wanted.map_or(0, |wanted| 1 + usize::from(wanted))];
            let is_usual = wanted == *field(&mut usual.clone());
            chip(name, !is_usual, move || {
                *field(&mut filters.write()) = match wanted {
                    None => Some(false),
                    Some(false) => Some(true),
                    Some(true) => None,
                }
            })
            .key(i)
            .into_element()
        });
        let chips: Vec<_> = chips.collect();
        let own_order = self.own_order.map(|name| (None, name));
        let sorts = SORTS.iter().map(|(sort, name)| (Some(*sort), *name));
        let sorts: Vec<_> = own_order.into_iter().chain(sorts).collect();
        let sort = sorts.iter().position(|(s, _)| *s == self.sort).unwrap_or(0);
        let (order, next) = (sorts[sort].1, sorts[(sort + 1) % sorts.len()].0);
        let folding = self.folding;
        let is_open = folding.is_none_or(|folding| folding());
        let folder = folding.map(|mut folding| {
            let color = if is_open || is_narrowed || sort > 0 {
                ACCENT
            } else {
                colors().text
            };
            icon_button(lucide::sliders_horizontal(), color, move || {
                folding.toggle()
            })
        });
        let on_sort = self.on_sort.clone();
        rect()
            .width(Size::fill())
            .padding((0., 20., 10., 20.))
            .spacing(10.)
            .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .cross_align(Alignment::center())
                    .spacing(6.)
                    .child(
                        rect().width(Size::flex(1.)).child(
                            Input::new(self.query)
                                .placeholder("Search episodes")
                                .width(Size::fill()),
                        ),
                    )
                    .maybe_child(folder),
            )
            .maybe_child(is_open.then(|| wrapped(chips)))
            .maybe_child(is_open.then(|| {
                rect()
                    .horizontal()
                    .cross_align(Alignment::center())
                    .spacing(8.)
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| on_sort.call(next))
                    .child(icon(lucide::arrow_up_down(), 16., ACCENT))
                    .child(line(order, 13., ACCENT))
            }))
    }
}

struct Tab {
    name: &'static str,
    kind: ListKind,
    usual: Filters,
    own_order: Option<&'static str>,
    nothing: &'static str,
}

const TABS: [Tab; 6] = [
    Tab {
        name: "All",
        kind: ListKind::Episodes,
        usual: Filters::USUAL,
        own_order: None,
        nothing: "No episodes yet.",
    },
    Tab {
        name: "Downloads",
        kind: ListKind::Downloads,
        usual: Filters::NONE,
        own_order: Some("Last downloaded first"),
        nothing: "No downloads.",
    },
    Tab {
        name: "History",
        kind: ListKind::History,
        usual: Filters::NONE,
        own_order: Some("Last played first"),
        nothing: "You have not played anything yet.",
    },
    Tab {
        name: "Started",
        kind: ListKind::Episodes,
        usual: Filters {
            started: Some(true),
            ..Filters::USUAL
        },
        own_order: None,
        nothing: "No episodes left halfway.",
    },
    Tab {
        name: "Played",
        kind: ListKind::Episodes,
        usual: Filters {
            played: Some(true),
            ..Filters::USUAL
        },
        own_order: None,
        nothing: "No played episodes.",
    },
    Tab {
        name: "★",
        kind: ListKind::Episodes,
        usual: Filters {
            favorite: Some(true),
            ..Filters::USUAL
        },
        own_order: None,
        nothing: "No favorite episodes.",
    },
];

/// How the episodes screen was left, until the app closes.
#[derive(Clone, Copy, PartialEq)]
struct Browsing {
    tab: State<usize>,
    query: State<String>,
    filters: State<Filters>,
    sort: State<Option<Sort>>,
    folding: State<bool>,
}

pub fn use_browsing() {
    let browsing = Browsing {
        tab: use_state(|| 0),
        query: use_state(String::new),
        filters: use_state(|| TABS[0].usual),
        sort: use_state(|| None),
        folding: use_state(|| false),
    };
    use_provide_context(move || browsing);
}

/// The episodes of every podcast.
#[derive(PartialEq)]
pub struct EpisodesScreen;

impl Component for EpisodesScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let Browsing {
            tab: mut picked,
            query,
            mut filters,
            mut sort,
            folding,
        } = use_consume::<Browsing>();
        let mut picking = use_consume::<Picked>().0;
        let library = engine.library();
        let stars = library.settings().favorite_episodes;
        let mut shown = TABS.iter().collect::<Vec<_>>();
        shown.retain(|tab| stars || tab.usual.favorite.is_none());
        let at = if picked() < shown.len() { picked() } else { 0 };
        let tab = shown[at];
        let favorite = filters().favorite.filter(|_| stars);
        let wanted = Filters {
            favorite,
            ..filters()
        };
        let order = sort().or(tab.own_order.is_none().then_some(Sort::Newest));
        let all = loaded(match tab.kind {
            ListKind::Downloads => library.downloads(),
            ListKind::History => library.history(),
            _ => library.all_episodes(),
        });
        let episodes = arrange(all, &query.read(), wanted, order);
        let is_plain = query.read().trim().is_empty() && wanted == tab.usual;
        let content = if episodes.is_empty() {
            let nothing = if is_plain {
                tab.nothing
            } else {
                "No episodes like that."
            };
            empty(nothing).into_element()
        } else {
            EpisodeList {
                episodes,
                kind: tab.kind,
                older: None,
            }
            .into_element()
        };
        let names: Vec<_> = shown.iter().map(|tab| tab.name).collect();
        let usuals: Vec<_> = shown.iter().map(|tab| tab.usual).collect();
        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Episodes", false, vec![]))
            .child(tabs(&names, at, move |i: usize| {
                picked.set(i);
                filters.set(usuals[i]);
                sort.set(None);
                picking.set_if_modified(vec![]);
            }))
            .child(FindBar {
                query,
                filters,
                usual: tab.usual,
                own_order: tab.own_order,
                sort: order,
                on_sort: EventHandler::new(move |to| sort.set(to)),
                folding: Some(folding),
            })
            .child(
                rect()
                    .key(at)
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(content),
            )
    }
}
