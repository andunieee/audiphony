use std::path::PathBuf;

use freya::{prelude::*, router::*};

use crate::{
    downloads::DownloadState,
    engine::{Engine, Notice},
    icons,
    player::{Command, PlayerState, Status},
    screens::*,
    store::EpisodeId,
    ui::*,
};

const SIDEBAR_FROM: f32 = 760.;
const CONTENT_WIDTH: f32 = 860.;
const TOAST_MS: u64 = 5_000;

#[cfg(target_os = "android")]
fn data_dir() -> PathBuf {
    crate::android::data_dir().unwrap_or_else(|| "audiphony".into())
}

#[cfg(not(target_os = "android"))]
fn data_dir() -> PathBuf {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    var("AUDIPHONY_HOME")
        .or_else(|| var("XDG_DATA_HOME").map(|dir| dir.join("audiphony")))
        .or_else(|| {
            let dir = cfg!(windows).then(|| var("LOCALAPPDATA")).flatten();
            dir.map(|dir| dir.join("audiphony-data"))
        })
        .or_else(|| var("HOME").map(|dir| dir.join(".local/share/audiphony")))
        .unwrap_or_else(|| "audiphony-data".into())
}

pub fn start_engine() -> Result<Engine, String> {
    #[cfg(target_os = "android")]
    let engine = crate::android::engine_in(&data_dir());
    #[cfg(not(target_os = "android"))]
    let engine = Engine::start(&data_dir());
    let engine = engine.map_err(|e| format!("{e:#}"))?;
    engine.keep_fresh();
    Ok(engine)
}

#[cfg(target_os = "android")]
use crate::android::use_dark;

#[cfg(not(target_os = "android"))]
fn use_dark() -> bool {
    let window = Platform::get().current_window();
    *window.preferred_theme.read() == PreferredTheme::Dark
}

pub fn app(engine: Result<Engine, String>) -> Element {
    let dark = use_dark();
    let tinted = {
        let engine = engine.clone();
        move |dark| {
            let mut theme = theme(dark);
            if let Ok(engine) = &engine {
                tint(&mut theme, engine.library().settings().accent);
            }
            theme
        }
    };
    let mut shown_theme = use_init_theme(|| tinted(dark));
    use_side_effect_with_deps(&dark, move |dark| {
        let theme = tinted(*dark);
        if shown_theme.peek().name != theme.name {
            shown_theme.set(theme);
        }
    });
    match engine {
        Ok(engine) => {
            use_app(engine);
            Router::<Route>::new(RouterConfig::default).into_element()
        }
        Err(error) => rect()
            .expanded()
            .theme_background()
            .child(empty(format!("Audiphony could not start: {error}")))
            .into_element(),
    }
}

/// Provides the engine and what it tells to the screens.
pub fn use_app(engine: Engine) {
    let refresh = use_state(|| 0u64);
    let downloading = use_state(Default::default);
    let playing = use_state(|| engine.player().state().borrow().clone());
    let current = use_state(|| current_of(&engine.player().state().borrow()));
    let wide = use_state(|| false);
    use_provide_context(move || Refresh(refresh));
    use_provide_context(move || Downloading(downloading));
    use_provide_context(move || Playing(playing));
    use_provide_context(move || Current(current));
    use_provide_context(move || Wide(wide));
    let asking = use_state(Vec::new);
    use_provide_context(move || Asking(asking));
    let asking_to_play = use_state(|| None);
    use_provide_context(move || AskingToPlay(asking_to_play));
    let picked = use_state(Vec::new);
    use_provide_context(move || Picked(picked));
    use_browsing();
    let shared = use_state(|| None);
    use_provide_context(move || Shared(shared));
    use_hook(|| {
        follow(engine.changes(), refresh);
        follow(engine.progress(), downloading);
        let mut states = engine.player().state();
        let (mut playing, mut current) = (playing, current);
        spawn(async move {
            while states.changed().await.is_ok() {
                let state = states.borrow_and_update().clone();
                current.set_if_modified(current_of(&state));
                playing.set_if_modified(state);
            }
        });
    });
    use_provide_context(move || engine);
}

