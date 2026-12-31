use freya::{clipboard::Clipboard, icons::lucide, prelude::*, router::RouterContext};

use crate::{
    app::{Route, open},
    engine::Place,
    feed::{is_address, search::Found},
    store::Source,
    system,
    ui::*,
};

#[derive(PartialEq)]
pub struct AddScreen;

impl Component for AddScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let colors = colors();
        let last = use_hook(|| engine.last_search());
        let mut input = use_state(|| last.clone().map_or_else(String::new, |(words, _)| words));
        let mut busy = use_state(|| false);
        let mut error = use_state(|| None::<String>);
        let mut found = use_state(|| last.map(|(_, found)| found));

        let submit = move || {
            let text = input.peek().trim().to_owned();
            if *busy.peek() || text.is_empty() {
                return;
            }
            busy.set(true);
            error.set(None);
            let engine = engine.clone();
            spawn(async move {
                if is_address(&text) {
                    match engine.look_up(text).await {
                        Ok(place) => RouterContext::get().replace(route_to(place)),
                        Err(e) => error.set(Some(format!("{e:#}"))),
                    }
                } else {
                    match engine.search(text).await {
                        Ok(results) => found.set(Some(results)),
                        Err(e) => error.set(Some(format!("{e:#}"))),
                    }
                }
                busy.set(false);
            });
        };
        let folders = use_engine();
        let pick_folder = move || {
            if *busy.peek() {
                return;
            }
            error.set(None);
            let engine = folders.clone();
            spawn(async move {
                let added = match system::pick_folder().await {
                    Some(Ok(place)) => {
                        busy.set(true);
                        engine.subscribe_to(Source::Folder { place }).await
                    }
                    Some(Err(e)) => Err(e),
                    None => return,
                };
                match added {
                    Ok(id) => RouterContext::get().replace(Route::Podcast { id: id.0 }),
                    Err(e) => error.set(Some(format!("{e:#}"))),
                }
                busy.set(false);
            });
        };
        let mut on_submit = submit.clone();
        let mut shared = use_consume::<Shared>().0;
        let mut on_shared = submit.clone();
        use_side_effect(move || {
            let given = shared.read().clone();
            if let Some(text) = given {
                shared.set(None);
                input.set(text);
                on_shared();
            }
        });
        let button = if is_address(&input.read()) {
            "Open"
        } else {
            "Search"
        };

        let mut content = vec![
            label()
                .font_size(14.)
                .color(colors.dim)
                .text("Search Apple Podcasts, fyyd and nostr, or paste the address of a podcast or an episode: RSS, nostr or YouTube. A folder of audio files on this device can be a podcast too.")
                .into_element(),
            Input::new(input)
                .placeholder("Name or https://example.com/feed.xml")
                .auto_focus(true)
                .width(Size::fill())
                .on_submit(move |_| on_submit())
                .into_element(),
            rect()
                .horizontal()
                .spacing(10.)
                .cross_align(Alignment::center())
                .child(text_button(button, true, submit))
                .child(text_button("Paste", false, move || {
                    let read = Clipboard::get_text();
                    spawn(async move {
                        if let Ok(text) = read.await {
                            input.set(text.trim().to_owned());
                        }
                    });
                }))
                .child(text_button("Folder", false, pick_folder))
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
        if let Some(found) = found.read().as_ref() {
            if found.is_empty() {
                content.push(line("Nothing found.", 14., colors.dim).into_element());
            }
            content.extend(found.iter().map(|found| {
                rect()
                    .key(&found.url)
                    .width(Size::fill())
                    .child(FoundRow {
                        found: found.clone(),
                    })
                    .into_element()
            }));
        }
        rect()
            .expanded()
            .content(Content::flex())
            .child(header("Add a podcast", true, vec![]))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.))
                    .child(page(content)),
            )
    }
}

/// Android asks whether the app may notify once there is something to notify of.
pub fn subscribed() {
    #[cfg(target_os = "android")]
    crate::android::call_activity(jni::jni_str!("askToNotify"));
}

fn route_to(place: Place) -> Route {
    match place {
        Place::Podcast(id) => Route::Podcast { id: id.0 },
        Place::Episode(id) => Route::Episode { id: id.0 },
    }
}

#[derive(PartialEq)]
struct FoundRow {
    found: Found,
}

impl Component for FoundRow {
    fn render(&self) -> impl IntoElement {
        let engine = use_library();
        let colors = colors();
        let mut busy = use_state(|| false);
        let url = self.found.url.clone();
        let have = Source::parse(&url)
            .and_then(|source| engine.library().podcast_with_key(&source.key()))
            .ok()
            .flatten()
            .filter(|podcast| !podcast.archived)
            .map(|podcast| podcast.id.0);
        let (adder, address) = (engine.clone(), url.clone());
        let mark = if busy() {
            CircularLoader::new().size(20.).into_element()
        } else if have.is_some() {
            icon(lucide::circle_check(), 22., ACCENT).into_element()
        } else {
            icon_button(lucide::circle_plus(), colors.text, move || {
                busy.set(true);
                let (engine, url) = (adder.clone(), address.clone());
                spawn(async move {
                    match engine.subscribe(url).await {
                        Ok(_) => subscribed(),
                        Err(e) => engine.notice(format!("{e:#}"), true),
                    }
                    busy.set(false);
                });
            })
            .into_element()
        };
        let picture = cover(&engine, self.found.image.as_deref(), 52.);
        rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .cross_align(Alignment::center())
            .spacing(14.)
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| {
                if let Some(id) = have {
                    return open(Route::Podcast { id });
                }
                if busy() {
                    return;
                }
                busy.set(true);
                let (engine, url) = (engine.clone(), url.clone());
                spawn(async move {
                    let found = engine.look_up(url).await;
                    busy.set(false);
                    match found {
                        Ok(place) => open(route_to(place)),
                        Err(e) => engine.notice(format!("{e:#}"), true),
                    }
                });
            })
            .child(picture)
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(4.)
                    .child(line(self.found.title.clone(), 15., colors.text))
                    .child(line(self.found.author.clone(), 13., colors.dim)),
            )
            .child(mark)
    }
}
