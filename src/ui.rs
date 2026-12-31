use std::time::Duration;

use freya::{prelude::*, router::RouterContext};

use crate::{
    app::Route,
    downloads::DownloadState,
    engine::{Engine, Progress},
    fmt, icons,
    player::{Command, PlayerState, Status},
    state::Accent,
    store::EpisodeId,
};

pub const SPEED_MIN: u16 = 50;
pub const SPEED_MAX: u16 = 300;
const SPEED_STEP: u16 = 5;

#[derive(Clone, PartialEq)]
pub struct Colors {
    pub background: Color,
    pub surface: Color,
    pub raised: Color,
    pub border: Color,
    pub text: Color,
    pub dim: Color,
    pub error: Color,
}

pub fn theme(dark: bool) -> Theme {
    let mut theme = if dark { dark_theme() } else { light_theme() };
    theme.name = if dark { "dark" } else { "light" };
    let colors = if dark {
        [
            (ColorRole::Background, Color::from_rgb(17, 19, 24)),
            (ColorRole::SurfaceSecondary, Color::from_rgb(27, 30, 37)),
            (ColorRole::SurfacePrimary, Color::from_rgb(42, 46, 56)),
            (ColorRole::Border, Color::from_rgb(44, 48, 58)),
            (ColorRole::TextPrimary, Color::from_rgb(238, 240, 244)),
            (ColorRole::TextSecondary, Color::from_rgb(152, 159, 173)),
            (ColorRole::Error, Color::from_rgb(242, 104, 104)),
        ]
    } else {
        [
            (ColorRole::Background, Color::from_rgb(250, 249, 247)),
            (ColorRole::SurfaceSecondary, Color::from_rgb(240, 237, 233)),
            (ColorRole::SurfacePrimary, Color::from_rgb(226, 222, 216)),
            (ColorRole::Border, Color::from_rgb(222, 218, 212)),
            (ColorRole::TextPrimary, Color::from_rgb(29, 30, 34)),
            (ColorRole::TextSecondary, Color::from_rgb(104, 106, 114)),
            (ColorRole::Error, Color::from_rgb(196, 44, 52)),
        ]
    };
    for (role, color) in colors {
        theme.set_var(role.key(), color);
    }
    tint(&mut theme, Accent::default());
    theme
}

pub const ACCENTS: [(Accent, &str, Color); 6] = [
    (Accent::Orange, "Orange", Color::from_rgb(240, 128, 60)),
    (Accent::Pink, "Pink", Color::from_rgb(226, 92, 146)),
    (Accent::Purple, "Purple", Color::from_rgb(148, 110, 232)),
    (Accent::Blue, "Blue", Color::from_rgb(72, 136, 236)),
    (Accent::Teal, "Teal", Color::from_rgb(28, 160, 164)),
    (Accent::Green, "Green", Color::from_rgb(64, 162, 98)),
];

pub fn tint(theme: &mut Theme, accent: Accent) {
    let found = ACCENTS.iter().find(|(other, ..)| *other == accent);
    let color = found.unwrap_or(&ACCENTS[0]).2;
    for role in [
        ColorRole::Primary,
        ColorRole::Focus,
        ColorRole::BorderFocus,
        ColorRole::TextHighlight,
    ] {
        theme.set_var(role.key(), color);
    }
}

pub fn accent() -> Color {
    get_theme_or_default().read().color(ColorRole::Primary)
}

pub fn colors() -> Colors {
    let theme = get_theme_or_default();
    let theme = theme.read();
    Colors {
        background: theme.color(ColorRole::Background),
        surface: theme.color(ColorRole::SurfaceSecondary),
        raised: theme.color(ColorRole::SurfacePrimary),
        border: theme.color(ColorRole::Border),
        text: theme.color(ColorRole::TextPrimary),
        dim: theme.color(ColorRole::TextSecondary),
        error: theme.color(ColorRole::Error),
    }
}

/// Bumped when the library changes.
#[derive(Clone, Copy, PartialEq)]
pub struct Refresh(pub State<u64>);

#[derive(Clone, Copy, PartialEq)]
pub struct Downloading(pub State<Progress>);

#[derive(Clone, Copy, PartialEq)]
pub struct Playing(pub State<PlayerState>);

/// What plays and how, without the position, which changes all the time.
#[derive(Clone, Copy, PartialEq)]
pub struct Current(pub State<(Option<EpisodeId>, Status)>);