fn current_of(state: &PlayerState) -> (Option<crate::store::EpisodeId>, crate::player::Status) {
    (state.now.as_ref().map(|now| now.episode), state.status)
}

fn follow<T: Clone + PartialEq + 'static>(
    mut from: tokio::sync::watch::Receiver<T>,
    mut to: State<T>,
) {
    spawn(async move {
        loop {
            let value = from.borrow_and_update().clone();
            to.set_if_modified(value);
            if from.changed().await.is_err() {
                return;
            }
        }
    });
}

#[derive(Routable, Clone, PartialEq)]
#[rustfmt::skip]
pub enum Route {
    #[layout(Shell)]
        #[route("/", InboxScreen)]
        Inbox,
        #[route("/podcasts", PodcastsScreen)]
        Podcasts,
        #[route("/podcasts/archived", ArchivedScreen)]
        Archived,
        #[route("/podcasts/add", AddScreen)]
        Add,
        #[route("/episodes", EpisodesScreen)]
        Episodes,
        #[route("/podcast/:id", PodcastScreen)]
        Podcast { id: u64 },
        #[route("/episode/:id", EpisodeScreen)]
        Episode { id: u64 },
        #[route("/queue", QueueScreen)]
        Queue,
        #[route("/player", PlayerScreen)]
        Player,
        #[route("/settings", SettingsScreen)]
        Settings,
        #[route("/settings/swipes", SwipesScreen)]
        Swipes,
        #[route("/settings/log", LogScreen)]
        Log,
}

const TABS: [(Route, &str, fn() -> Bytes); 4] = [
    (Route::Inbox, "Inbox", icons::inbox),
    (Route::Podcasts, "Podcasts", icons::podcast),
    (Route::Queue, "Queue", icons::queue),
    (Route::Episodes, "Episodes", icons::episodes),
];

impl Route {
    fn tab(&self) -> Option<Route> {
        match self {
            Route::Archived | Route::Add | Route::Podcast { .. } => Some(Route::Podcasts),
            Route::Episode { .. }
            | Route::Player
            | Route::Settings
            | Route::Swipes
            | Route::Log => None,
            tab => Some(tab.clone()),
        }
    }
}

/// Opens a screen over this one, unless it is this one.
pub fn open(route: Route) {
    let router = RouterContext::get();
    if router.current::<Route>() != route {
        router.push(route);
    }
}

fn go(route: Route) {
    let router = RouterContext::get();
    if router.current::<Route>() != route {
        router.replace(route);
    }
}

fn back() {
    let router = RouterContext::get();
    if router.can_go_back() {
        router.go_back();
    } else if router.current::<Route>() != Route::Inbox {
        router.replace(Route::Inbox);
    } else {
        #[cfg(target_os = "android")]
        crate::android::call_activity(jni::jni_str!("leave"));
    }
}

#[derive(PartialEq)]
struct Shell;

