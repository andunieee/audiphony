use freya::{icons::lucide, prelude::*, router::RouterContext};

use crate::{
    app::Route,
    engine::{Engine, Progress},
    fmt,
    player::{Command, PlayerState, Status},
    store::EpisodeId,
};

pub const ACCENT: Color = Color::from_rgb(240, 128, 60);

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
    for role in [
        ColorRole::Primary,
        ColorRole::Focus,
        ColorRole::BorderFocus,
        ColorRole::TextHighlight,
    ] {
        theme.set_var(role.key(), ACCENT);
    }
    theme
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
pub struct Refreshing(pub State<bool>);

#[derive(Clone, Copy, PartialEq)]
pub struct Downloading(pub State<Progress>);

#[derive(Clone, Copy, PartialEq)]
pub struct Playing(pub State<PlayerState>);

/// What plays and how, without the position, which changes all the time.
#[derive(Clone, Copy, PartialEq)]
pub struct Current(pub State<(Option<EpisodeId>, Status)>);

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
        .stroke(color)
        .width(Size::px(size))
        .height(Size::px(size))
}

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
        .background(if primary { ACCENT } else { colors.raised })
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
            .child(icon(lucide::podcast(), size * 0.46, colors.dim))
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

/// The title of a screen, with a back button if it was opened over another, and buttons.
pub fn header(title: impl Into<String>, back: bool, buttons: Vec<Element>) -> Rect {
    let colors = colors();
    rect()
        .horizontal()
        .width(Size::fill())
        .height(Size::px(64.))
        .padding((0., 14., 0., 20.))
        .spacing(8.)
        .content(Content::flex())
        .cross_align(Alignment::center())
        .maybe(back, |el| {
            el.child(icon_button(lucide::arrow_left(), colors.text, || {
                let router = RouterContext::get();
                if router.can_go_back() {
                    router.go_back();
                } else {
                    router.replace(Route::Inbox);
                }
            }))
        })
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

pub fn speed_stepper(speed: u16, on_change: impl Fn(u16) + Clone + 'static) -> Rect {
    let colors = colors();
    let step = |glyph: Bytes, to: u16| {
        let on_change = on_change.clone();
        round_button(glyph, 36., colors.text, colors.raised, move || {
            on_change(to.clamp(SPEED_MIN, SPEED_MAX))
        })
    };
    rect()
        .horizontal()
        .cross_align(Alignment::center())
        .child(step(lucide::minus(), speed.saturating_sub(SPEED_STEP)))
        .child(
            rect()
                .width(Size::px(76.))
                .center()
                .child(line(fmt::speed(speed), 17., colors.text).font_weight(FontWeight::BOLD)),
        )
        .child(step(lucide::plus(), speed + SPEED_STEP))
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
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(3.)
                .child(line(title, 15., colors.text))
                .child(
                    label()
                        .font_size(13.)
                        .color(colors.dim)
                        .text(detail.to_owned()),
                ),
        )
        .child(control)
}

pub fn play_button(engine: &Engine, player: &PlayerState, size: f32) -> Rect {
    let glyph = if player.running() {
        lucide::pause()
    } else {
        lucide::play()
    };
    let engine = engine.clone();
    round_button(glyph, size, Color::WHITE, ACCENT, move || {
        engine.player().send(Command::Toggle)
    })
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
                            async_io::Timer::after(std::time::Duration::from_millis(250)).await;
                            if *moves.peek() == this {
                                let ms = duration as f64 * percent / 100.;
                                engine.player().send(Command::SeekTo(ms as u64));
                                async_io::Timer::after(std::time::Duration::from_millis(100)).await;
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
