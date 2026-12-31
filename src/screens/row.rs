use std::{collections::HashSet, time::Duration};

use freya::prelude::*;

use super::pull::Scrolled;
use super::swipe::{ENOUGH, Swiping, perform, shown, swipe_of};
use crate::{
    app::{Route, open},
    downloads::DownloadState,
    engine::Engine,
    fmt, icons,
    library::EpisodeView,
    player::{Command, Status},
    previews::is_preview,
    store::{EpisodeId, PodcastId},
    ui::*,
};

const WIDE_HEIGHT: f32 = 58.;
pub const NARROW_HEIGHT: f32 = 78.;
const COVER: f32 = 44.;
const BUTTON: f32 = 32.;
/// How close to the ends of the list a dragged row makes it scroll, and by how much at most.
const EDGE: f64 = 70.;
const EDGE_STEP: f64 = 14.;
/// How far a pointer can stray while it holds a row.
const STRAY: f64 = 10.;
const FRAME: Duration = Duration::from_millis(16);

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

/// The older episodes that are not there yet, after the others or before them.
#[derive(Clone, Copy, PartialEq)]
pub struct Older {
    pub podcast: PodcastId,
    pub depth: u32,
    pub first: bool,
    /// Whether to get them as soon as the row is seen.
    pub at_once: bool,
}

impl Component for Older {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let id = self.podcast;
        let failed = loaded(engine.podcast(id)).is_some_and(|podcast| podcast.error.is_some());
        let due = (self.at_once && !failed).then_some(self.depth);
        use_side_effect_with_deps(&due, {
            let engine = engine.clone();
            move |due| {
                if due.is_some() {
                    engine.load_older(id);
                }
            }
        });
        let row = rect()
            .horizontal()
            .width(Size::fill())
            .height(Size::px(64.))
            .center()
            .spacing(12.);
        if engine.is_fetching(id) {
            row.child(CircularLoader::new().size(20.)).child(line(
                "Getting older episodes…",
                14.,
                colors().dim,
            ))
        } else {
            let text = if failed {
                "Try again to get older episodes"
            } else {
                "Get older episodes"
            };
            row.child(text_button(text, false, move || engine.load_older(id)))
        }
    }
}

/// A row of the queue on its way to another place.
#[derive(Clone, Copy, PartialEq)]
struct Drag {
    episode: EpisodeId,
    finger: Option<u64>,
    /// Where the pointer is on the screen.
    y: f64,
    /// What to add to that and the scrolling to get the top of the row in the list.
    to_top: f64,
}

pub fn finger(e: &Event<PointerEventData>) -> Option<u64> {
    match e.data() {
        PointerEventData::Touch(touch) => Some(touch.finger_id),
        _ => None,
    }
}

#[derive(PartialEq)]
pub struct EpisodeList {
    pub episodes: Vec<EpisodeView>,
    pub kind: ListKind,
    pub older: Option<Older>,
}

