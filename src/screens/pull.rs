use freya::{icons::lucide, prelude::*};

use super::row::finger;
use crate::{store::PodcastId, ui::*};

/// How far to pull for it to refresh, and the farthest it goes.
const ENOUGH: f64 = 60.;
const FARTHEST: f64 = 90.;
const START: f64 = 14.;
const LOADING_HEIGHT: f32 = 52.;

/// How far down the list under the last pointer is scrolled.
#[derive(Clone, Copy, PartialEq)]
pub struct Scrolled(pub State<f64>);

#[derive(Clone, Copy, PartialEq)]
struct Pulling {
    finger: Option<u64>,
    from: (f64, f64),
    by: Option<f64>,
}

/// Checks for new episodes when what is in it gets pulled down.
#[derive(PartialEq)]
pub struct Pull {
    /// The only one to check, or else all are.
    pub podcast: Option<PodcastId>,
    pub enabled: bool,
    pub child: Element,
}

impl Component for Pull {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let colors = colors();
        let mut scrolled = use_state(|| 0f64);
        use_provide_context(move || Scrolled(scrolled));
        let mut pulling = use_state(|| None::<Pulling>);
        let mut loading = use_state(|| false);
        let (podcast, enabled) = (self.podcast, self.enabled);
        let by = pulling.read().and_then(|pulling| pulling.by).unwrap_or(0.);
        let top = rect()
            .key("pulled")
            .width(Size::fill())
            .overflow(Overflow::Clip)
            .center();
        let top = if loading() {
            top.height(Size::px(LOADING_HEIGHT))
                .child(CircularLoader::new().size(22.))
        } else {
            let (text, color) = if by >= ENOUGH {
                ("Release to check for new episodes", ACCENT)
            } else {
                ("Pull to check for new episodes", colors.dim)
            };
            top.height(Size::px(by as f32)).maybe(by > 0., |el| {
                el.child(
                    rect()
                        .horizontal()
                        .cross_align(Alignment::center())
                        .spacing(8.)
                        .child(icon(lucide::refresh_cw(), 16., color))
                        .child(line(text, 13., color)),
                )
            })
        };
        rect()
            .expanded()
            .content(Content::flex())
            .on_pointer_down(move |e: Event<PointerEventData>| {
                let is_scrolled = *scrolled.peek() > 0.;
                scrolled.set_if_modified(0.);
                if enabled && !is_scrolled && !*loading.peek() && e.data().is_primary() {
                    let at = e.global_location();
                    pulling.set(Some(Pulling {
                        finger: finger(&e),
                        from: (at.x, at.y),
                        by: None,
                    }));
                }
            })
            .on_capture_global_pointer_move(move |e: Event<PointerEventData>| {
                let held = *pulling.peek();
                let Some(held) = held.filter(|held| held.finger == finger(&e)) else {
                    return;
                };
                let at = e.global_location();
                let (dx, dy) = (at.x - held.from.0, at.y - held.from.1);
                if held.by.is_some() {
                    e.prevent_default();
                } else if dx.abs().max(dy.abs()) <= START {
                    return;
                } else if dy < dx.abs() * 1.2 {
                    return pulling.set(None);
                }
                pulling.set(Some(Pulling {
                    by: Some(((dy - START) / 2.).clamp(0., FARTHEST)),
                    ..held
                }));
            })
            .on_capture_global_pointer_up(move |e: Event<PointerEventData>| {
                let held = *pulling.peek();
                let Some(held) = held.filter(|held| held.finger == finger(&e)) else {
                    return;
                };
                pulling.set(None);
                let Some(by) = held.by else {
                    return;
                };
                e.prevent_default();
                if by >= ENOUGH {
                    loading.set(true);
                    let done = engine.refresh(podcast);
                    spawn(async move {
                        let _ = done.await;
                        loading.set(false);
                    });
                }
            })
            .on_touch_cancel(move |_| pulling.set_if_modified(None))
            .child(top)
            .child(
                rect()
                    .key("content")
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(self.child.clone()),
            )
    }
}