/// The episodes to ask how to download.
#[derive(Clone, Copy, PartialEq)]
pub struct Asking(pub State<Vec<EpisodeId>>);

/// The episode to ask how to play, and from where.
#[derive(Clone, Copy, PartialEq)]
pub struct AskingToPlay(pub State<Option<(EpisodeId, Option<u64>)>>);

/// Plays episodes, asking first if one is neither here nor to be had over Wi-Fi.
#[derive(Clone, PartialEq)]
pub struct Play {
    engine: Engine,
    asking: State<Option<(EpisodeId, Option<u64>)>>,
}

pub fn use_play() -> Play {
    Play {
        engine: use_engine(),
        asking: use_consume::<AskingToPlay>().0,
    }
}

impl Play {
    pub fn start(&self, id: EpisodeId, from: Option<u64>) {
        if self.has_to_ask(id) {
            let mut asking = self.asking;
            asking.set(Some((id, from)));
        } else {
            self.engine.act(id, move |engine, id| {
                play_as(engine, Command::Play(id), from)
            });
        }
    }

    pub fn toggle(&self) {
        let state = self.engine.player().state().borrow().clone();
        match state.now {
            Some(now) if !state.running() && !state.streaming => self.start(now.episode, None),
            _ => self.engine.player().send(Command::Toggle),
        }
    }

    fn has_to_ask(&self, id: EpisodeId) -> bool {
        let Some(view) = loaded(self.engine.episode(id)) else {
            return false;
        };
        let is_coming = (view.download.as_ref())
            .is_some_and(|d| matches!(d.state, DownloadState::Done | DownloadState::Pending));
        let streams = self.engine.library().settings().stream && view.can_stream();
        !self.engine.on_wifi() && !view.is_local() && !is_coming && !streams
    }
}

pub fn play_as(engine: &Engine, command: Command, from: Option<u64>) {
    engine.player().send(command);
    if let Some(ms) = from {
        engine.player().send(Command::SeekTo(ms));
    }
}

/// The episodes picked in a list to do something with them all.
#[derive(Clone, Copy, PartialEq)]
pub struct Picked(pub State<Vec<EpisodeId>>);

/// What another app gave, for the screen that opens it.
#[derive(Clone, Copy, PartialEq)]
pub struct Shared(pub State<Option<String>>);

/// The window is wide enough for the sidebar.
#[derive(Clone, Copy, PartialEq)]
pub struct Wide(pub State<bool>);

pub fn use_engine() -> Engine {
    use_consume::<Engine>()
}

/// The engine, for a component that shows the library: it renders again when that changes.
pub fn use_library() -> Engine {
    let _ = use_consume::<Refresh>().0.read();
    use_engine()
}

pub fn use_wide() -> bool {
    use_consume::<Wide>().0()
}

/// What `result` has, logging why if it has nothing.
pub fn loaded<T: Default>(result: anyhow::Result<T>) -> T {
    result
        .inspect_err(|e| log::error!("reading the library: {e:#}"))
        .unwrap_or_default()
}

pub fn icon(bytes: Bytes, size: f32, color: Color) -> SvgViewer {
    SvgViewer::new(bytes)
        .color(color)
        .width(Size::px(size))
        .height(Size::px(size))
}

/// How long to hold something for it to do something else.
pub const HOLD: Duration = Duration::from_millis(450);

pub fn round_button(
    glyph: Bytes,
    size: f32,
    color: Color,
    background: Color,
    mut on_press: impl FnMut() + 'static,
) -> Rect {
    rect()
        .width(Size::px(size))
        .height(Size::px(size))
        .corner_radius(size / 2.)
        .center()
        .background(background)
        .cursor(CursorIcon::Pointer)
        .on_press(move |e: Event<PressEventData>| {
            e.stop_propagation();
            on_press();
        })
        .child(icon(glyph, size * 0.52, color))
}

pub fn icon_button(glyph: Bytes, color: Color, on_press: impl FnMut() + 'static) -> Rect {
    round_button(glyph, 36., color, Color::TRANSPARENT, on_press)
}

pub fn text_button(
    text: impl Into<String>,
    primary: bool,
    mut on_press: impl FnMut() + 'static,
) -> Rect {
    let colors = colors();
    rect()
        .padding((9., 16.))
        .corner_radius(18.)
        .center()
        .background(if primary { accent() } else { colors.raised })
        .cursor(CursorIcon::Pointer)
        .on_press(move |e: Event<PressEventData>| {
            e.stop_propagation();
            on_press();
        })
        .child(
            label()
                .font_size(14.)
                .font_weight(FontWeight::BOLD)
                .max_lines(1)
                .color(if primary { Color::WHITE } else { colors.text })
                .text(text.into()),
        )
}