impl Component for EpisodeList {
    fn render(&self) -> impl IntoElement {
        let kind = self.kind;
        let height = if use_wide() {
            WIDE_HEIGHT
        } else {
            NARROW_HEIGHT
        };
        let engine = use_engine();
        let mut refresh = use_consume::<Refresh>().0;
        let mut scroll = use_scroll_controller(ScrollConfig::default);
        let scrolled = use_try_consume::<Scrolled>();
        let mut area = use_state(|| (0., 0.));
        let mut drag = use_state(|| None::<Drag>);
        let mut swiping = use_state(|| None::<Swiping>);
        let dragged = (*drag.read()).map(|drag| drag.episode);
        use_side_effect_with_deps(&dragged, move |dragged| {
            let dragged = *dragged;
            if dragged.is_none() {
                return;
            }
            spawn(async move {
                loop {
                    async_io::Timer::after(FRAME).await;
                    let Some(drag) = drag.peek().filter(|d| Some(d.episode) == dragged) else {
                        return;
                    };
                    let (top, bottom) = *area.peek();
                    let above = (top + EDGE - drag.y).clamp(0., EDGE);
                    let below = (drag.y - bottom + EDGE).clamp(0., EDGE);
                    if above != below {
                        let at = scroll.position().peek().y;
                        scroll.scroll_to_y(at + (below - above) / EDGE * EDGE_STEP);
                    }
                }
            });
        });

        let picking = use_consume::<Picked>().0;
        let picked: Vec<EpisodeId> = {
            let picked: HashSet<_> = picking.read().iter().copied().collect();
            let ids = self.episodes.iter().map(|view| view.episode.id);
            ids.filter(|id| picked.contains(id)).collect()
        };
        let is_picking = !picked.is_empty();
        let bar = is_picking.then(|| PickedBar {
            episodes: self.episodes.clone(),
            picked: picked.clone(),
        });

        let mut episodes = self.episodes.clone();
        let row = f64::from(height);
        let mut lifted = None;
        if let Some(drag) = *drag.read()
            && let Some(from) = episodes
                .iter()
                .position(|view| view.episode.id == drag.episode)
        {
            let last = (episodes.len() - 1) as f64 * row;
            let top = (drag.y + scroll.position().read().y + drag.to_top).clamp(0., last);
            let to = (top / row).round() as usize;
            let view = episodes.remove(from);
            episodes.insert(to, view);
            lifted = Some((to, (top - to as f64 * row) as f32));
        }
        let older = self.older;
        let length = episodes.len() + usize::from(older.is_some()) + usize::from(is_picking);
        let skipped = usize::from(older.is_some_and(|older| older.first));
        rect()
            .expanded()
            .on_sized(move |e: Event<SizedEventData>| {
                area.set_if_modified((f64::from(e.area.min_y()), f64::from(e.area.max_y())));
            })
            .on_pointer_down(move |_| {
                if let Some(Scrolled(mut scrolled)) = scrolled {
                    scrolled.set_if_modified(scroll.position().peek().y);
                }
            })
            .on_capture_global_pointer_move(move |e: Event<PointerEventData>| {
                let held = *drag.peek();
                if let Some(held) = held.filter(|held| held.finger == finger(&e)) {
                    e.prevent_default();
                    let y = e.global_location().y;
                    drag.set(Some(Drag { y, ..held }));
                    return;
                }
                let swipe = *swiping.peek();
                if let Some(swipe) = swipe.filter(|swipe| swipe.finger == finger(&e)) {
                    let at = e.global_location();
                    let next = swipe.at(at.x, at.y).filter(|_| picking.peek().is_empty());
                    if next.is_some_and(|next| next.by.is_some()) {
                        e.prevent_default();
                    }
                    swiping.set_if_modified(next);
                }
            })
            .on_capture_global_pointer_up(move |e: Event<PointerEventData>| {
                let held = *drag.peek();
                if let Some(held) = held.filter(|held| held.finger == finger(&e)) {
                    e.prevent_default();
                    if let Some((to, _)) = lifted {
                        engine.change(|library| library.move_in_queue(held.episode, to));
                        *refresh.write() += 1;
                    }
                    drag.set(None);
                }
            })
            .on_touch_cancel(move |_| drag.set_if_modified(None))
            .child(
                VirtualScrollView::new_with_data_controlled(
                    (episodes, lifted, older, picked),
                    move |item,
                          (episodes, lifted, _, picked): &(
                        Vec<EpisodeView>,
                        Option<(usize, f32)>,
                        Option<Older>,
                        Vec<EpisodeId>,
                    )| {
                        if is_picking && item.index + 1 == length {
                            return rect().key("under the bar").height(Size::px(item.size));
                        }
                        let at = item.index.checked_sub(skipped);
                        let Some(view) = at.and_then(|at| episodes.get(at)).cloned() else {
                            return rect()
                                .key("older")
                                .width(Size::fill())
                                .height(Size::px(item.size))
                                .center()
                                .maybe_child(older);
                        };
                        let id = view.episode.id;
                        let lifted = lifted.filter(|(index, _)| *index == item.index);
                        let handle = (kind == ListKind::Queue && !is_picking).then(|| {
                            let top = item.index as f64 * row;
                            handle(move |e| {
                                let y = e.global_location().y;
                                drag.set(Some(Drag {
                                    episode: id,
                                    finger: finger(&e),
                                    y,
                                    to_top: top - y - scroll.position().peek().y,
                                }));
                            })
                        });
                        rect()
                            .key(id.0)
                            .horizontal()
                            .content(Content::flex())
                            .cross_align(Alignment::center())
                            .width(Size::fill())
                            .height(Size::px(item.size))
                            .map(lifted, |el, (_, offset)| {
                                el.offset_y(offset)
                                    .layer(Layer::Relative(8))
                                    .background(colors().raised)
                            })
                            .maybe_child(handle)
                            .child(rect().width(Size::flex(1.)).height(Size::fill()).child(
                                EpisodeRow {
                                    view,
                                    kind,
                                    picked: is_picking.then(|| picked.contains(&id)),
                                    swiping,
                                },
                            ))
                    },
                    scroll,
                )
                .length(length)
                .item_size(height),
            )
            .maybe_child(bar)
    }
}

