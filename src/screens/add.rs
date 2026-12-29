use freya::{clipboard::Clipboard, prelude::*, router::RouterContext};

use crate::{app::Route, ui::*};

#[derive(PartialEq)]
pub struct AddScreen;

impl Component for AddScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let colors = colors();
        let mut address = use_state(String::new);
        let mut busy = use_state(|| false);
        let mut error = use_state(|| None::<String>);

        let subscribe = move || {
            if *busy.peek() {
                return;
            }
            busy.set(true);
            error.set(None);
            let engine = engine.clone();
            let input = address.peek().clone();
            spawn(async move {
                match engine.subscribe(input).await {
                    Ok(id) => RouterContext::get().replace(Route::Podcast { id: id.0 }),
                    Err(e) => error.set(Some(format!("{e:#}"))),
                }
                busy.set(false);
            });
        };
        let mut submit = subscribe.clone();

        let mut content = vec![
            label()
                .font_size(14.)
                .color(colors.dim)
                .text("Paste the address of an RSS feed.")
                .into_element(),
            Input::new(address)
                .placeholder("https://example.com/feed.xml")
                .auto_focus(true)
                .width(Size::fill())
                .on_submit(move |_| submit())
                .into_element(),
            rect()
                .horizontal()
                .spacing(10.)
                .cross_align(Alignment::center())
                .child(text_button("Subscribe", true, subscribe))
                .child(text_button("Paste", false, move || {
                    let read = Clipboard::get_text();
                    spawn(async move {
                        if let Ok(text) = read.await {
                            address.set(text.trim().to_owned());
                        }
                    });
                }))
                .maybe(busy(), |el| el.child(CircularLoader::new().size(22.)))
                .into_element(),
        ];
        if let Some(error) = error.read().clone() {
            content.push(
                label()
                    .font_size(14.)
                    .color(colors.error)
                    .text(error)
                    .into_element(),
            );
        }
        rect()
            .expanded()
            .child(header("Add a podcast", true, vec![]))
            .child(page(content))
    }
}