pub fn line(text: impl Into<String>, size: f32, color: Color) -> Label {
    label()
        .font_size(size)
        .color(color)
        .max_lines(1)
        .text_overflow(TextOverflow::Ellipsis)
        .text(text.into())
}

pub fn cover(engine: &Engine, url: Option<&str>, size: f32) -> Element {
    let colors = colors();
    let radius = (size * 0.14).min(18.);
    let empty = || {
        rect()
            .width(Size::px(size))
            .height(Size::px(size))
            .corner_radius(radius)
            .background(colors.raised)
            .center()
            .child(icon(icons::podcast(), size * 0.46, colors.dim))
            .into_element()
    };
    match engine.cover(url) {
        Some(path) => ImageViewer::new(path)
            .width(Size::px(size))
            .height(Size::px(size))
            .corner_radius(radius)
            .loading_placeholder(empty())
            .into_element(),
        None => empty(),
    }
}

pub fn logo(size: f32) -> ImageViewer {
    const LOGOS: [&[u8]; ACCENTS.len()] = [
        include_bytes!("../packaging/icons/128.png"),
        include_bytes!("../assets/logos/pink.png"),
        include_bytes!("../assets/logos/purple.png"),
        include_bytes!("../assets/logos/blue.png"),
        include_bytes!("../assets/logos/teal.png"),
        include_bytes!("../assets/logos/green.png"),
    ];
    let color = accent();
    let found = ACCENTS.iter().zip(LOGOS).find(|((.., c), _)| *c == color);
    let (name, image) = found.map_or((ACCENTS[0].1, LOGOS[0]), |((_, name, _), logo)| {
        (*name, logo)
    });
    ImageViewer::new((name, image))
        .width(Size::px(size))
        .height(Size::px(size))
}

/// The title of a screen, with a back button if it was opened over another, and buttons.
pub fn header(title: impl Into<String>, back: bool, buttons: Vec<Element>) -> Rect {
    let colors = colors();
    let branded = !use_wide() && !back;
    rect()
        .horizontal()
        .width(Size::fill())
        .height(Size::px(64.))
        .padding((0., 14., 0., 20.))
        .spacing(8.)
        .content(Content::flex())
        .cross_align(Alignment::center())
        .maybe(back, |el| {
            el.child(icon_button(icons::back(), colors.text, || {
                let router = RouterContext::get();
                if router.can_go_back() {
                    router.go_back();
                } else {
                    router.replace(Route::Inbox);
                }
            }))
        })
        .maybe(branded, |el| el.child(logo(30.)))
        .child(
            line(title, 24., colors.text)
                .font_weight(FontWeight::EXTRA_BOLD)
                .width(Size::flex(1.)),
        )
        .children(buttons)
}

pub fn empty(text: impl Into<String>) -> Rect {
    rect().expanded().center().padding(32.).child(
        label()
            .width(Size::fill())
            .font_size(15.)
            .color(colors().dim)
            .text_align(TextAlign::Center)
            .text(text.into()),
    )
}

/// What scrolls under a header.
pub fn page(children: Vec<Element>) -> ScrollView {
    ScrollView::new().child(
        rect()
            .width(Size::fill())
            .padding((4., 20., 24., 20.))
            .spacing(16.)
            .children(children),
    )
}

/// Choices side by side; `picked` is an index.
pub fn segmented(options: &[&str], picked: usize, on_pick: impl Into<EventHandler<usize>>) -> Rect {
    let colors = colors();
    let on_pick = on_pick.into();
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .padding(4.)
        .corner_radius(16.)
        .background(colors.surface)
        .children(options.iter().enumerate().map(|(i, text)| {
            let on_pick = on_pick.clone();
            let selected = i == picked;
            rect()
                .key(i)
                .width(Size::flex(1.))
                .padding(8.)
                .corner_radius(12.)
                .center()
                .maybe(selected, |el| el.background(colors.raised))
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| on_pick.call(i))
                .child(line(
                    *text,
                    14.,
                    if selected { colors.text } else { colors.dim },
                ))
                .into_element()
        }))
}