/// What a row is dragged by.
fn handle(mut on_grab: impl FnMut(Event<PointerEventData>) + 'static) -> Rect {
    rect()
        .width(Size::px(32.))
        .height(Size::fill())
        .center()
        .cursor(CursorIcon::Grab)
        .on_pointer_down(move |e: Event<PointerEventData>| {
            if e.data().is_primary() {
                e.stop_propagation();
                on_grab(e);
            }
        })
        .child(icon(icons::grip(), 20., colors().dim))
}

/// What to do with the picked episodes, over the end of the list.
#[derive(PartialEq)]
struct PickedBar {
    episodes: Vec<EpisodeView>,
    picked: Vec<EpisodeId>,
}

impl Component for PickedBar {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let colors = colors();
        let mut picking = use_consume::<Picked>().0;
        let asking = use_consume::<Asking>().0;
        let ids: HashSet<_> = self.picked.iter().copied().collect();
        let views = || (self.episodes.iter()).filter(|view| ids.contains(&view.episode.id));
        let queued = views().all(|view| view.queued);
        let played = views().all(|view| view.episode.played);
        let hidden = views().all(|view| view.hidden);
        let missing: Vec<_> = views()
            .filter(|view| !view.is_local())
            .filter(|view| {
                let state = view.download.as_ref().map(|d| &d.state);
                matches!(state, None | Some(DownloadState::Failed { .. }))
            })
            .map(|view| view.episode.id)
            .collect();
        let below: Vec<_> = (self.episodes.iter())
            .map(|view| view.episode.id)
            .skip_while(|id| !ids.contains(id))
            .collect();
        let button = |glyph: Bytes, act: Box<dyn Fn(&Engine, &[EpisodeId])>, on: &[EpisodeId]| {
            let (engine, on) = (engine.clone(), on.to_vec());
            icon_button(glyph, colors.text, move || {
                picking.set(vec![]);
                act(&engine, &on);
            })
        };
        rect()
            .layer(Layer::Overlay)
            .position(Position::new_absolute().bottom(8.).left(0.))
            .width(Size::fill())
            .padding((0., 12.))
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .height(Size::px(52.))
                    .content(Content::flex())
                    .cross_align(Alignment::center())
                    .padding((0., 8.))
                    .corner_radius(14.)
                    .background(colors.raised)
                    .child(icon_button(icons::close(), colors.text, move || {
                        picking.set(vec![])
                    }))
                    .child(
                        line(self.picked.len().to_string(), 15., colors.text).width(Size::flex(1.)),
                    )
                    .child(
                        rect()
                            .padding((9., 10.))
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |_| picking.set(below.clone()))
                            .child(line("All below", 14., accent())),
                    )
                    .child(button(
                        if queued {
                            icons::unqueue()
                        } else {
                            icons::enqueue()
                        },
                        Box::new(move |engine, ids| {
                            engine.change(|library| {
                                if queued {
                                    library.unqueue_all(ids)
                                } else {
                                    library.enqueue_all(ids)
                                }
                            })
                        }),
                        &self.picked,
                    ))
                    .maybe(!missing.is_empty(), |el| {
                        el.child(button(
                            icons::download(),
                            Box::new(move |engine, ids| ask_to_download(engine, asking, ids)),
                            &missing,
                        ))
                    })
                    .child(button(
                        if hidden {
                            icons::eye()
                        } else {
                            icons::eye_off()
                        },
                        Box::new(move |engine, ids| {
                            engine.change(|library| library.set_hidden(ids, !hidden))
                        }),
                        &self.picked,
                    ))
                    .child(button(
                        if played {
                            icons::undo()
                        } else {
                            icons::check()
                        },
                        Box::new(move |engine, ids| engine.set_all_played(ids, !played)),
                        &self.picked,
                    )),
            )
    }
}

/// Downloads episodes, asking first if there is no Wi-Fi.
pub fn ask_to_download(engine: &Engine, mut asking: State<Vec<EpisodeId>>, ids: &[EpisodeId]) {
    if engine.on_wifi() {
        for id in ids {
            engine.act(*id, |engine, id| engine.download(id));
        }
    } else {
        asking.set(ids.to_vec());
    }
}

