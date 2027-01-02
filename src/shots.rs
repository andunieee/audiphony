//! The screens, drawn headless: `just shots`.

use std::{path::PathBuf, time::Duration};

use freya::{prelude::*, router::*};

use crate::{
    app::{Route, use_app},
    downloads::DownloadState,
    engine::Engine,
    feed::{Feed, FeedChapters, FeedEpisode},
    library::{Library, now},
    player::Command,
    screens::NARROW_HEIGHT,
    state::{Swipe, SwipeAction},
    store::*,
    ui::{ACCENTS, theme},
};

const SIZES: [(&str, f32, f32); 2] = [("phone", 360., 760.), ("desktop", 1100., 720.)];

fn feed(title: &str, count: u64) -> Feed {
    Feed {
        title: title.into(),
        author: Some("The Example Network".into()),
        description: "<p>A show about <b>examples</b>.</p><p>Every week.</p>".into(),
        website: None,
        image: None,
        episodes: (0..count)
            .map(|i| FeedEpisode {
                guid: format!("{i}"),
                title: format!("Episode {i}: how an example with a rather long title gets shown"),
                audio: vec![Audio {
                    url: format!("https://example.com/{i}.mp3"),
                    mime: None,
                    is_page: false,
                }],
                image: None,
                link: Some("https://example.com".into()),
                chapters: Some(FeedChapters::Here(
                    [(0, "Hello"), (6, "What an example is"), (15, "Letters")]
                        .map(|(minute, title)| Chapter {
                            start_ms: minute * 60_000,
                            title: title.into(),
                        })
                        .into(),
                )),
                duration_ms: Some((20 + i * 7) * 60_000),
                published: now() - (count - i) * 86_400 * 3,
                notes: "<p>In this episode we talk about examples.</p><ul><li>One</li><li>Two &amp; three</li></ul>".into(),
                notes_format: NotesFormat::Html,
                is_outline: false,
                event_id: None,
            })
            .collect(),
        source: None,
        deleted: Default::default(),
    }
}

fn fill(library: &Library) -> anyhow::Result<PodcastId> {
    let mut first = None;
    for title in ["Example Hour", "Naps and Other Sports"] {
        let source = Source::Rss {
            url: format!("https://example.com/{title}"),
        };
        let id = library.add_podcast(source, &feed(title, 30), synced())?;
        library.update_podcast(id, &feed(title, 33), synced())?;
        first.get_or_insert(id);
    }
    let id = first.unwrap();
    let episodes: Vec<_> = (library.episodes_of(id)?.iter())
        .map(|e| e.episode.id)
        .collect();
    for id in &episodes[5..9] {
        library.enqueue(*id, false)?;
    }
    for (i, size) in [(5, 48_000_000), (7, 52_000_000)] {
        library.start_download(episodes[i])?;
        let part = library.download(episodes[i]).unwrap().file;
        std::fs::File::create(part)?.set_len(size)?;
        library.finish_download(episodes[i], "mp3", None)?;
    }
    library.add_log(
        LogKind::Feed,
        "Example Hour".into(),
        "3 new episodes".into(),
        true,
    )?;
    library.add_log(
        LogKind::Audio,
        "Episode 6".into(),
        "The server sent a page".into(),
        false,
    )?;
    library.change_episode(episodes[4], |e| e.favorite = true)?;
    library.change_podcast(id, |p| p.favorite = true)?;
    library.finish(episodes[10])?;
    library.save_progress(episodes[9], 12 * 60_000, None)?;
    library.set_current(Some(episodes[9]))?;
    Ok(id)
}

fn synced() -> Synced {
    Synced::Rss {
        etag: None,
        last_modified: None,
    }
}

fn shown() -> Source {
    Source::Rss {
        url: "https://example.com/looking".into(),
    }
}