/// Choices that wrap into as many lines as they need.
pub fn chips(
    options: &[impl AsRef<str>],
    picked: Option<usize>,
    on_pick: impl Into<EventHandler<usize>>,
) -> Rect {
    let on_pick = on_pick.into();
    let chips = options.iter().enumerate().map(|(i, text)| {
        let on_pick = on_pick.clone();
        chip(text.as_ref(), picked == Some(i), move || on_pick.call(i))
            .key(i)
            .into_element()
    });
    wrapped(chips.collect())
}

/// Names in a line, one of them underlined.
pub fn tabs(names: &[&str], picked: usize, on_pick: impl Into<EventHandler<usize>>) -> Rect {
    let colors = colors();
    let on_pick = on_pick.into();
    rect()
        .horizontal()
        .width(Size::fill())
        .padding((0., 12., 8., 12.))
        .children(names.iter().enumerate().map(|(i, name)| {
            let on_pick = on_pick.clone();
            let (text, under) = if i == picked {
                (colors.text, accent())
            } else {
                (colors.dim, Color::TRANSPARENT)
            };
            rect()
                .key(i)
                .padding((6., 8.))
                .border(
                    Border::new()
                        .fill(under)
                        .width((0., 0., 2., 0.))
                        .alignment(BorderAlignment::Inner),
                )
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| on_pick.call(i))
                .child(line(*name, 14., text))
                .into_element()
        }))
}

pub fn wrapped(chips: Vec<Element>) -> Rect {
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::wrap_spacing(8.))
        .spacing(8.)
        .children(chips)
}

pub fn chip(text: &str, selected: bool, mut on_press: impl FnMut() + 'static) -> Rect {
    let colors = colors();
    rect()
        .padding((8., 14.))
        // Without it the last one of a line shrinks instead of going to the next.
        .min_width(Size::px(28. + 7.5 * text.chars().count() as f32))
        .center()
        .corner_radius(16.)
        .background(if selected { accent() } else { colors.raised })
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| on_press())
        .child(line(
            text,
            13.,
            if selected { Color::WHITE } else { colors.text },
        ))
}

/// A titled card with [chips].
pub fn choice(
    title: &str,
    detail: &str,
    options: &[&str],
    picked: Option<usize>,
    on_pick: impl Into<EventHandler<usize>>,
) -> Rect {
    let colors = colors();
    rect()
        .width(Size::fill())
        .padding(16.)
        .spacing(12.)
        .corner_radius(16.)
        .background(colors.surface)
        .child(titles(title, detail))
        .child(chips(options, picked, on_pick))
}

pub fn toggle(on: bool, on_change: impl Fn(bool) + 'static) -> Rect {
    let colors = colors();
    rect()
        .horizontal()
        .width(Size::px(46.))
        .height(Size::px(28.))
        .padding(4.)
        .corner_radius(14.)
        .main_align(if on {
            Alignment::end()
        } else {
            Alignment::start()
        })
        .background(if on { accent() } else { colors.raised })
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| on_change(!on))
        .child(
            rect()
                .width(Size::px(20.))
                .height(Size::px(20.))
                .corner_radius(10.)
                .background(if on { Color::WHITE } else { colors.dim }),
        )
}

const SKIPS: [u16; 9] = [5, 10, 15, 20, 30, 45, 60, 90, 120];

pub fn skip_stepper(secs: u16, on_change: impl Fn(u16) + Clone + 'static) -> Rect {
    let less = SKIPS.into_iter().rev().find(|s| *s < secs);
    let more = SKIPS.into_iter().find(|s| *s > secs);
    stepper(
        format!("{secs} s"),
        less.unwrap_or(secs),
        more.unwrap_or(secs),
        on_change,
    )
}

pub fn speed_stepper(speed: u16, on_change: impl Fn(u16) + Clone + 'static) -> Rect {
    stepper(
        fmt::speed(speed),
        speed.saturating_sub(SPEED_STEP).max(SPEED_MIN),
        (speed + SPEED_STEP).min(SPEED_MAX),
        on_change,
    )
}

fn stepper(text: String, less: u16, more: u16, on_change: impl Fn(u16) + Clone + 'static) -> Rect {
    let colors = colors();
    let step = |glyph: Bytes, to: u16| {
        let on_change = on_change.clone();
        round_button(glyph, 36., colors.text, colors.raised, move || {
            on_change(to)
        })
    };
    rect()
        .horizontal()
        .cross_align(Alignment::center())
        .child(step(icons::remove(), less))
        .child(
            rect()
                .width(Size::px(70.))
                .center()
                .child(line(text, 17., colors.text).font_weight(FontWeight::BOLD)),
        )
        .child(step(icons::add(), more))
}