#[derive(PartialEq)]
struct EpisodeRow {
    view: EpisodeView,
    kind: ListKind,
    /// None while no episode is.
    picked: Option<bool>,
    swiping: State<Option<Swiping>>,
}

impl Component for EpisodeRow {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let wide = use_wide();
        let id = self.view.episode.id;
        let unseen = !self.view.episode.seen && self.kind != ListKind::Inbox;
        let stars = engine.library().settings().favorite_episodes;
        let current = use_consume::<Current>().0;
        let is_current = use_memo(move || current.read().0 == Some(id));
        let title = label()
            .font_size(14.)
            .color(if self.kind == ListKind::Queue && *is_current.read() {
                accent()
            } else if self.view.episode.played {
                colors.dim
            } else {
                colors.text
            })
            .max_lines(if wide { 1 } else { 2 })
            .text_overflow(TextOverflow::Ellipsis)
            .text(self.view.episode.title.clone());
        let with_podcast = self.kind != ListKind::Podcast;
        let detail = |text: String, size: f32| {
            line(text, size, colors.dim).maybe(unseen, |el| el.color(accent()))
        };
        let buttons = Buttons {
            view: self.view.clone(),
            kind: self.kind,
        };
        let picked = self.picked;
        let actions = move || match picked {
            None => buttons.clone().into_element(),
            Some(picked) => {
                let (glyph, color) = if picked {
                    (icons::done(), accent())
                } else {
                    (icons::circle(), colors.dim)
                };
                rect()
                    .width(Size::px(BUTTON))
                    .height(Size::px(BUTTON))
                    .center()
                    .child(icon(glyph, 20., color))
                    .into_element()
            }
        };
        let mut picking = use_consume::<Picked>().0;
        let pick = move || {
            if picked.is_none() {
                picking.set(vec![id]);
            } else if picked == Some(true) {
                picking.write().retain(|other| *other != id);
            } else {
                picking.write().push(id);
            }
        };
        let can_pick = !is_preview(self.view.episode.podcast.0);
        let mut holding = use_state(|| None::<(f64, f64)>);
        let mut held = use_state(|| false);
        let mut holds = use_state(|| 0u32);
        let mut swiping = self.swiping;
        let by = use_memo(move || {
            let swipe = swiping.read().filter(|swipe| swipe.episode == id);
            swipe.and_then(|swipe| swipe.by)
        });
        use_drop(move || {
            if swiping.peek().is_some_and(|swipe| swipe.episode == id) {
                swiping.set(None);
            }
        });
        let by = *by.read();
        let mut swipes = engine.library().settings().swipes;
        let swipe = *swipe_of(&mut swipes, self.kind);
        let left = shown(swipe.left, &self.view, stars, can_pick);
        let right = shown(swipe.right, &self.view, stars, can_pick);
        let (can_left, can_right) = (left.is_some(), right.is_some());
        let under = by.filter(|by| *by != 0.).and_then(|by| {
            let (glyph, text) = if by > 0. { right } else { left }?;
            let is_enough = by.abs() >= ENOUGH;
            let (background, color) = if is_enough {
                (accent(), Color::WHITE)
            } else {
                (colors.raised, colors.text)
            };
            Some(
                rect()
                    .key("under")
                    .position(Position::new_absolute().top(0.).left(0.))
                    .expanded()
                    .main_align(Alignment::center())
                    .cross_align(if by > 0. {
                        Alignment::start()
                    } else {
                        Alignment::end()
                    })
                    .padding((0., 12.))
                    .background(background)
                    .child(
                        rect()
                            .width(Size::px(74.))
                            .center()
                            .spacing(4.)
                            .child(icon(glyph, 22., color))
                            .child(line(text, 11., color)),
                    ),
            )
        });
        let (swiper, swiped) = (engine.clone(), self.view.clone());
        let asking = use_consume::<Asking>().0;
        let on_down = move |e: Event<PointerEventData>| {
            held.set_if_modified(false);
            if e.data().is_primary() && picked.is_none() && swiping.peek().is_none() {
                let at = e.global_location();
                swiping.set(Some(Swiping {
                    episode: id,
                    finger: finger(&e),
                    from: (at.x, at.y),
                    by: None,
                    can_left,
                    can_right,
                }));
            }
            if !can_pick {
                return;
            }
            if let PointerEventData::Mouse(mouse) = e.data()
                && mouse.button == Some(MouseButton::Right)
            {
                return pick.clone()();
            }
            if !e.data().is_primary() || picked.is_some() {
                return;
            }
            let at = e.global_location();
            holding.set(Some((at.x, at.y)));
            *holds.write() += 1;
            let this = *holds.peek();
            spawn(async move {
                async_io::Timer::after(HOLD).await;
                let is_swiped = swiping.peek().is_some_and(|swipe| swipe.by.is_some());
                if holding.peek().is_some() && *holds.peek() == this && !is_swiped {
                    holding.set(None);
                    held.set(true);
                    picking.set(vec![id]);
                }
            });
        };
        let texts = rect().width(Size::flex(1.));
        let texts = if wide {
            texts
                .spacing(3.)
                .child(title)
                .child(detail(summary(&self.view, with_podcast, stars), 12.))
        } else {
            texts.child(title).child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::flex(1.))
                            .maybe_child(
                                with_podcast.then(|| detail(self.view.podcast.clone(), 11.)),
                            )
                            .child(detail(summary(&self.view, false, stars), 11.)),
                    )
                    .child(actions()),
            )
        };
        let row = rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .cross_align(Alignment::center())
            .spacing(10.)
            .child(cover(&engine, self.view.cover.as_deref(), COVER))
            .child(texts)
            .maybe_child(wide.then(actions));
        let row = rect()
            .expanded()
            .main_align(Alignment::center())
            .padding((
                0.,
                12.,
                0.,
                if self.kind == ListKind::Queue {
                    0.
                } else {
                    20.
                },
            ))
            .cursor(CursorIcon::Pointer)
            .maybe(by.is_some(), |el| el.background(colors.background))
            .maybe(picked == Some(true), |el| {
                el.background(accent().with_a(24))
            })
            .on_pointer_down(on_down)
            .on_capture_global_pointer_move(move |e: Event<PointerEventData>| {
                let from = *holding.peek();
                let at = e.global_location();
                if from.is_some_and(|(x, y)| (at.x - x).hypot(at.y - y) > STRAY) {
                    holding.set(None);
                }
            })
            .on_capture_global_pointer_up(move |e: Event<PointerEventData>| {
                holding.set_if_modified(None);
                let ended = *swiping.peek();
                let ours = ended.filter(|s| s.episode == id && s.finger == finger(&e));
                let Some(ended) = ours else {
                    return;
                };
                swiping.set(None);
                let Some(by) = ended.by else {
                    return;
                };
                e.prevent_default();
                if by.abs() >= ENOUGH {
                    let action = if by > 0. { swipe.right } else { swipe.left };
                    perform(action, &swiped, &swiper, asking, picking);
                }
            })
            .on_touch_cancel(move |_| {
                holding.set_if_modified(None);
                if swiping.peek().is_some_and(|swipe| swipe.episode == id) {
                    swiping.set(None);
                }
            })
            .on_press(move |_| {
                if *held.peek() {
                    held.set(false);
                } else if picked.is_some() {
                    pick.clone()();
                } else {
                    open(Route::Episode { id: id.0 });
                }
            })
            .child(row);
        rect()
            .expanded()
            .overflow(Overflow::Clip)
            .maybe_child(under)
            .child(
                rect()
                    .key("over")
                    .expanded()
                    .offset_x(by.unwrap_or(0.) as f32)
                    .child(row),
            )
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
    if view.hidden {
        parts.push("Hidden".into());
    }
    if (view.download.as_ref()).is_some_and(|d| d.state == DownloadState::Waiting) {
        parts.push("Queued for Wi-Fi".into());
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

#[derive(Clone, PartialEq)]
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
            round_button(glyph, BUTTON, colors.dim, Color::TRANSPARENT, move || {
                act(&engine, id)
            })
            .into_element()
        };
        let mut buttons = vec![];
        match self.kind {
            ListKind::Queue => buttons.push(act(icons::close(), |engine, id| {
                engine.change(|library| library.unqueue(id))
            })),
            ListKind::Inbox => buttons.push(act(icons::check(), |engine, id| {
                engine.change(|library| library.see(id))
            })),
            _ => {}
        }
        if self.kind != ListKind::Queue {
            buttons.push(
                QueueButton {
                    view: self.view.clone(),
                    size: BUTTON,
                }
                .into_element(),
            );
        }
        if !self.view.is_local() {
            buttons.push(
                DownloadButton {
                    view: self.view.clone(),
                    size: BUTTON,
                    labeled: false,
                }
                .into_element(),
            );
        }
        let failed = (self.view.download.as_ref())
            .is_some_and(|d| matches!(d.state, DownloadState::Failed { .. }));
        if self.kind == ListKind::Downloads && failed {
            buttons.push(act(icons::trash(), |engine, id| engine.remove_download(id)));
        }
        buttons.push(
            PlayButton {
                view: self.view.clone(),
                size: BUTTON,
                labeled: false,
            }
            .into_element(),
        );
        rect()
            .horizontal()
            .cross_align(Alignment::center())
            .children(buttons)
    }
}