impl Component for Shell {
    fn render(&self) -> impl IntoElement {
        let colors = colors();
        let insets = crate::insets::use_insets();
        let mut wide_state = use_consume::<Wide>().0;
        let wide = wide_state();
        let route = use_route::<Route>();
        let mut asking = use_consume::<Asking>().0;
        let mut asking_to_play = use_consume::<AskingToPlay>().0;
        let mut picked = use_consume::<Picked>().0;
        use_side_effect_with_deps(&route, move |_| {
            if !picked.peek().is_empty() {
                picked.set(vec![]);
            }
        });
        let engine = use_engine();
        let mut to_open = use_consume::<Shared>().0;
        use_hook(|| {
            let mut shared = engine.shared();
            spawn(async move {
                loop {
                    let text = shared.borrow_and_update().clone();
                    if text.is_some() {
                        to_open.set(text);
                        open(Route::Add);
                    }
                    if shared.changed().await.is_err() {
                        return;
                    }
                }
            });
        });
        let (current, status) = *use_consume::<Current>().0.read();
        let playing = current.is_some();
        let running = matches!(status, Status::Playing | Status::Loading);

        let outlet = rect()
            .key("outlet")
            .width(if wide { Size::flex(1.) } else { Size::fill() })
            .height(if wide { Size::fill() } else { Size::flex(1.) })
            .cross_align(Alignment::center())
            .child(
                rect()
                    .width(Size::fill())
                    .max_width(Size::px(CONTENT_WIDTH))
                    .height(Size::fill())
                    .child(Outlet::<Route>::new()),
            )
            .child(Toast);
        let show_mini = playing && route != Route::Player;

        let root = rect()
            .native_router()
            .expanded()
            .content(Content::flex())
            .theme_background()
            .theme_color()
            .padding((insets.top, insets.right, insets.bottom, insets.left))
            .child(Tint)
            .child(DownloadDialog)
            .child(PlayDialog)
            .on_sized(move |e: Event<SizedEventData>| {
                wide_state.set_if_modified(e.area.width() >= SIDEBAR_FROM)
            })
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                let Key::Named(key) = &e.key else {
                    return;
                };
                // A native activity gets the media keys before the media session does.
                let command = match key {
                    NamedKey::BrowserBack if !asking.peek().is_empty() => {
                        return asking.set(vec![]);
                    }
                    NamedKey::BrowserBack if asking_to_play.peek().is_some() => {
                        return asking_to_play.set(None);
                    }
                    NamedKey::BrowserBack | NamedKey::Escape if !picked.peek().is_empty() => {
                        return picked.set(vec![]);
                    }
                    NamedKey::BrowserBack => return back(),
                    NamedKey::MediaPlayPause | NamedKey::HeadsetHook => Command::Toggle,
                    NamedKey::MediaPlay if !running => Command::Toggle,
                    NamedKey::MediaPause if running => Command::Toggle,
                    NamedKey::MediaTrackNext => Command::Next,
                    NamedKey::MediaStop => Command::Stop,
                    NamedKey::MediaRewind => Command::Back,
                    NamedKey::MediaFastForward => Command::Forward,
                    _ => return,
                };
                engine.player().send(command);
            });
        if wide {
            root.child(
                rect()
                    .key("body")
                    .horizontal()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .content(Content::flex())
                    .child(sidebar(&route, &colors))
                    .child(outlet),
            )
            .maybe(show_mini, |el| el.child(PlayerBar))
        } else {
            root.child(outlet)
                .maybe(show_mini, |el| el.child(MiniPlayer))
                .child(dock(&route, &colors))
        }
    }
}

fn sidebar(route: &Route, colors: &Colors) -> Rect {
    let row = |to: Route, text: &'static str, glyph: fn() -> Bytes| {
        let active = route.tab().as_ref() == Some(&to) || *route == to;
        let color = if active { accent() } else { colors.dim };
        rect()
            .key(text)
            .horizontal()
            .width(Size::fill())
            .padding((11., 12.))
            .spacing(12.)
            .cross_align(Alignment::center())
            .corner_radius(12.)
            .maybe(active, |el| el.background(accent().with_a(30)))
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| go(to.clone()))
            .child(icon(glyph(), 20., color))
            .child(line(
                text,
                15.,
                if active { colors.text } else { colors.dim },
            ))
    };
    rect()
        .key("nav")
        .width(Size::px(208.))
        .height(Size::fill())
        .content(Content::flex())
        .padding(14.)
        .spacing(4.)
        .background(colors.surface)
        .child(
            rect()
                .horizontal()
                .cross_align(Alignment::center())
                .spacing(10.)
                .margin((4., 12., 16., 10.))
                .child(logo(28.))
                .child(line("Audiphony", 21., colors.text).font_weight(FontWeight::EXTRA_BOLD)),
        )
        .children(
            TABS.into_iter()
                .map(|(to, text, glyph)| row(to, text, glyph).into_element()),
        )
        .child(rect().height(Size::flex(1.)))
        .child(row(Route::Settings, "Settings", icons::settings))
}

fn dock(route: &Route, colors: &Colors) -> Rect {
    let tab = route.tab();
    rect()
        .key("nav")
        .horizontal()
        .width(Size::fill())
        .height(Size::px(62.))
        .content(Content::flex())
        .background(colors.surface)
        .children(TABS.into_iter().map(|(to, text, glyph)| {
            let color = if tab.as_ref() == Some(&to) {
                accent()
            } else {
                colors.dim
            };
            rect()
                .key(text)
                .width(Size::flex(1.))
                .height(Size::fill())
                .center()
                .spacing(4.)
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| go(to.clone()))
                .child(icon(glyph(), 22., color))
                .child(line(text, 11., color))
                .into_element()
        }))
}

