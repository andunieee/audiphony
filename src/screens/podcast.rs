use freya::{icons::lucide, prelude::*, router::RouterContext};

use super::add::subscribed;
use super::episodes::FindBar;
use super::pull::Pull;
use super::row::{EpisodeList, ListKind, Older};
use crate::{
    app::Route,
    fmt,
    library::{Filters, arrange},
    previews::is_preview,
    store::{Arrivals, Podcast, PodcastId, Sort},
    system,
    ui::*,
};

const ARRIVALS: [(Arrivals, &str); 3] = [
    (Arrivals::Inbox, "Inbox"),
    (Arrivals::Queue, "Queue"),
    (Arrivals::Nowhere, "Nowhere"),
];
const BOOSTS: [(u8, &str); 4] = [(0, "Off"), (4, "+4 dB"), (8, "+8 dB"), (12, "+12 dB")];
const DELETIONS: [(Option<bool>, &str); 3] = [
    (None, "As in the settings"),
    (Some(true), "Always"),
    (Some(false), "Never"),
];

fn named<T: PartialEq, const N: usize>(
    options: &[(T, &'static str); N],
    picked: &T,
) -> ([&'static str; N], Option<usize>) {
    let index = options.iter().position(|(option, _)| option == picked);
    (std::array::from_fn(|i| options[i].1), index)
}

#[derive(PartialEq)]
pub struct PodcastScreen {
    pub id: u64,
}

impl Component for PodcastScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let id = engine.current_podcast(PodcastId(self.id));
        let previewed = is_preview(id.0);
        use_side_effect_with_deps(&id, {
            let engine = engine.clone();
            move |id| engine.complete(*id)
        });
        let mut about = use_state(|| false);
        let mut leaving = use_state(|| false);
        let mut finding = use_state(|| false);
        let mut query = use_state(String::new);
        let mut filters = use_state(Filters::default);
        let Some(podcast) = loaded(engine.podcast(id)) else {
            return rect()
                .expanded()
                .child(header("Podcast", true, vec![]))
                .child(empty("This podcast is gone."));
        };
        let episodes = loaded(engine.episodes_of(id));
        let global = engine.library().settings().speed;
        let (archived, favorite) = (podcast.archived, podcast.favorite);
        let stars = engine.library().settings().favorite_episodes;

        let subscriber = engine.clone();
        let partial = podcast.is_partial() && podcast.error.is_none();
        let top = rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .cross_align(Alignment::center())
            .padding((0., 20., 14., 20.))
            .spacing(16.)
            .child(cover(&engine, podcast.image.as_deref(), 92.))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(5.)
                    .child(line(
                        podcast.author.clone().unwrap_or_default(),
                        14.,
                        colors.text,
                    ))
                    .child(line(
                        match episodes.len() {
                            1 => "1 episode".into(),
                            n => format!("{n} episodes"),
                        },
                        13.,
                        colors.dim,
                    ))
                    .maybe(archived && !partial, |el| {
                        el.child(line("Archived, not checked for new episodes", 13., ACCENT))
                    })
                    .maybe(partial, |el| {
                        el.child(line("Getting its other episodes…", 13., colors.dim))
                    })
                    .maybe(!archived && !podcast.updates, |el| {
                        el.child(line("Not checked for new episodes", 13., colors.dim))
                    })
                    .maybe(
                        !archived && !previewed && podcast.updates && podcast.checked_at > 0,
                        |el| {
                            el.child(line(
                                format!(
                                    "Checked {} {}",
                                    fmt::day(podcast.checked_at),
                                    fmt::time(podcast.checked_at)
                                ),
                                13.,
                                colors.dim,
                            ))
                        },
                    )
                    .map(podcast.error.clone(), |el, error| {
                        el.child(line(error, 13., colors.error))
                    })
                    .maybe(archived || previewed, |el| {
                        el.child(rect().margin((4., 0., 0., 0.)).child(text_button(
                            "Subscribe",
                            true,
                            move || {
                                subscriber.subscribe_here(id);
                                subscribed();
                            },
                        )))
                    }),
            );

        let star = engine.clone();
        let favorite_button = icon_button(
            lucide::star(),
            if favorite { ACCENT } else { colors.text },
            move || star.change(|library| library.change_podcast(id, |p| p.favorite = !favorite)),
        );
        let find_button = icon_button(
            lucide::search(),
            if finding() { ACCENT } else { colors.text },
            move || {
                finding.toggle();
                query.set(String::new());
                filters.set(Filters::default());
            },
        );
        let settings_button = icon_button(
            if about() {
                lucide::x()
            } else if previewed {
                lucide::info()
            } else {
                lucide::settings_2()
            },
            colors.text,
            move || about.toggle(),
        );
        let content = if about() && previewed {
            page(information(&podcast)).into_element()
        } else if about() {
            let own = podcast.speed.is_some();
            let speed = podcast.speed.unwrap_or(global);
            let set = {
                let engine = engine.clone();
                move |speed: Option<u16>| {
                    engine.change(|library| library.set_podcast_speed(id, speed))
                }
            };
            let (pick, step) = (set.clone(), set);
            let (remove, archiver) = (engine.clone(), engine.clone());
            let (boosts, boost) = named(&BOOSTS, &podcast.boost_db);
            let (arrivals, arrival) = named(&ARRIVALS, &podcast.arrivals);
            let (deletions, deletion) = named(&DELETIONS, &podcast.delete_played);
            let (booster, sorter, deleter) = (engine.clone(), engine.clone(), engine.clone());
            let updater = engine.clone();
            let mut content = vec![
                segmented(&["Global speed", "Own speed"], usize::from(own), move |i| {
                    pick((i == 1).then_some(speed))
                })
                .into_element(),
                setting(
                    "Playback speed",
                    if own {
                        "Only for this podcast"
                    } else {
                        "As in the settings"
                    },
                    if own {
                        speed_stepper(speed, move |speed| step(Some(speed))).into_element()
                    } else {
                        line(fmt::speed(speed), 17., colors.dim).into_element()
                    },
                )
                .into_element(),
                choice(
                    "Louder",
                    "For podcasts recorded too quietly",
                    &boosts,
                    boost,
                    move |i: usize| {
                        booster.change(|library| {
                            library.change_podcast(id, |p| p.boost_db = BOOSTS[i].0)
                        })
                    },
                )
                .into_element(),
                setting(
                    "Check for new episodes",
                    "",
                    toggle(podcast.updates, move |on| updater.set_updates(id, on)),
                )
                .into_element(),
                choice(
                    "New episodes go to",
                    "",
                    &arrivals,
                    arrival,
                    move |i: usize| {
                        sorter.change(|library| {
                            library.change_podcast(id, |p| p.arrivals = ARRIVALS[i].0)
                        })
                    },
                )
                .into_element(),
                choice(
                    "Delete downloads once played",
                    if stars { "Favorites are kept" } else { "" },
                    &deletions,
                    deletion,
                    move |i: usize| {
                        deleter.change(|library| {
                            library.change_podcast(id, |p| p.delete_played = DELETIONS[i].0)
                        })
                    },
                )
                .into_element(),
            ];
            let fetcher = engine.clone();
            content.push(
                setting(
                    "Fetch everything again",
                    "For episodes that are missing or changed. Your progress stays",
                    if engine.is_fetching(id) {
                        CircularLoader::new().size(22.).into_element()
                    } else {
                        text_button("Fetch", false, move || fetcher.fetch_all(id)).into_element()
                    },
                )
                .into_element(),
            );
            content.extend(information(&podcast));
            content.extend([
                rect()
                    .margin((0., 0., 120., 0.))
                    .child(if archived {
                        text_button("Restore from the archive", false, move || {
                            archiver.restore(id)
                        })
                    } else {
                        text_button("Archive", false, move || {
                            RouterContext::get().replace(Route::Podcasts);
                            archiver.archive(id);
                            archiver.notice("Archived, at the end of your podcasts", false);
                        })
                    })
                    .into_element(),
                line("Delete", 15., colors.text).into_element(),
                label()
                    .font_size(13.)
                    .color(colors.dim)
                    .text(if podcast.source.is_folder() {
                        "Forgets this podcast, its episodes and your progress. The files in the folder stay."
                    } else {
                        "Forgets this podcast, its episodes and your progress, and deletes its downloads. Archiving keeps all of that."
                    })
                    .into_element(),
                text_button(
                    if leaving() {
                        "Really delete? This cannot be undone"
                    } else {
                        "Delete podcast and episodes"
                    },
                    false,
                    move || {
                        if leaving() {
                            RouterContext::get().replace(Route::Podcasts);
                            remove.delete_podcast(id);
                        } else {
                            leaving.set(true);
                        }
                    },
                )
                .into_element(),
            ]);
            page(content).into_element()
        } else if episodes.is_empty() {
            empty("This podcast has no episodes.").into_element()
        } else {
            let is_plain = query.read().trim().is_empty() && filters() == Filters::default();
            let older = podcast.depth().map(|depth| Older {
                podcast: id,
                depth,
                first: podcast.sort == Sort::Oldest,
                at_once: is_plain && podcast.sort == Sort::Newest,
            });
            let shown = arrange(episodes, &query.read(), filters(), podcast.sort);
            let sorter = engine.clone();
            rect()
                .expanded()
                .content(Content::flex())
                .maybe(finding(), |el| {
                    el.child(FindBar {
                        query,
                        filters,
                        usual: Filters::USUAL,
                        own_order: None,
                        sort: Some(podcast.sort),
                        on_sort: EventHandler::new(move |sort: Option<Sort>| {
                            if let Some(sort) = sort {
                                sorter.set_sort(id, sort);
                            }
                        }),
                        folding: None,
                    })
                })
                .child(rect().width(Size::fill()).height(Size::flex(1.)).child(
                    if shown.is_empty() {
                        rect()
                            .expanded()
                            .center()
                            .spacing(12.)
                            .child(line("No episodes like that.", 15., colors.dim))
                            .maybe_child(older)
                            .into_element()
                    } else {
                        EpisodeList {
                            episodes: shown,
                            kind: ListKind::Podcast,
                            older,
                        }
                        .into_element()
                    },
                ))
                .into_element()
        };

        rect()
            .expanded()
            .content(Content::flex())
            .child(header(
                podcast.title,
                true,
                (!previewed)
                    .then(|| favorite_button.into_element())
                    .into_iter()
                    .chain([find_button.into_element(), settings_button.into_element()])
                    .collect(),
            ))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(Pull {
                        podcast: Some(id),
                        enabled: !previewed && !about(),
                        child: rect()
                            .expanded()
                            .content(Content::flex())
                            .child(top)
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::flex(1.))
                                    .child(content),
                            )
                            .into_element(),
                    }),
            )
    }
}

fn information(podcast: &Podcast) -> Vec<Element> {
    vec![
        rect()
            .map(podcast.website.clone(), |el, url| {
                el.child(text_button("Open website", false, move || {
                    system::open_url(&url)
                }))
            })
            .into_element(),
        SelectableText::new()
            .width(Size::fill())
            .font_size(14.)
            .span(fmt::html_to_text(&podcast.description))
            .into_element(),
        SelectableText::new()
            .width(Size::fill())
            .font_size(13.)
            .span(podcast.source.address())
            .into_element(),
    ]
}