#[derive(PartialEq)]
pub struct QueueButton {
    pub view: EpisodeView,
    pub size: f32,
}

impl Component for QueueButton {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let size = self.size;
        let (id, queued) = (self.view.episode.id, self.view.queued);
        let (glyph, color) = if queued {
            (icons::queued(), accent())
        } else {
            (icons::enqueue(), colors().dim)
        };
        round_button(glyph, size, color, Color::TRANSPARENT, move || {
            engine.act(id, move |engine, id| {
                engine.change(|library| {
                    if queued {
                        library.unqueue(id)
                    } else {
                        library.enqueue(id, false)
                    }
                })
            })
        })
    }
}

/// Downloads an episode, or deletes the file.
#[derive(PartialEq)]
pub struct DownloadButton {
    pub view: EpisodeView,
    pub size: f32,
    pub labeled: bool,
}

impl Component for DownloadButton {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let size = self.size;
        let colors = colors();
        let progress = use_consume::<Downloading>().0;
        let id = self.view.episode.id;
        let state = self.view.download.as_ref().map(|d| &d.state);
        let mut asking = use_consume::<Asking>().0;
        let download = {
            let engine = engine.clone();
            move || ask_to_download(&engine, asking, &[id])
        };
        match state {
            Some(DownloadState::Waiting) => round_button(
                icons::clock(),
                size,
                accent(),
                Color::TRANSPARENT,
                move || asking.set(vec![id]),
            ),
            Some(DownloadState::Pending) => {
                let text = match progress.read().get(&id) {
                    Some((size, Some(total))) => format!("{}%", size * 100 / (*total).max(1)),
                    Some((size, None)) => fmt::bytes(*size),
                    None => "…".into(),
                };
                rect()
                    .horizontal()
                    .cross_align(Alignment::center())
                    .child(line(text, 12., accent()))
                    .child(round_button(
                        icons::close(),
                        size,
                        accent(),
                        Color::TRANSPARENT,
                        move || engine.remove_download(id),
                    ))
            }
            Some(DownloadState::Done) if self.labeled => {
                text_button("Delete", false, move || engine.remove_download(id))
            }
            Some(DownloadState::Done) => round_button(
                icons::trash(),
                size,
                colors.dim,
                Color::TRANSPARENT,
                move || engine.remove_download(id),
            ),
            Some(DownloadState::Failed { .. }) => round_button(
                icons::warning(),
                size,
                colors.error,
                Color::TRANSPARENT,
                download,
            ),
            None if self.labeled => text_button("Download", false, download),
            None => round_button(
                icons::download(),
                size,
                colors.dim,
                Color::TRANSPARENT,
                download,
            ),
        }
    }
}

/// Plays an episode from its file, or streams it if there is none.
#[derive(PartialEq)]
pub struct PlayButton {
    pub view: EpisodeView,
    pub size: f32,
    pub labeled: bool,
}

impl Component for PlayButton {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let size = self.size;
        let (current, status) = *use_consume::<Current>().0.read();
        let id = self.view.episode.id;
        let is_current = current == Some(id);
        let running = is_current && matches!(status, Status::Playing | Status::Loading);
        if self.view.needs_download() && !running {
            return rect();
        }
        let (glyph, text) = if running {
            (icons::pause(), "Pause")
        } else if self.view.is_local() || self.view.is_downloaded() {
            (icons::play(), "Play")
        } else {
            (icons::stream(), "Stream")
        };
        let press = move || {
            engine.act(id, move |engine, id| {
                engine.player().send(if is_current {
                    Command::Toggle
                } else {
                    Command::Play(id)
                })
            })
        };
        if self.labeled {
            text_button(text, true, press)
        } else {
            round_button(glyph, size, accent(), accent().with_a(30), press)
        }
    }
}
