use freya::prelude::*;

use super::row::{ListKind, ask_to_download};
use crate::{
    downloads::DownloadState,
    engine::Engine,
    icons,
    library::EpisodeView,
    player::Command,
    state::{Swipe, SwipeAction, Swipes},
    store::EpisodeId,
    ui::*,
};

/// How far to swipe for something to happen, and the farthest a row goes.
pub const ENOUGH: f64 = 80.;
const FARTHEST: f64 = 140.;
/// How far sideways a pointer goes before it swipes, a bit before the list scrolls.
const START: f64 = 10.;

const ACTIONS: [(SwipeAction, &str); 11] = [
    (SwipeAction::Nothing, "Nothing"),
    (SwipeAction::Queue, "Queue or unqueue"),
    (SwipeAction::PlayNext, "Play next"),
    (SwipeAction::PlayLast, "Play last"),
    (SwipeAction::Play, "Play now"),
    (SwipeAction::Download, "Download or delete"),
    (SwipeAction::Played, "Played or unplayed"),
    (SwipeAction::Seen, "Take out of the inbox"),
    (SwipeAction::Favorite, "Favorite or not"),
    (SwipeAction::Hide, "Hide or unhide"),
    (SwipeAction::Select, "Select"),
];

const LISTS: [(ListKind, &str); 6] = [
    (ListKind::Inbox, "Inbox"),
    (ListKind::Podcast, "Podcast"),
    (ListKind::Episodes, "Episodes"),
    (ListKind::Queue, "Queue"),
    (ListKind::Downloads, "Downloads"),
    (ListKind::History, "History"),
];

/// A pointer on a row, which may swipe it.
#[derive(Clone, Copy, PartialEq)]
pub struct Swiping {
    pub episode: EpisodeId,
    pub finger: Option<u64>,
    pub from: (f64, f64),
    /// How far to the right the row is, once it is swiped.
    pub by: Option<f64>,
    pub can_left: bool,
    pub can_right: bool,
}

impl Swiping {
    /// Where the swipe is with the pointer there. None if it is something else, like scrolling.
    pub fn at(self, x: f64, y: f64) -> Option<Self> {
        let (dx, dy) = (x - self.from.0, y - self.from.1);
        if self.by.is_none() {
            let can = if dx < 0. {
                self.can_left
            } else {
                self.can_right
            };
            if dx.abs() <= START && dy.abs() <= START {
                return Some(self);
            }
            if !can || dx.abs() < dy.abs() * 1.2 {
                return None;
            }
        }
        let least = if self.can_left { -FARTHEST } else { 0. };
        let most = if self.can_right { FARTHEST } else { 0. };
        Some(Self {
            by: Some(dx.clamp(least, most)),
            ..self
        })
    }
}

pub fn swipe_of(swipes: &mut Swipes, kind: ListKind) -> &mut Swipe {
    match kind {
        ListKind::Inbox => &mut swipes.inbox,
        ListKind::Podcast => &mut swipes.podcast,
        ListKind::Episodes => &mut swipes.episodes,
        ListKind::Queue => &mut swipes.queue,
        ListKind::Downloads => &mut swipes.downloads,
        ListKind::History => &mut swipes.history,
    }
}

/// How an action looks for an episode, or None if it can do nothing with it.
pub fn shown(
    action: SwipeAction,
    view: &EpisodeView,
    stars: bool,
    can_pick: bool,
) -> Option<(Bytes, &'static str)> {
    Some(match action {
        SwipeAction::Nothing => return None,
        SwipeAction::Queue if view.queued => (icons::unqueue(), "Unqueue"),
        SwipeAction::Queue => (icons::enqueue(), "Queue"),
        SwipeAction::PlayNext => (icons::to_top(), "Play next"),
        SwipeAction::PlayLast => (icons::to_end(), "Play last"),
        SwipeAction::Play => (icons::play(), "Play"),
        SwipeAction::Download if view.is_local() => return None,
        SwipeAction::Download => match view.download.as_ref().map(|d| &d.state) {
            None | Some(DownloadState::Failed { .. }) => (icons::download(), "Download"),
            Some(DownloadState::Done) => (icons::trash(), "Delete"),
            Some(_) => (icons::close(), "Cancel"),
        },
        SwipeAction::Played if view.episode.played => (icons::undo(), "Unplayed"),
        SwipeAction::Played => (icons::check(), "Played"),
        SwipeAction::Seen if view.episode.seen => return None,
        SwipeAction::Seen => (icons::check(), "Dismiss"),
        SwipeAction::Favorite if !stars => return None,
        SwipeAction::Favorite if view.episode.favorite => (icons::star_off(), "Not favorite"),
        SwipeAction::Favorite => (icons::star(), "Favorite"),
        SwipeAction::Hide | SwipeAction::Select if !can_pick => return None,
        SwipeAction::Hide if view.hidden => (icons::eye(), "Unhide"),
        SwipeAction::Hide => (icons::eye_off(), "Hide"),
        SwipeAction::Select => (icons::select(), "Select"),
    })
}