fn now_playing(engine: &Engine, player: &PlayerState, colors: &Colors, size: f32) -> Rect {
    let now = player.now.as_ref();
    let (text, color) = match &player.error {
        Some(error) => (error.clone(), colors.error),
        None => (player.subtitle(), colors.dim),
    };
    rect()
        .horizontal()
        .width(Size::flex(1.))
        .content(Content::flex())
        .cross_align(Alignment::center())
        .spacing(10.)
        .cursor(CursorIcon::Pointer)
        .on_press(|_| open(Route::Player))
        .child(cover(engine, now.and_then(|n| n.cover.as_deref()), size))
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(2.)
                .child(line(
                    now.map(|n| n.title.clone()).unwrap_or_default(),
                    14.,
                    colors.text,
                ))
                .child(line(text, 12., color)),
        )
}

/// What plays, over the bottom bar.
#[derive(PartialEq)]
struct MiniPlayer;

impl Component for MiniPlayer {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let player = use_consume::<Playing>().0;
        let player = player.read();
        let done = player.position_ms as f32 / player.duration_ms.unwrap_or(0).max(1) as f32;
        rect()
            .width(Size::fill())
            .background(colors.surface)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(2.))
                    .background(colors.border)
                    .child(
                        rect()
                            .width(Size::percent(done.clamp(0., 1.) * 100.))
                            .height(Size::px(2.))
                            .background(accent()),
                    ),
            )
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .height(Size::px(60.))
                    .content(Content::flex())
                    .cross_align(Alignment::center())
                    .padding((0., 12.))
                    .spacing(8.)
                    .child(now_playing(&engine, &player, &colors, 44.))
                    .child(speed_button(&engine, &player))
                    .child(ToggleButton { size: 42. }),
            )
    }
}

/// What plays, at the bottom of wide windows.
#[derive(PartialEq)]
struct PlayerBar;

impl Component for PlayerBar {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let player = use_consume::<Playing>().0;
        let player = player.read();
        rect()
            .horizontal()
            .width(Size::fill())
            .height(Size::px(76.))
            .content(Content::flex())
            .cross_align(Alignment::center())
            .padding((0., 16.))
            .spacing(14.)
            .background(colors.surface)
            .child(now_playing(&engine, &player, &colors, 52.))
            .child(SkipButton {
                back: true,
                size: 42.,
            })
            .child(ToggleButton { size: 46. })
            .child(SkipButton {
                back: false,
                size: 42.,
            })
            .child(command_button(&engine, icons::next(), 38., || {
                Command::Next
            }))
            .child(speed_button(&engine, &player))
            .child(rect().width(Size::flex(1.2)).child(SeekBar))
    }
}

/// Keeps the colors, and the icon on Android, as the settings say.
#[derive(PartialEq)]
struct Tint;

impl Component for Tint {
    fn render(&self) -> impl IntoElement {
        let accent = use_library().library().settings().accent;
        let mut theme = use_theme();
        use_side_effect_with_deps(&accent, move |accent| {
            tint(&mut theme.write(), *accent);
            #[cfg(target_os = "android")]
            crate::android::set_icon(&format!("{accent:?}"));
        });
        rect()
    }
}

/// Asks whether to download now or on Wi-Fi.
#[derive(PartialEq)]
struct DownloadDialog;