fn titles(title: &str, detail: &str) -> Rect {
    let colors = colors();
    rect()
        .width(Size::fill())
        .spacing(3.)
        .child(line(title, 15., colors.text))
        .maybe(!detail.is_empty(), |el| {
            el.child(
                label()
                    .font_size(13.)
                    .color(colors.dim)
                    .text(detail.to_owned()),
            )
        })
}

/// A titled row with a control at its end.
pub fn setting(title: &str, detail: &str, control: impl Into<Element>) -> Rect {
    let colors = colors();
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .cross_align(Alignment::center())
        .padding(16.)
        .spacing(12.)
        .corner_radius(16.)
        .background(colors.surface)
        .child(rect().width(Size::flex(1.)).child(titles(title, detail)))
        .child(control)
}

/// Plays or pauses. While the episode downloads it shows how far that is.
#[derive(PartialEq)]
pub struct ToggleButton {
    pub size: f32,
}

impl Component for ToggleButton {
    fn render(&self) -> impl IntoElement {
        let play = use_play();
        let size = self.size;
        let progress = use_consume::<Downloading>().0;
        let player = use_consume::<Playing>().0;
        let player = player.read();
        let glyph = if player.running() {
            icons::pause()
        } else {
            icons::play()
        };
        let fetched = (player.now.as_ref().filter(|_| player.downloading))
            .and_then(|now| progress.read().get(&now.episode).copied());
        let button = round_button(glyph, size, Color::WHITE, accent(), move || play.toggle());
        match fetched {
            Some((size_now, Some(total))) => {
                let percent = size_now * 100 / total.max(1);
                let text = line(format!("{percent}%"), size * 0.28, Color::WHITE);
                button.children([text.font_weight(FontWeight::BOLD).into_element()])
            }
            _ => button,
        }
    }
}

/// Shows the speed, and switches to the next preset. Holding it opens the settings.
pub fn speed_button(engine: &Engine, player: &PlayerState) -> impl IntoElement + use<> {
    let colors = colors();
    let (speed, podcast) = (player.speed, player.now.as_ref().map(|now| now.podcast));
    let engine = engine.clone();
    Adjustable {
        on_press: EventHandler::new(move |_| {
            let Some(podcast) = podcast else { return };
            engine.change(|library| {
                let presets = library.settings().speed_presets;
                let faster = presets.iter().find(|preset| **preset > speed);
                match faster.or(presets.first()) {
                    Some(next) => library.change_speed(podcast, *next),
                    None => Ok(()),
                }
            })
        }),
        child: rect()
            .width(Size::px(52.))
            .height(Size::px(32.))
            .corner_radius(16.)
            .center()
            .background(colors.raised)
            .child(line(fmt::speed(speed), 13., colors.text).font_weight(FontWeight::BOLD))
            .into_element(),
    }
}

/// A button that sends `command` to the player.
pub fn command_button(
    engine: &Engine,
    glyph: Bytes,
    size: f32,
    command: impl Fn() -> Command + 'static,
) -> Rect {
    let engine = engine.clone();
    round_button(glyph, size, colors().text, Color::TRANSPARENT, move || {
        engine.player().send(command())
    })
}

/// Skips back or forward by what the settings say, which it shows. Holding it opens them.
#[derive(PartialEq)]
pub struct SkipButton {
    pub back: bool,
    pub size: f32,
}

impl Component for SkipButton {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let settings = engine.library().settings();
        let (back, size) = (self.back, self.size);
        let (glyph, secs) = if back {
            (icons::skip_back(), settings.back_secs)
        } else {
            (icons::skip_ahead(), settings.forward_secs)
        };
        Adjustable {
            on_press: EventHandler::new(move |_| {
                engine.player().send(if back {
                    Command::Back
                } else {
                    Command::Forward
                })
            }),
            child: rect()
                .width(Size::px(size))
                .height(Size::px(size))
                .center()
                .spacing(2.)
                .child(icon(glyph, size * 0.48, colors.text))
                .child(line(secs.to_string(), 10., colors.dim))
                .into_element(),
        }
    }
}

/// A button that opens the settings when held.
#[derive(PartialEq)]
struct Adjustable {
    on_press: EventHandler<()>,
    child: Element,
}