pub fn perform(
    action: SwipeAction,
    view: &EpisodeView,
    engine: &Engine,
    asking: State<Vec<EpisodeId>>,
    mut picking: State<Vec<EpisodeId>>,
) {
    let id = view.episode.id;
    let (queued, played, favorite) = (view.queued, view.episode.played, view.episode.favorite);
    match action {
        SwipeAction::Nothing => {}
        SwipeAction::Queue => engine.act(id, move |engine, id| {
            engine.change(|library| {
                if queued {
                    library.unqueue(id)
                } else {
                    library.enqueue(id, false)
                }
            })
        }),
        SwipeAction::PlayNext => engine.act(id, |engine, id| {
            engine.change(|library| library.enqueue(id, true))
        }),
        SwipeAction::PlayLast => engine.act(id, |engine, id| {
            engine.change(|library| library.enqueue(id, false))
        }),
        SwipeAction::Play if view.needs_download() => {
            engine.notice("It has to be downloaded first", true)
        }
        SwipeAction::Play => engine.act(id, |engine, id| engine.player().send(Command::Play(id))),
        SwipeAction::Download => match view.download.as_ref().map(|d| &d.state) {
            None | Some(DownloadState::Failed { .. }) => ask_to_download(engine, asking, &[id]),
            Some(_) => engine.remove_download(id),
        },
        SwipeAction::Played => {
            engine.act(id, move |engine, id| engine.set_played(id, !played));
        }
        SwipeAction::Seen => engine.act(id, |engine, id| engine.change(|library| library.see(id))),
        SwipeAction::Favorite => engine.act(id, move |engine, id| {
            engine.change(|library| library.change_episode(id, |e| e.favorite = !favorite))
        }),
        SwipeAction::Hide => {
            engine.change(|library| library.set_hidden(&[id], !view.hidden));
        }
        SwipeAction::Select => picking.set(vec![id]),
    }
}

/// What each swipe does in each list.
#[derive(PartialEq)]
pub struct SwipesScreen;

impl Component for SwipesScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let mut list = use_state(|| 0usize);
        let settings = engine.library().settings();
        let kind = LISTS[list()].0;
        let mut swipes = settings.swipes;
        let swipe = *swipe_of(&mut swipes, kind);
        let mut actions = ACTIONS.to_vec();
        actions.retain(|(action, _)| match action {
            SwipeAction::Seen => kind == ListKind::Inbox,
            SwipeAction::Favorite => settings.favorite_episodes,
            _ => true,
        });
        let names: Vec<_> = actions
            .iter()
            .map(|(action, name)| match action {
                SwipeAction::Queue if kind == ListKind::Queue => "Unqueue",
                _ => name,
            })
            .collect();
        let side = |title: &str, picked: SwipeAction, set: fn(&mut Swipe, SwipeAction)| {
            let (engine, actions) = (engine.clone(), actions.clone());
            let index = actions.iter().position(|(action, _)| *action == picked);
            choice(title, "", &names, index, move |i: usize| {
                let action = actions[i].0;
                engine.change(|library| {
                    library.change_settings(|s| set(swipe_of(&mut s.swipes, kind), action))
                })
            })
            .into_element()
        };
        let resetter = engine.clone();
        let content = vec![
            chips(&LISTS.map(|(_, name)| name), Some(list()), move |i| {
                list.set(i)
            })
            .into_element(),
            side("Swipe to the right", swipe.right, |s, action| {
                s.right = action
            }),
            side("Swipe to the left", swipe.left, |s, action| s.left = action),
            text_button("Reset every list", false, move || {
                resetter.change(|library| library.change_settings(|s| s.swipes = Swipes::default()))
            })
            .into_element(),
        ];
        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Swiping episodes", true, vec![]))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(page(content)),
            )
    }
}