impl Component for DownloadDialog {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let mut asking = use_consume::<Asking>().0;
        let ids = asking.read().clone();
        let waiting = ids.iter().all(|id| {
            let download = engine.library().download(*id);
            download.is_some_and(|d| d.state == DownloadState::Waiting)
        });
        let button = |text: &str, primary: bool, act: fn(&Engine, EpisodeId)| {
            let (engine, ids) = (engine.clone(), ids.clone());
            text_button(text, primary, move || {
                asking.set(vec![]);
                ids.iter().for_each(|id| engine.act(*id, act));
            })
        };
        Popup::new()
            .width(Size::px(320.))
            .background(colors.surface)
            .color(colors.text)
            .on_close_request(move |_| asking.set(vec![]))
            .maybe(!ids.is_empty(), |popup| {
                let (title, text, other) = if waiting {
                    (
                        "Queued for Wi-Fi",
                        "The download starts once you are on Wi-Fi.",
                        button("Cancel", false, |engine, id| engine.remove_download(id)),
                    )
                } else {
                    (
                        "Not on Wi-Fi",
                        "Download now anyway, or once you are on Wi-Fi?",
                        button("Queue for Wi-Fi", false, |engine, id| {
                            engine.download_on_wifi(id)
                        }),
                    )
                };
                popup
                    .child(PopupTitle::new(title.to_owned()))
                    .child(
                        PopupContent::new()
                            .child(label().font_size(14.).color(colors.dim).text(text)),
                    )
                    .child(PopupButtons::new().child(other).child(button(
                        "Download now",
                        true,
                        |engine, id| engine.download(id),
                    )))
            })
    }
}

/// Asks whether to download an episode without Wi-Fi to play it, or to stream it.
#[derive(PartialEq)]
struct PlayDialog;

impl Component for PlayDialog {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let mut asking = use_consume::<AskingToPlay>().0;
        let asked = *asking.read();
        let can_stream = asked
            .and_then(|(id, _)| loaded(engine.episode(id)))
            .is_some_and(|view| view.can_stream());
        Popup::new()
            .width(Size::px(320.))
            .background(colors.surface)
            .color(colors.text)
            .on_close_request(move |_| asking.set(None))
            .map(asked, |popup, (id, from)| {
                let downloader = engine.clone();
                let download = text_button("Download now", true, move || {
                    asking.set(None);
                    downloader.act(id, move |engine, id| {
                        engine.download(id);
                        play_as(engine, Command::Play(id), from);
                    });
                });
                let streamer = engine.clone();
                let other = if can_stream {
                    text_button("Stream", false, move || {
                        asking.set(None);
                        streamer.act(id, move |engine, id| {
                            play_as(engine, Command::Stream(id), from)
                        });
                    })
                } else {
                    text_button("Cancel", false, move || asking.set(None))
                };
                let text = if can_stream {
                    "Download it now to play it, or stream it?"
                } else {
                    "Download it now anyway to play it?"
                };
                popup
                    .child(PopupTitle::new("Not on Wi-Fi".to_owned()))
                    .child(
                        PopupContent::new()
                            .child(label().font_size(14.).color(colors.dim).text(text)),
                    )
                    .child(PopupButtons::new().child(other).child(download))
            })
    }
}

/// What the user should know, for a few seconds.
#[derive(PartialEq)]
struct Toast;

impl Component for Toast {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let colors = colors();
        let mut shown = use_state(|| None::<(u64, Notice)>);
        use_hook(|| {
            let mut notices = engine.notices();
            spawn(async move {
                let mut id = 0;
                loop {
                    use tokio::sync::broadcast::error::RecvError;
                    let notice = match notices.recv().await {
                        Ok(notice) => notice,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => return,
                    };
                    id += 1;
                    let this = id;
                    shown.set(Some((this, notice)));
                    spawn(async move {
                        async_io::Timer::after(std::time::Duration::from_millis(TOAST_MS)).await;
                        if shown.peek().as_ref().is_some_and(|(id, _)| *id == this) {
                            shown.set(None);
                        }
                    });
                }
            });
        });
        let notice = shown.read().as_ref().map(|(_, notice)| notice.clone());
        rect()
            .layer(Layer::Overlay)
            .position(Position::new_absolute().bottom(16.).left(0.))
            .width(Size::fill())
            .padding((0., 16.))
            .map(notice, |el, notice| {
                let (background, color) = if notice.is_error {
                    (colors.error, Color::WHITE)
                } else {
                    (colors.raised, colors.text)
                };
                el.child(
                    rect()
                        .width(Size::fill())
                        .padding(14.)
                        .corner_radius(12.)
                        .background(background)
                        .on_press(move |_| shown.set(None))
                        .child(label().font_size(14.).color(color).text(notice.text)),
                )
            })
    }
}