#[test]
#[ignore = "writes pictures"]
fn shots() {
    let dir = std::env::temp_dir().join(format!("audiphony-shots-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let id = fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let failed = engine.library().episodes_of(id).unwrap()[6].episode.id;
    engine.library().start_download(failed).unwrap();
    let reason = "The server sent a page".into();
    engine.library().fail_download(failed, reason);
    let old = Source::Rss {
        url: "https://example.com/old".into(),
    };
    let old = engine
        .library()
        .add_podcast(old, &feed("Long Gone Show", 3), synced());
    engine.library().archive(old.unwrap()).unwrap();
    let episode = engine.library().episodes_of(id).unwrap()[4].episode.id;
    let preview = engine.show(shown(), feed("Just Looking", 12));
    let glimpse = engine.episodes_of(preview).unwrap()[3].episode.id;
    let out = std::env::var_os("SHOTS_DIR").map_or("target/shots".into(), PathBuf::from);
    std::fs::create_dir_all(&out).unwrap();
    for (name, route) in [
        ("inbox", Route::Inbox),
        ("podcasts", Route::Podcasts),
        ("episodes", Route::Episodes),
        ("podcast", Route::Podcast { id: id.0 }),
        ("episode", Route::Episode { id: episode.0 }),
        ("preview", Route::Podcast { id: preview.0 }),
        ("preview-episode", Route::Episode { id: glimpse.0 }),
        ("queue", Route::Queue),
        ("log", Route::Log),
        ("player", Route::Player),
        ("add", Route::Add),
        ("archived", Route::Archived),
        ("settings", Route::Settings),
        ("swipes", Route::Swipes),
    ] {
        for (i, (size, width, height)) in SIZES.into_iter().enumerate() {
            let (engine, route) = (engine.clone(), route.clone());
            let app = move || {
                use_init_theme(|| theme(i == 0));
                use_app(engine.clone());
                let route = route.clone();
                Router::<Route>::new(move || {
                    RouterConfig::default().with_initial_path(route.clone())
                })
                .into_element()
            };
            let (mut runner, _) =
                freya_testing::TestingRunner::new(app, Size2D::new(width, height), |_| {}, 1.);
            runner.sync_and_update();
            runner.poll(Duration::from_millis(10), Duration::from_millis(150));
            runner.sync_and_update();
            runner.render_to_file(out.join(format!("{name}-{size}.png")));
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn tabs_answer_to_touch() {
    let dir = std::env::temp_dir().join(format!("audiphony-touch-{}", std::process::id()));
    let engine = Engine::start(&dir).unwrap();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(engine.clone());
        Router::<Route>::new(RouterConfig::default).into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(390., 844.), |_| {}, 1.);
    runner.sync_and_update();
    runner.press_touch_at((117., 815.));
    runner.release_touch_at((117., 815.));
    runner.sync_and_update();
    let shown = runner.find(|_, element| {
        Label::try_downcast(element).filter(|label| label.text == "No podcasts yet.")
    });
    assert!(shown.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dragging_reorders_the_queue() {
    let dir = std::env::temp_dir().join(format!("audiphony-drag-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let id = fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let library = engine.library();
    let queue = || library.queue_ids();
    let start = queue();
    let ui = engine.clone();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(ui.clone());
        Router::<Route>::new(|| RouterConfig::default().with_initial_path(Route::Queue))
            .into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(390., 844.), |_| {}, 1.);
    runner.sync_and_update();
    runner.sync_and_update();
    let height = f64::from(NARROW_HEIGHT);
    let rows = |i: usize| (16., 64. + height * (i as f64 + 0.5));
    let third = rows(2).1;
    let order = |picks: [usize; 4]| picks.map(|i| start[i]).to_vec();

    runner.press_touch_at(rows(0));
    for y in [130., 160., 190., 220., third] {
        runner.move_touch_to((25., y));
        runner.sync_and_update();
    }
    if let Some(path) = std::env::var_os("DRAG_SHOT") {
        runner.render_to_file(path);
    }
    assert_eq!(queue(), start);
    runner.release_touch_at((25., third));
    runner.sync_and_update();
    assert_eq!(queue(), order([1, 2, 0, 3]));

    runner.press_at(rows(3));
    runner.move_cursor_to((25., 90.));
    runner.sync_and_update();
    runner.release_at((25., 90.));
    runner.sync_and_update();
    assert_eq!(queue(), order([3, 1, 2, 0]));

    runner.press_touch_at((200., 400.));
    runner.move_touch_to((200., 200.));
    runner.release_touch_at((200., 200.));
    runner.sync_and_update();
    assert_eq!(queue(), order([3, 1, 2, 0]));
    let title = runner
        .find(|_, element| Label::try_downcast(element).filter(|label| label.text == "Queue"));
    assert!(title.is_some());

    let more = library.episodes_of(id).unwrap();
    engine.change(|library| {
        more.iter()
            .try_for_each(|v| library.enqueue(v.episode.id, false))
    });
    let first = queue()[0];
    runner.poll(Duration::from_millis(5), Duration::from_millis(200));
    runner.press_touch_at(rows(0));
    runner.move_touch_to((25., 700.));
    runner.poll(Duration::from_millis(5), Duration::from_millis(1500));
    runner.release_touch_at((25., 700.));
    runner.sync_and_update();
    let at = queue().iter().position(|id| *id == first).unwrap();
    assert!(at > 7, "only got to {at}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn asks_before_downloading_without_wifi() {
    let dir = std::env::temp_dir().join(format!("audiphony-wifi-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let id = fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    engine.network_changed(false);
    let episode = engine.library().episodes_of(id).unwrap()[0].episode.id;
    let ui = engine.clone();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(ui.clone());
        Router::<Route>::new(move || {
            RouterConfig::default().with_initial_path(Route::Podcast { id: id.0 })
        })
        .into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(360., 760.), |_| {}, 1.);
    runner.sync_and_update();
    runner.sync_and_update();
    let settle = |runner: &mut freya_testing::TestingRunner, name: &str| {
        runner.sync_and_update();
        runner.poll(Duration::from_millis(10), Duration::from_millis(500));
        runner.sync_and_update();
        if let Some(dir) = std::env::var_os("WIFI_SHOTS") {
            runner.render_to_file(PathBuf::from(dir).join(name));
        }
    };
    let tap = |runner: &mut freya_testing::TestingRunner, at: (f64, f64)| {
        runner.press_touch_at(at);
        runner.release_touch_at(at);
    };
    let press = |runner: &mut freya_testing::TestingRunner, text: &str| {
        let found = runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == text).then(|| node.layout().area.center())
        });
        let at = found.unwrap_or_else(|| panic!("no {text}"));
        tap(runner, (f64::from(at.x), f64::from(at.y)));
    };
    let state = || engine.library().download(episode).map(|d| d.state);
    let button = (300., 226.);

    tap(&mut runner, button);
    settle(&mut runner, "ask.png");
    assert_eq!(state(), None);
    press(&mut runner, "Queue for Wi-Fi");
    settle(&mut runner, "queued.png");
    assert_eq!(state(), Some(DownloadState::Waiting));
    tap(&mut runner, button);
    settle(&mut runner, "waiting.png");
    press(&mut runner, "Cancel");
    settle(&mut runner, "cancelled.png");
    assert_eq!(state(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn asks_before_streaming_without_wifi() {
    let dir = std::env::temp_dir().join(format!("audiphony-stream-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let podcast = fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    engine.network_changed(false);
    let ids: Vec<_> = engine.library().episodes_of(podcast).unwrap();
    let ids: Vec<_> = ids.iter().map(|view| view.episode.id).take(3).collect();
    for id in engine.library().queue_ids() {
        engine.library().unqueue(id).unwrap();
    }
    engine.library().enqueue_all(&ids).unwrap();
    engine.library().start_download(ids[2]).unwrap();
    engine
        .library()
        .finish_download(ids[2], "mp3", None)
        .unwrap();
    let ui = engine.clone();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(ui.clone());
        Router::<Route>::new(RouterConfig::default).into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(360., 760.), |_| {}, 1.);
    let settle = |runner: &mut freya_testing::TestingRunner| {
        runner.sync_and_update();
        runner.poll(Duration::from_millis(10), Duration::from_millis(500));
        runner.sync_and_update();
    };
    let find = |runner: &freya_testing::TestingRunner, text: &str| {
        runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == text).then(|| node.layout().area)
        })
    };
    engine.player().send(crate::player::Command::Play(ids[0]));
    settle(&mut runner);
    if let Some(dir) = std::env::var_os("WIFI_SHOTS") {
        runner.render_to_file(PathBuf::from(dir).join("stream.png"));
    }
    for text in ["Skip", "Stream", "Cancel"] {
        let area = find(&runner, text).unwrap_or_else(|| panic!("no {text}"));
        assert!(
            area.min_x() >= 20. && area.max_x() <= 340.,
            "{text}: {area:?}"
        );
    }
    let at = find(&runner, "Cancel").unwrap().center();
    let at = (f64::from(at.x), f64::from(at.y));
    runner.press_touch_at(at);
    runner.release_touch_at(at);
    settle(&mut runner);
    assert_eq!(engine.player().state().borrow().asking, None);
    assert!(find(&runner, "Skip").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn picks_episodes_by_holding_one() {
    let dir = std::env::temp_dir().join(format!("audiphony-pick-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let id = fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let ui = engine.clone();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(ui.clone());
        Router::<Route>::new(move || {
            RouterConfig::default().with_initial_path(Route::Podcast { id: id.0 })
        })
        .into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(360., 760.), |_| {}, 1.);
    let wait = |runner: &mut freya_testing::TestingRunner, ms: u64| {
        runner.sync_and_update();
        runner.poll(Duration::from_millis(10), Duration::from_millis(ms));
        runner.sync_and_update();
    };
    let at = |runner: &freya_testing::TestingRunner, text: &str| {
        let found = runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == text).then(|| node.layout().area.center())
        });
        found.map(|at| (f64::from(at.x), f64::from(at.y)))
    };
    let shot = |runner: &mut freya_testing::TestingRunner, name: &str| {
        if let Some(dir) = std::env::var_os("PICK_SHOTS") {
            runner.render_to_file(PathBuf::from(dir).join(name));
        }
    };
    let row = |i: usize| (200., 170. + f64::from(NARROW_HEIGHT) * (i as f64 + 0.3));
    wait(&mut runner, 50);

    runner.press_touch_at(row(3));
    for y in [380., 360., 340., 330.] {
        runner.move_touch_to((200., y));
        runner.sync_and_update();
    }
    wait(&mut runner, 700);
    assert!(at(&runner, "All below").is_none());
    for y in [360., 400., 500.] {
        runner.move_touch_to((200., y));
        runner.sync_and_update();
    }
    runner.release_touch_at((200., 500.));
    wait(&mut runner, 700);

    runner.press_touch_at(row(1));
    wait(&mut runner, 700);
    runner.release_touch_at(row(1));
    wait(&mut runner, 50);
    assert!(at(&runner, "1").is_some());
    runner.press_touch_at(row(3));
    runner.release_touch_at(row(3));
    wait(&mut runner, 50);
    assert!(at(&runner, "2").is_some());
    shot(&mut runner, "picked.png");
    let below = at(&runner, "All below").unwrap();
    runner.press_touch_at(below);
    runner.release_touch_at(below);
    wait(&mut runner, 50);
    assert!(at(&runner, "32").is_some());
    let check = (322., below.1);
    runner.press_touch_at(check);
    runner.release_touch_at(check);
    wait(&mut runner, 50);
    shot(&mut runner, "played.png");
    let episodes = engine.library().episodes_of(id).unwrap();
    assert!(!episodes[0].episode.played);
    assert!(episodes[1..].iter().all(|view| view.episode.played));
    assert!(at(&runner, "All below").is_none());

    let title = "Episode 31: how an example with a rather long title gets shown";
    assert!(at(&runner, title).is_some());
    runner.press_touch_at(row(1));
    wait(&mut runner, 700);
    runner.release_touch_at(row(1));
    wait(&mut runner, 50);
    let hide = (286., below.1);
    runner.press_touch_at(hide);
    runner.release_touch_at(hide);
    wait(&mut runner, 50);
    assert!(engine.library().episodes_of(id).unwrap()[1].hidden);
    assert!(at(&runner, title).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn swiping_an_episode_acts_on_it() {
    let dir = std::env::temp_dir().join(format!("audiphony-swipe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let id = fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let ui = engine.clone();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(ui.clone());
        Router::<Route>::new(move || {
            RouterConfig::default().with_initial_path(Route::Podcast { id: id.0 })
        })
        .into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(360., 760.), |_| {}, 1.);
    runner.sync_and_update();
    runner.sync_and_update();
    let swipe = |runner: &mut freya_testing::TestingRunner, path: &[(f64, f64)], name: &str| {
        runner.press_touch_at(path[0]);
        for at in &path[1..] {
            runner.move_touch_to(*at);
            runner.sync_and_update();
        }
        if let Some(dir) = std::env::var_os("SWIPE_SHOTS") {
            runner.render_to_file(PathBuf::from(dir).join(name));
        }
        runner.release_touch_at(path[path.len() - 1]);
        runner.sync_and_update();
        runner.sync_and_update();
    };
    let view = |i: usize| engine.library().episodes_of(id).unwrap().swap_remove(i);
    let is_open = |runner: &freya_testing::TestingRunner| {
        let button = runner.find(|_, element| {
            Label::try_downcast(element).filter(|label| label.text == "Mark as played")
        });
        button.is_some()
    };
    let top = |runner: &freya_testing::TestingRunner| {
        let title = "Episode 31: how an example with a rather long title gets shown";
        let found = runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == title).then(|| node.layout().area.min_y())
        });
        found.unwrap()
    };
    let before = top(&runner);

    let right = [
        (120., 200.),
        (135., 204.),
        (160., 212.),
        (190., 220.),
        (230., 226.),
    ];
    swipe(&mut runner, &right, "right.png");
    assert!(view(0).queued && !is_open(&runner));
    assert_eq!(top(&runner), before);
    swipe(&mut runner, &right[..3], "short.png");
    assert!(view(0).queued && !is_open(&runner));
    swipe(
        &mut runner,
        &[(300., 280.), (280., 280.), (200., 285.)],
        "left.png",
    );
    assert!(view(1).episode.played && !is_open(&runner));

    swipe(
        &mut runner,
        &[(200., 400.), (202., 385.), (290., 350.)],
        "scroll.png",
    );
    assert!(top(&runner) < before && !is_open(&runner));
    assert!((0..6).all(|i| view(i).queued == [true, false, false, false, false, true][i]));

    let change = |swipe| engine.change(|l| l.change_settings(|s| s.swipes.podcast = swipe));
    change(Swipe {
        left: SwipeAction::Nothing,
        right: SwipeAction::Select,
    });
    runner.sync_and_update();
    runner.sync_and_update();
    let played = |engine: &Engine| {
        let all = engine.library().episodes_of(id).unwrap();
        all.iter().filter(|view| view.episode.played).count()
    };
    let count = played(&engine);
    let left = [(300., 300.), (280., 300.), (200., 300.)];
    let selects = |runner: &mut freya_testing::TestingRunner| {
        swipe(
            runner,
            &[(100., 300.), (130., 300.), (220., 300.)],
            "select.png",
        );
        let bar = runner.find(|_, element| {
            Label::try_downcast(element).filter(|label| label.text == "All below")
        });
        bar.is_some()
    };
    assert!(selects(&mut runner));
    swipe(&mut runner, &left, "nothing.png");
    assert_eq!(played(&engine), count);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn times_in_notes_play_from_there() {
    let dir = std::env::temp_dir().join(format!("audiphony-times-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut feed = feed("Example Hour", 1);
    feed.episodes[0].chapters = None;
    feed.episodes[0].notes =
        "<p>In this one:</p><p>0:00 Hello<br>(12:34) What an example is, at length, and then 15:00 the letters<br>59:00 Too late</p>".into();
    let library = Library::open(&dir).unwrap();
    let id = library.add_podcast(shown(), &feed, synced()).unwrap();
    let episode = library.episodes_of(id).unwrap()[0].episode.id;
    library.set_current(Some(episode)).unwrap();
    drop(library);
    let engine = Engine::start(&dir).unwrap();
    let ui = engine.clone();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(ui.clone());
        Router::<Route>::new(move || {
            RouterConfig::default().with_initial_path(Route::Episode { id: episode.0 })
        })
        .into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(360., 760.), |_| {}, 1.);
    runner.sync_and_update();
    runner.sync_and_update();
    if let Some(dir) = std::env::var_os("PICK_SHOTS") {
        runner.render_to_file(PathBuf::from(dir).join("times.png"));
    }
    let find = |text: &str| {
        runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == text).then(|| node.layout().area.center())
        })
    };
    assert!(find("59:00").is_none());
    let at = find("12:34").unwrap();
    let at = (f64::from(at.x), f64::from(at.y));
    runner.press_touch_at(at);
    runner.release_touch_at(at);
    runner.sync_and_update();
    runner.poll(Duration::from_millis(10), Duration::from_millis(300));
    assert_eq!(engine.player().state().borrow().position_ms, 754_000);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn opens_what_other_apps_share() {
    let dir = std::env::temp_dir().join(format!("audiphony-shared-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let ui = engine.clone();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(ui.clone());
        Router::<Route>::new(RouterConfig::default).into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(360., 760.), |_| {}, 1.);
    runner.sync_and_update();
    engine.open_shared("A show http://127.0.0.1:1/feed");
    runner.poll(Duration::from_millis(10), Duration::from_millis(1500));
    runner.sync_and_update();
    let has = |text: &str| {
        runner.find(|_, element| Label::try_downcast(element).filter(|l| l.text.contains(text)))
    };
    assert!(has("Add a podcast").is_some());
    assert!(has("127.0.0.1").is_some(), "it was not tried");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cars_browse_the_library() {
    use crate::car;

    let dir = std::env::temp_dir().join(format!("audiphony-car-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let id = fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let browse = |at: &str| car::browse(&engine, at).unwrap();
    assert_eq!(browse("root").len(), 4);
    assert!(
        browse("podcasts")
            .iter()
            .any(|p| p.title == "Example Hour" && !p.plays)
    );
    let episodes = browse(&format!("podcast:{}", id.0));
    assert!(episodes.len() == 33 && episodes[0].plays);
    let queue: Vec<_> = (browse("queue").iter())
        .filter_map(|item| car::episode_at(&item.id))
        .collect();
    assert_eq!(queue, engine.library().queue_ids());
    assert_eq!(browse("downloads").len(), 2);
    assert!(browse("inbox").is_empty() && browse("nonsense").is_empty());
    let found = car::find(&engine, "naps").unwrap().unwrap();
    let found = engine.library().episode(found).unwrap().unwrap();
    assert_eq!(found.podcast, "Naps and Other Sports");
    assert_eq!(car::find(&engine, "nothing like it").unwrap(), None);
    let _ = std::fs::remove_dir_all(dir);
}

fn wait_for(
    runner: &mut freya_testing::TestingRunner,
    is_done: impl Fn(&freya_testing::TestingRunner) -> bool,
) {
    let start = std::time::Instant::now();
    while !is_done(runner) {
        assert!(start.elapsed() < Duration::from_secs(10), "it never came");
        runner.poll(Duration::from_millis(10), Duration::from_millis(50));
        runner.sync_and_update();
    }
}

#[test]
fn a_preview_becomes_the_podcast() {
    let dir = std::env::temp_dir().join(format!("audiphony-preview-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let id = engine.show(shown(), feed("Just Looking", 12));
    let ui = engine.clone();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(ui.clone());
        Router::<Route>::new(move || {
            RouterConfig::default().with_initial_path(Route::Podcast { id: id.0 })
        })
        .into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(390., 844.), |_| {}, 1.);
    runner.sync_and_update();
    let button = |runner: &freya_testing::TestingRunner| {
        let found = runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == "Subscribe").then(|| node.layout().area.center())
        });
        found.map(|at| (f64::from(at.x), f64::from(at.y)))
    };
    let at = button(&runner).unwrap();
    runner.press_touch_at(at);
    runner.release_touch_at(at);
    runner.sync_and_update();
    wait_for(&mut runner, |runner| button(runner).is_none());
    let podcasts = engine.library().podcasts().unwrap();
    assert!(podcasts.len() == 1 && !podcasts[0].podcast.archived);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pulling_down_checks_for_new_episodes() {
    let dir = std::env::temp_dir().join(format!("audiphony-pull-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let add = |name: &str| {
        let source = Source::Rss {
            url: format!("http://127.0.0.1:1/{name}"),
        };
        let library = engine.library();
        library.add_podcast(source, &feed(name, 30), synced())
    };
    let (one, other) = (add("one").unwrap(), add("other").unwrap());
    let is_checked = |id| {
        let podcast = engine.library().podcast(id).unwrap().unwrap();
        podcast.error.is_some()
    };
    let start = |route: Route| {
        let ui = engine.clone();
        let app = move || {
            use_init_theme(|| theme(true));
            use_app(ui.clone());
            let route = route.clone();
            Router::<Route>::new(move || RouterConfig::default().with_initial_path(route.clone()))
                .into_element()
        };
        let size = Size2D::new(360., 760.);
        let (mut runner, _) = freya_testing::TestingRunner::new(app, size, |_| {}, 1.);
        runner.sync_and_update();
        runner.sync_and_update();
        runner
    };
    let drag = |runner: &mut freya_testing::TestingRunner, from: f64, to: f64, name: &str| {
        runner.press_touch_at((150., from));
        for i in 1..=10 {
            runner.move_touch_to((150., from + (to - from) * f64::from(i) / 10.));
            runner.sync_and_update();
        }
        if let Some(dir) = std::env::var_os("PULL_SHOTS") {
            runner.render_to_file(PathBuf::from(dir).join(name));
        }
        runner.release_touch_at((150., to));
        runner.sync_and_update();
        runner.poll(Duration::from_millis(10), Duration::from_millis(600));
        runner.sync_and_update();
    };
    let has = |runner: &freya_testing::TestingRunner, text: &str| {
        let found = runner
            .find(|_, element| Label::try_downcast(element).filter(|label| label.text == text));
        found.is_some()
    };

    let mut runner = start(Route::Podcast { id: one.0 });
    drag(&mut runner, 300., 360., "short.png");
    assert!(!is_checked(one));
    drag(&mut runner, 500., 300., "up.png");
    drag(&mut runner, 300., 480., "scrolled.png");
    assert!(!is_checked(one));
    drag(&mut runner, 300., 700., "top.png");
    assert!(!is_checked(one));
    drag(&mut runner, 300., 500., "podcast.png");
    wait_for(&mut runner, |_| is_checked(one));
    assert!(!is_checked(other));
    assert!(!has(&runner, "Mark as played"));
    assert!(!has(&runner, "All below"));

    let mut runner = start(Route::Inbox);
    drag(&mut runner, 300., 500., "inbox.png");
    wait_for(&mut runner, |_| is_checked(other));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn episodes_are_in_tabs() {
    let dir = std::env::temp_dir().join(format!("audiphony-tabs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let id = fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let library = engine.library();
    library
        .change_settings(|s| s.favorite_episodes = true)
        .unwrap();
    let played = library.episodes_of(id).unwrap().swap_remove(9).episode;
    let title = "The hidden one";
    library
        .change_episode(played.id, |e| e.title = title.into())
        .unwrap();
    library.finish(played.id).unwrap();
    library.set_hidden(&[played.id], true).unwrap();
    let ui = engine.clone();
    let app = move || {
        use_init_theme(|| theme(true));
        use_app(ui.clone());
        Router::<Route>::new(|| RouterConfig::default().with_initial_path(Route::Episodes))
            .into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(360., 760.), |_| {}, 1.);
    runner.sync_and_update();
    runner.sync_and_update();
    let at = |runner: &freya_testing::TestingRunner, text: &str| {
        let found = runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == text).then(|| node.layout().area.center())
        });
        found.map(|at| (f64::from(at.x), f64::from(at.y)))
    };
    let tap = |runner: &mut freya_testing::TestingRunner, at: (f64, f64), name: &str| {
        runner.press_touch_at(at);
        runner.release_touch_at(at);
        runner.sync_and_update();
        runner.poll(Duration::from_millis(10), Duration::from_millis(60));
        runner.sync_and_update();
        if let Some(dir) = std::env::var_os("TABS_SHOTS") {
            runner.render_to_file(PathBuf::from(dir).join(name));
        }
    };
    for (tab, shows) in [
        ("Downloads", false),
        ("History", true),
        ("Started", false),
        ("★", false),
        ("Played", false),
    ] {
        let place = at(&runner, tab).unwrap();
        assert!(place.0 < 350., "{tab} is at {}", place.0);
        tap(&mut runner, place, &format!("{tab}.png"));
        assert_eq!(at(&runner, title).is_some(), shows, "{tab}");
    }
    tap(&mut runner, (330., 124.), "filters.png");
    assert!(at(&runner, "Unplayed").is_none() && at(&runner, "Played or not").is_none());
    let chip = at(&runner, "Not hidden").unwrap();
    tap(&mut runner, chip, "hidden.png");
    assert!(at(&runner, title).is_some());

    let place = at(&runner, "Podcasts").unwrap();
    tap(&mut runner, place, "podcasts.png");
    let place = at(&runner, "Episodes").unwrap();
    tap(&mut runner, place, "again.png");
    assert!(at(&runner, "Hidden").is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn notes_scroll_and_skip_buttons_can_be_held() {
    let dir = std::env::temp_dir().join(format!("audiphony-notes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let id = fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let episode = engine.library().episodes_of(id).unwrap()[4].episode.id;
    let start = |route: Route, height: f32| {
        let ui = engine.clone();
        let app = move || {
            use_init_theme(|| theme(true));
            use_app(ui.clone());
            let route = route.clone();
            Router::<Route>::new(move || RouterConfig::default().with_initial_path(route.clone()))
                .into_element()
        };
        let size = Size2D::new(360., height);
        let (mut runner, _) = freya_testing::TestingRunner::new(app, size, |_| {}, 1.);
        runner.sync_and_update();
        runner.sync_and_update();
        runner
    };
    let place = |runner: &freya_testing::TestingRunner, text: &str| {
        let found = runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == text).then(|| node.layout().area.center())
        });
        found.map(|at| (f64::from(at.x), f64::from(at.y)))
    };
    let wait = |runner: &mut freya_testing::TestingRunner, ms: u64| {
        runner.poll(Duration::from_millis(10), Duration::from_millis(ms));
        runner.sync_and_update();
    };

    let mut runner = start(Route::Episode { id: episode.0 }, 800.);
    let chapters = |runner: &freya_testing::TestingRunner| place(runner, "Chapters").unwrap().1;
    let notes = 569.;
    for x in [149., 150.] {
        runner.move_cursor_to((x, notes));
        wait(&mut runner, 50);
    }
    runner.press_at((150., notes));
    wait(&mut runner, 50);
    runner.move_cursor_to((150., notes + 40.));
    wait(&mut runner, 50);
    runner.release_at((150., notes + 40.));
    wait(&mut runner, 50);
    let selected = |runner: &freya_testing::TestingRunner| {
        let found = runner.find(|_, element| {
            Paragraph::try_downcast(element)
                .filter(|text| text.highlights.iter().any(|(from, to)| from != to))
        });
        found.is_some()
    };
    assert!(selected(&runner));

    let mut runner = start(Route::Episode { id: episode.0 }, 704.);
    let before = chapters(&runner);
    runner.press_touch_at((150., notes));
    for i in 1..=6 {
        runner.move_touch_to((150., notes - 15. * f64::from(i)));
        runner.sync_and_update();
    }
    runner.release_touch_at((150., notes - 90.));
    wait(&mut runner, 300);
    let after = chapters(&runner);
    assert!(after < before - 10., "from {before} to {after}");
    assert!(!selected(&runner));

    let mut runner = start(Route::Player, 760.);
    let position = || engine.player().state().borrow().position_ms;
    let started = position();
    let forward = place(&runner, "30").unwrap();
    runner.press_touch_at(forward);
    runner.release_touch_at(forward);
    wait_for(&mut runner, |_| position() == started + 30_000);
    runner.press_touch_at(forward);
    wait(&mut runner, 700);
    runner.release_touch_at(forward);
    wait(&mut runner, 100);
    assert!(place(&runner, "Skip forward").is_some());
    assert_eq!(position(), started + 30_000);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn everything_playing_is_on_one_screen() {
    let dir = std::env::temp_dir().join(format!("audiphony-playing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let library = Library::open(&dir).unwrap();
    let source = Source::Rss {
        url: "http://127.0.0.1:1/feed".into(),
    };
    let mut feed = feed("Nearby", 3);
    for episode in &mut feed.episodes {
        episode.audio[0].url = "http://127.0.0.1:1/audio.mp3".into();
    }
    let id = library.add_podcast(source, &feed, synced()).unwrap();
    let episode = library.episodes_of(id).unwrap()[0].episode.clone();
    library.set_current(Some(episode.id)).unwrap();
    drop(library);
    let engine = Engine::start(&dir).unwrap();
    let start = |width: f32, height: f32| {
        let ui = engine.clone();
        let app = move || {
            use_init_theme(|| theme(true));
            use_app(ui.clone());
            Router::<Route>::new(|| RouterConfig::default().with_initial_path(Route::Player))
                .into_element()
        };
        let size = Size2D::new(width, height);
        let (mut runner, _) = freya_testing::TestingRunner::new(app, size, |_| {}, 1.);
        for _ in 0..3 {
            runner.sync_and_update();
        }
        runner.poll(Duration::from_millis(10), Duration::from_millis(100));
        runner.sync_and_update();
        if let Some(dir) = std::env::var_os("PLAYING_SHOTS") {
            let name = format!("{width}x{height}.png");
            runner.render_to_file(PathBuf::from(dir).join(name));
        }
        runner
    };
    let place = |runner: &freya_testing::TestingRunner, text: &str| {
        let found = runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == text).then(|| node.layout().area)
        });
        found.unwrap_or_else(|| panic!("no {text}"))
    };
    let tap = |runner: &mut freya_testing::TestingRunner, at: (f64, f64)| {
        runner.press_touch_at(at);
        runner.release_touch_at(at);
        runner.sync_and_update();
        runner.poll(Duration::from_millis(10), Duration::from_millis(400));
        runner.sync_and_update();
    };
    let middle = |area: freya::prelude::Area| {
        let at = area.center();
        (f64::from(at.x), f64::from(at.y))
    };
    for (width, height) in [(360., 760.), (320., 480.), (740., 360.), (1100., 720.)] {
        let runner = start(width, height);
        for text in [episode.title.as_str(), "Nearby", "30", "1×"] {
            let area = place(&runner, text);
            let fits = area.max_y() <= height && area.max_x() <= width && area.min_x() >= 0.;
            assert!(fits, "{text} at {area:?} in {width}x{height}");
        }
    }

    let mut runner = start(360., 760.);
    let at = middle(place(&runner, &episode.title));
    tap(&mut runner, at);
    place(&runner, "Mark as played");
    let mut runner = start(360., 760.);
    let at = middle(place(&runner, "Nearby"));
    tap(&mut runner, at);
    place(&runner, "3 episodes");

    let mut runner = start(360., 760.);
    let state = || engine.player().state().borrow().clone();
    assert!(!state().running() && state().error.is_none());
    tap(&mut runner, (180., 220.));
    wait_for(&mut runner, |_| {
        state().running() || state().error.is_some()
    });
    tap(&mut runner, (328., 32.));
    let at = middle(place(&runner, "15 min"));
    if let Some(dir) = std::env::var_os("PLAYING_SHOTS") {
        runner.render_to_file(PathBuf::from(dir).join("sleep.png"));
    }
    tap(&mut runner, at);
    wait_for(&mut runner, |_| state().sleep.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_color_can_be_changed() {
    let dir = std::env::temp_dir().join(format!("audiphony-color-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    fill(&Library::open(&dir).unwrap()).unwrap();
    let engine = Engine::start(&dir).unwrap();
    let ui = engine.clone();
    let shown = std::sync::Arc::new(std::sync::Mutex::new(Color::TRANSPARENT));
    let telling = shown.clone();
    let app = move || {
        let theme = use_init_theme(|| theme(true));
        *telling.lock().unwrap() = theme.read().color(ColorRole::Primary);
        use_app(ui.clone());
        Router::<Route>::new(|| RouterConfig::default().with_initial_path(Route::Settings))
            .into_element()
    };
    let (mut runner, _) =
        freya_testing::TestingRunner::new(app, Size2D::new(360., 2000.), |_| {}, 1.);
    let wait = |runner: &mut freya_testing::TestingRunner| {
        runner.poll(Duration::from_millis(10), Duration::from_millis(150));
        runner.sync_and_update();
    };
    wait(&mut runner);
    let title = runner.find(|node, element| {
        let label = Label::try_downcast(element)?;
        (label.text == "Color").then(|| node.layout().area)
    });
    let title = title.unwrap();
    for (i, (accent, name, color)) in ACCENTS.into_iter().enumerate().rev() {
        let place = (55. + 46. * i as f64, f64::from(title.max_y()) + 40.);
        runner.press_touch_at(place);
        runner.release_touch_at(place);
        wait_for(&mut runner, |_| *shown.lock().unwrap() == color);
        assert_eq!(engine.library().settings().accent, accent);
        wait(&mut runner);
        if let Some(dir) = std::env::var_os("COLOR_SHOTS") {
            runner.render_to_file(PathBuf::from(dir).join(format!("{name}.png")));
        }
    }
    drop(engine);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ads_are_marked_in_downloads() {
    let dir = std::env::temp_dir().join(format!("audiphony-ads-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let library = Library::open(&dir).unwrap();
    let podcast = fill(&library).unwrap();
    let episodes = library.episodes_of(podcast).unwrap();
    let (streamed, id) = (episodes[0].episode.id, episodes[5].episode.id);
    library.set_current(Some(id)).unwrap();
    drop(library);
    let engine = Engine::start(&dir).unwrap();
    let start = |route: Route| {
        let ui = engine.clone();
        let app = move || {
            use_init_theme(|| theme(true));
            use_app(ui.clone());
            let route = route.clone();
            Router::<Route>::new(move || RouterConfig::default().with_initial_path(route.clone()))
                .into_element()
        };
        let size = Size2D::new(360., 760.);
        let (mut runner, _) = freya_testing::TestingRunner::new(app, size, |_| {}, 1.);
        runner.sync_and_update();
        runner.sync_and_update();
        runner
    };
    let place = |runner: &freya_testing::TestingRunner, text: &str| {
        runner.find(|node, element| {
            let label = Label::try_downcast(element)?;
            (label.text == text).then(|| node.layout().area.center())
        })
    };
    let press = |runner: &mut freya_testing::TestingRunner, text: &str| {
        let at = place(runner, text).unwrap_or_else(|| panic!("no {text}"));
        let at = (f64::from(at.x), f64::from(at.y));
        runner.press_touch_at(at);
        runner.release_touch_at(at);
        runner.sync_and_update();
    };
    assert!(place(&start(Route::Episode { id: streamed.0 }), "Mark ads").is_none());
    let mut runner = start(Route::Episode { id: id.0 });
    press(&mut runner, "Mark ads");
    let ads = || engine.library().ads(id).unwrap();
    for (from, to) in [(0, 30_000), (3_725_000, 3_790_000)] {
        engine.player().send(Command::SeekTo(from));
        press(&mut runner, "An ad starts here");
        wait_for(&mut runner, |_| ads().started_ms.is_some());
        engine.player().send(Command::SeekTo(to));
        let end = format!("The ad from {} ends here", crate::fmt::clock(from));
        wait_for(&mut runner, |runner| place(runner, &end).is_some());
        press(&mut runner, &end);
        wait_for(&mut runner, |_| ads().started_ms.is_none());
        wait_for(&mut runner, |runner| {
            place(runner, "An ad starts here").is_some()
        });
    }
    let segments: Vec<_> = (ads().segments.iter())
        .map(|s| (s.start_ms, s.end_ms))
        .collect();
    assert_eq!(segments, [(0, 30_000), (3_725_000, 3_790_000)]);
    assert!(place(&runner, "Send").is_some());
    if let Some(dir) = std::env::var_os("ADS_SHOTS").map(PathBuf::from) {
        runner.render_to_file(dir.join("ads.png"));
        start(Route::Player).render_to_file(dir.join("player.png"));
        start(Route::Episode { id: id.0 }).render_to_file(dir.join("episode.png"));
    }
    let _ = std::fs::remove_dir_all(dir);
}