impl Component for Adjustable {
    fn render(&self) -> impl IntoElement {
        let on_press = self.on_press.clone();
        let mut holds = use_state(|| 0u32);
        let mut holding = use_state(|| false);
        let mut held = use_state(|| false);
        rect()
            .cursor(CursorIcon::Pointer)
            .on_pointer_down(move |e: Event<PointerEventData>| {
                held.set(false);
                if !e.data().is_primary() {
                    return;
                }
                holding.set(true);
                let this = *holds.peek() + 1;
                holds.set(this);
                spawn(async move {
                    async_io::Timer::after(HOLD).await;
                    if *holding.peek() && *holds.peek() == this {
                        holding.set(false);
                        held.set(true);
                        crate::app::open(Route::Settings);
                    }
                });
            })
            .on_pointer_leave(move |_| holding.set_if_modified(false))
            .on_capture_global_pointer_up(move |_| holding.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                if !*held.peek() {
                    on_press.call(());
                }
            })
            .child(self.child.clone())
    }
}

#[derive(Clone, PartialEq)]
pub enum Piece {
    Text(String),
    Inline(Element),
}

/// Text to read, which a mouse selects and a finger scrolls.
#[derive(PartialEq)]
pub struct Prose {
    pub pieces: Vec<Piece>,
    pub size: f32,
}

impl Prose {
    pub fn new(text: impl Into<String>, size: f32) -> Self {
        Self {
            pieces: vec![Piece::Text(text.into())],
            size,
        }
    }
}

impl Component for Prose {
    fn render(&self) -> impl IntoElement {
        const LINE_HEIGHT: f32 = 1.45;
        let mut has_mouse = use_state(|| false);
        let pieces = self.pieces.iter().cloned();
        let text = if has_mouse() {
            let text = SelectableText::new()
                .width(Size::fill())
                .font_size(self.size)
                .line_height(LINE_HEIGHT);
            pieces
                .fold(text, |text, piece| match piece {
                    Piece::Text(piece) => text.span(piece),
                    Piece::Inline(piece) => text.child(piece),
                })
                .into_element()
        } else {
            let text = paragraph()
                .width(Size::fill())
                .font_size(self.size)
                .line_height(LINE_HEIGHT);
            pieces
                .fold(text, |text, piece| match piece {
                    Piece::Text(piece) => text.span(piece),
                    Piece::Inline(piece) => text.child(piece),
                })
                .into_element()
        };
        rect()
            .width(Size::fill())
            .on_pointer_enter(move |e: Event<PointerEventData>| {
                has_mouse.set_if_modified(matches!(e.data(), PointerEventData::Mouse(_)));
            })
            .child(text)
    }
}

/// The seekable position, with the times at its ends.
#[derive(PartialEq)]
pub struct SeekBar;

impl Component for SeekBar {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let colors = colors();
        let player = use_consume::<Playing>().0;
        let mut dragged = use_state(|| None::<f64>);
        let mut moves = use_state(|| 0u64);
        let player = player.read();
        let duration = player.duration_ms.unwrap_or(0);
        let position = match dragged() {
            Some(percent) => (duration as f64 * percent / 100.) as u64,
            None => player.position_ms,
        };
        let percent = position as f64 * 100. / duration.max(1) as f64;
        let time = |text: String| {
            rect()
                .width(Size::px(54.))
                .center()
                .child(line(text, 12., colors.dim))
        };
        rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .cross_align(Alignment::center())
            .child(time(fmt::clock(position)))
            .child(
                rect().width(Size::flex(1.)).child(
                    Slider::new(move |percent: f64| {
                        dragged.set(Some(percent));
                        let this = *moves.peek() + 1;
                        moves.set(this);
                        let engine = engine.clone();
                        // Seeks once the slider rests, not at every move.
                        spawn(async move {
                            async_io::Timer::after(Duration::from_millis(250)).await;
                            if *moves.peek() == this {
                                let ms = duration as f64 * percent / 100.;
                                engine.player().send(Command::SeekTo(ms as u64));
                                async_io::Timer::after(Duration::from_millis(100)).await;
                                if *moves.peek() == this {
                                    dragged.set(None);
                                }
                            }
                        });
                    })
                    .enabled(duration > 0)
                    .scroll_enabled(false)
                    .value(percent),
                ),
            )
            .child(time(match duration {
                0 => "–:––".into(),
                _ => fmt::clock(duration),
            }))
    }
}
