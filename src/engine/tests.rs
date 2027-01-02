//! Against a small HTTP server on this machine.

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
};

use super::*;
use crate::downloads::DownloadState;

/// Mime, body and after how many bytes to hang up.
type Page = (String, Vec<u8>, Option<usize>);
type Pages = Arc<Mutex<HashMap<String, Page>>>;

struct Server {
    url: String,
    pages: Pages,
    ranges: Arc<Mutex<Vec<usize>>>,
    /// The last user agent to ask for each path.
    agents: Arc<Mutex<HashMap<String, String>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let pages = Pages::default();
        let served = pages.clone();
        let ranges = Arc::<Mutex<Vec<usize>>>::default();
        let asked = ranges.clone();
        let agents = Arc::<Mutex<HashMap<_, _>>>::default();
        let seen = agents.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = lines.next().unwrap().unwrap();
                let path = request.split(' ').nth(1).unwrap();
                let (mut from, mut until, mut ranged) = (0, usize::MAX, false);
                for line in lines {
                    let line = line.unwrap().to_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(agent) = line.strip_prefix("user-agent: ") {
                        seen.lock().unwrap().insert(path.into(), agent.into());
                    }
                    if let Some(range) = line.strip_prefix("range: bytes=") {
                        let (start, end) = range.split_once('-').unwrap();
                        from = start.parse().unwrap();
                        until = end.parse().map_or(usize::MAX, |end: usize| end + 1);
                        ranged = true;
                        if from > 0 {
                            asked.lock().unwrap().push(from);
                        }
                    }
                }
                let page = served.lock().unwrap().get(path).cloned();
                let (status, (mime, body, cut)) = match page {
                    Some(page) if ranged => ("206 Partial Content", page),
                    Some(page) => ("200 OK", page),
                    None => ("404 Not Found", ("text/plain".into(), vec![], None)),
                };
                let until = until.min(body.len());
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nETag: \"1\"\r\nContent-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n",
                    until - from,
                    until.saturating_sub(1),
                    body.len(),
                );
                let end = cut.map_or(until, |cut| (from + cut).min(until));
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body[from..end]);
            }
        });
        Self {
            url,
            pages,
            ranges,
            agents,
        }
    }

    fn serve(&self, path: &str, mime: &str, body: impl Into<Vec<u8>>) {
        let page = (mime.to_owned(), body.into(), None);
        self.pages.lock().unwrap().insert(path.into(), page);
    }

    fn serve_feed(&self, episodes: &[&str]) {
        let url = &self.url;
        let items: String = episodes
            .iter()
            .map(|name| {
                format!(
                    r#"<item><title>{name}</title><guid>{name}</guid><enclosure url="{url}/{name}.mp3" type="audio/mpeg"/></item>"#
                )
            })
            .collect();
        self.serve(
            "/feed",
            "application/rss+xml",
            format!(
                r#"<rss version="2.0"><channel><title>Show</title><link>{url}</link><description>d</description><image><url>{url}/cover.png</url><title>c</title><link>{url}</link></image>{items}</channel></rss>"#
            ),
        );
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("audiphony-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("waited too long for {what}");
}

#[test]
fn subscribes_refreshes_and_downloads() {
    let dir = temp_dir("engine");
    let server = Server::start();
    server.serve_feed(&["one"]);
    server.serve("/one.mp3", "audio/mpeg", vec![7; 300_000]);
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::new(900, 900)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    server.serve("/cover.png", "image/png", png.into_inner());

    let engine = Engine::start(&dir).unwrap();
    let rt = Runtime::new().unwrap();
    let feed = format!("{}/feed", server.url);
    let id = rt.block_on(engine.subscribe(feed.clone())).unwrap();
    assert_eq!(rt.block_on(engine.subscribe(feed)).unwrap(), id);
    assert!(
        rt.block_on(engine.subscribe(format!("{}/none", server.url)))
            .is_err()
    );
    let podcast = engine.library().podcast(id).unwrap().unwrap();
    wait("the cover", || {
        engine.cover(podcast.image.as_deref()).is_some()
    });

    server.serve_feed(&["one", "two"]);
    drop(engine.refresh(None));
    wait("the new episode", || {
        engine.library().inbox().unwrap().len() == 1
    });

    let episodes = engine.library().episodes_of(id).unwrap();
    let state = |i: usize| {
        let download = engine.library().download(episodes[i].episode.id);
        download.map(|d| d.state)
    };
    engine.download(episodes[0].episode.id);
    engine.download(episodes[1].episode.id);
    wait("the downloads", || {
        [0, 1]
            .iter()
            .all(|i| state(*i) != Some(DownloadState::Pending))
    });
    assert_eq!(state(0), Some(DownloadState::Done));
    assert!(matches!(state(1), Some(DownloadState::Failed { .. })));
    let file = engine.library().download(episodes[0].episode.id);
    let file = file.unwrap().file;
    assert_eq!(std::fs::metadata(&file).unwrap().len(), 300_000);
    wait("the log", || engine.library().log().unwrap().len() == 3);
    let agents = server.agents.lock().unwrap().clone();
    assert_eq!(agents["/feed"], USER_AGENT.to_lowercase());
    assert!(agents["/one.mp3"].chars().all(|c| c.is_ascii_lowercase()));
    let device = engine.library().device().unwrap();
    let state = std::fs::read_to_string(dir.join("state.json")).unwrap();
    assert!(state.contains(&device.to_string()));

    engine.set_updates(id, false);
    server.serve_feed(&["one", "two", "off"]);
    rt.block_on(engine.refresh_where(|_, _| true));
    assert_eq!(engine.library().episodes_of(id).unwrap().len(), 2);
    server.serve_feed(&["one", "two"]);
    engine.library().set_updates(id, true).unwrap();
    rt.block_on(engine.refresh_where(|_, _| true));

    engine.archive(id);
    assert!(file.exists());
    assert!(!engine.export().unwrap().contains(&server.url));
    server.serve_feed(&["one", "two", "three"]);
    rt.block_on(engine.refresh_where(|_, _| true));
    let count = || engine.library().episodes_of(id).unwrap().len();
    assert_eq!(count(), 2);
    let feed = format!("{}/feed", server.url);
    assert_eq!(rt.block_on(engine.subscribe(feed)).unwrap(), id);
    assert!(!engine.library().podcast(id).unwrap().unwrap().archived);
    assert_eq!(count(), 3);

    engine.delete_podcast(id);
    assert_eq!(count(), 0);
    assert!(!file.exists());
    assert!(engine.cover(podcast.image.as_deref()).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn downloads_wait_for_wifi() {
    let dir = temp_dir("wifi");
    let server = Server::start();
    server.serve_feed(&["one", "two"]);
    server.serve("/one.mp3", "audio/mpeg", vec![7; 300_000]);
    server.serve("/two.mp3", "audio/mpeg", vec![7; 300_000]);
    let engine = Engine::start(&dir).unwrap();
    let rt = Runtime::new().unwrap();
    let feed = format!("{}/feed", server.url);
    let id = rt.block_on(engine.subscribe(feed)).unwrap();
    let episodes = engine.library().episodes_of(id).unwrap();
    let (one, two) = (episodes[0].episode.id, episodes[1].episode.id);
    let state = |id| engine.library().download(id).map(|d| d.state);

    engine.network_changed(false);
    engine.download_on_wifi(one);
    engine.download(two);
    wait("the one for now", || {
        state(two) == Some(DownloadState::Done)
    });
    assert_eq!(state(one), Some(DownloadState::Waiting));

    engine.network_changed(true);
    engine.network_changed(false);
    let there = [Some(DownloadState::Waiting), Some(DownloadState::Done)];
    assert!(there.contains(&state(one)));
    engine.network_changed(true);
    wait("the one for Wi-Fi", || {
        state(one) == Some(DownloadState::Done)
    });
    let files = std::fs::read_dir(dir.join("audio")).unwrap();
    let extensions = files.map(|file| file.unwrap().path().extension().unwrap().to_owned());
    let mut extensions: Vec<_> = extensions.collect();
    extensions.sort();
    assert_eq!(extensions, ["ads", "ads", "mp3", "mp3"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// Plays silence through libmpv.
#[test]
#[ignore = "needs libmpv and ffmpeg"]
fn streams_and_plays_a_file() {
    use crate::player::Status;

    let dir = temp_dir("play");
    std::fs::create_dir_all(&dir).unwrap();
    let mp3 = dir.join("tone.mp3");
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono",
        ])
        .args(["-t", "8"])
        .arg(&mp3)
        .status()
        .unwrap();
    assert!(made.success());
    let server = Server::start();
    server.serve_feed(&["one", "two"]);
    let tone = std::fs::read(mp3).unwrap();
    server.serve("/one.mp3", "audio/mpeg", tone.clone());
    server.serve("/two.mp3", "audio/mpeg", tone);

    let engine = Engine::start(&dir).unwrap();
    let rt = Runtime::new().unwrap();
    let id = rt
        .block_on(engine.subscribe(format!("{}/feed", server.url)))
        .unwrap();
    let episodes = engine.library().episodes_of(id).unwrap();
    let (one, two) = (episodes[0].episode.id, episodes[1].episode.id);
    engine.download(two);
    wait("the download", || {
        let download = engine.library().download(two).unwrap();
        download.state == DownloadState::Done
    });
    engine.change(|library| {
        library.set_speed(200)?;
        library.enqueue(two, false)
    });

    let state = engine.player().state();
    let playing = |id| {
        let state = state.borrow();
        state.status == Status::Playing && state.now.as_ref().is_some_and(|n| n.episode == id)
    };
    engine.player().send(Command::Play(one));
    wait("the stream", || playing(one));
    wait("the stream to advance", || {
        state.borrow().position_ms > 1_500
    });
    assert!((7_900..8_200).contains(&state.borrow().duration_ms.unwrap()));
    engine.player().send(Command::Toggle);
    wait("the pause", || state.borrow().status == Status::Paused);
    let at = state.borrow().position_ms;
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(state.borrow().position_ms, at);
    assert_eq!(
        engine
            .library()
            .episode(one)
            .unwrap()
            .unwrap()
            .episode
            .position_ms,
        at
    );
    engine.player().send(Command::SeekTo(6_000));
    engine.player().send(Command::Toggle);
    server.pages.lock().unwrap().clear();
    wait("the downloaded file", || playing(two));
    assert!(
        engine
            .library()
            .episode(one)
            .unwrap()
            .unwrap()
            .episode
            .played
    );
    engine.player().shutdown();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn resumes_a_download_that_breaks() {
    let dir = temp_dir("resume");
    let server = Server::start();
    server.serve_feed(&["one"]);
    let body: Vec<u8> = (0..500_000u32).map(|i| (i % 251) as u8).collect();
    let page = ("audio/mpeg".to_owned(), body.clone(), Some(200_000));
    server.pages.lock().unwrap().insert("/one.mp3".into(), page);
    let engine = Engine::start(&dir).unwrap();
    let rt = Runtime::new().unwrap();
    let id = rt
        .block_on(engine.subscribe(format!("{}/feed", server.url)))
        .unwrap();
    let episode = engine.library().episodes_of(id).unwrap()[0].episode.id;
    engine.download(episode);
    wait("the download", || {
        let download = engine.library().download(episode).unwrap();
        download.state == DownloadState::Done
    });
    let file = engine.library().download(episode).unwrap().file;
    assert!(std::fs::read(&file).unwrap() == body);
    assert!(!server.ranges.lock().unwrap().is_empty());

    engine.change(|library| library.change_settings(|s| s.delete_played = true));
    engine.set_played(episode, true);
    assert!(!file.exists());
    assert!(engine.library().download(episode).is_none());
    let left = std::fs::read_dir(dir.join("audio")).unwrap().count();
    assert_eq!(left, 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn imports_and_exports_subscriptions() {
    let dir = temp_dir("opml");
    let server = Server::start();
    server.serve_feed(&["one"]);
    let engine = Engine::start(&dir).unwrap();
    let mut notices = engine.notices();
    let feed = format!("{}/feed", server.url);
    let missing = format!("{}/none", server.url);
    engine.import(&opml::write([("A", &*feed), ("B", &*missing)]));
    let mut last = None;
    wait("the import", || engine.library().log().unwrap().len() == 1);
    wait("the podcast", || {
        engine.library().podcasts().unwrap().len() == 1
    });
    std::thread::sleep(Duration::from_millis(100));
    while let Ok(notice) = notices.try_recv() {
        last = Some(notice);
    }
    let last = last.unwrap();
    assert!(last.is_error && last.text.starts_with("Imported 1 podcast, 1 failed"));
    assert_eq!(opml::read(&engine.export().unwrap()).unwrap(), [feed]);

    server.serve_feed(&["one", "two"]);
    let id = engine.library().podcasts().unwrap()[0].podcast.id;
    assert_eq!(engine.refresh_in_background(), ["Show: two"]);
    assert!(engine.refresh_in_background().is_empty());
    server.serve_feed(&["one", "two", "three"]);
    engine.change(|library| library.change_podcast(id, |p| p.arrivals = Arrivals::Nowhere));
    assert!(engine.refresh_in_background().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn fetches_chapters_when_asked() {
    let dir = temp_dir("chapters");
    let server = Server::start();
    let url = &server.url;
    server.serve(
        "/feed",
        "application/rss+xml",
        format!(
            r#"<rss version="2.0" xmlns:podcast="https://podcastindex.org/namespace/1.0"><channel><title>Show</title><link>{url}</link><description>d</description><item><title>a</title><guid>a</guid><enclosure url="{url}/a.mp3" type="audio/mpeg"/><podcast:chapters url="{url}/a.json" type="application/json+chapters"/></item></channel></rss>"#
        ),
    );
    let json = r#"{"chapters":[{"startTime":0,"title":"Intro"},{"startTime":5,"title":"Rest"}]}"#;
    server.serve("/a.json", "application/json+chapters", json);
    let engine = Engine::start(&dir).unwrap();
    let rt = Runtime::new().unwrap();
    let id = rt
        .block_on(engine.subscribe(format!("{url}/feed")))
        .unwrap();
    let episode = engine.library().episodes_of(id).unwrap()[0].episode.id;
    engine.load_chapters(episode);
    wait("the chapters", || {
        let view = engine.library().episode(episode).unwrap().unwrap();
        view.episode.chapters.len() == 2
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn plays_and_downloads_videos() {
    use crate::feed::youtube::tests::{channel, fake, say};

    let dir = temp_dir("videos");
    let tool = dir.join("tool");
    let youtube = fake(&tool);
    let net = Net {
        youtube,
        ..Net::new(http_client().unwrap())
    };
    let server = Server::start();
    let body: Vec<u8> = (0..450_000u32).map(|i| (i % 251) as u8).collect();
    server.serve("/audio", "audio/mp4", body.clone());
    let engine = Engine::with(&dir.join("data"), net).unwrap();
    let rt = Runtime::new().unwrap();

    say(&tool, &channel(&[("a", now())]), "");
    let id = rt.block_on(engine.subscribe("@show".into())).unwrap();
    let again = "https://www.youtube.com/channel/UCabc".to_owned();
    assert_eq!(rt.block_on(engine.subscribe(again)).unwrap(), id);
    assert_eq!(
        rt.block_on(engine.subscribe("@renamed".into())).unwrap(),
        id
    );
    say(&tool, &channel(&[("b", now()), ("a", now())]), "");
    assert!(engine.refresh_in_background().is_empty());
    engine.change(|library| library.change_podcast(id, |p| p.checked_at = 0));
    assert_eq!(engine.refresh_in_background(), ["Show: Video b"]);

    let video = serde_json::json!({"url": format!("{}/audio", server.url), "timestamp": 77,
        "description": "Notes", "chapters": [{"start_time": 0.0, "end_time": 5.0, "title": "Intro"}]});
    say(&tool, &video.to_string(), "");
    let episode = engine.library().episodes_of(id).unwrap()[0].episode.id;
    engine.download(episode);
    wait("the download", || {
        let download = engine.library().download(episode).unwrap();
        assert!(
            !matches!(download.state, DownloadState::Failed { .. }),
            "{download:?}"
        );
        download.state == DownloadState::Done
    });
    let file = engine.library().download(episode).unwrap().file;
    assert_eq!(file.extension().unwrap(), "m4a");
    assert!(std::fs::read(file).unwrap() == body);
    assert_eq!(
        *server.ranges.lock().unwrap(),
        [100_000, 200_000, 300_000, 400_000]
    );
    let view = engine.library().episode(episode).unwrap().unwrap();
    assert_eq!(view.episode.published, 77);
    assert_eq!(
        engine.library().note(episode).unwrap().unwrap().text,
        "Notes"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn follows_a_folder() {
    let (dir, folder) = (temp_dir("folder-engine"), temp_dir("folder-files"));
    std::fs::create_dir_all(&folder).unwrap();
    let write = |name: &str| std::fs::write(folder.join(name), "x").unwrap();
    write("one.mp3");
    write("two.mp3");
    image::RgbImage::new(900, 900)
        .save(folder.join("cover.png"))
        .unwrap();
    let engine = Engine::start(&dir).unwrap();
    let rt = Runtime::new().unwrap();
    let place = folder.to_str().unwrap().to_owned();
    let id = rt
        .block_on(engine.subscribe_to(Source::Folder { place }))
        .unwrap();
    let podcast = || engine.library().podcast(id).unwrap().unwrap();
    let guids = || {
        let episodes = engine.library().episodes_of(id).unwrap();
        let mut guids: Vec<_> = episodes.into_iter().map(|v| v.episode.guid).collect();
        guids.sort();
        guids
    };
    wait("the cover", || {
        engine.cover(podcast().image.as_deref()).is_some()
    });
    assert!(engine.library().inbox().unwrap().is_empty());
    assert!(engine.library().episodes_of(id).unwrap()[0].is_local());
    assert!(!engine.export().unwrap().contains("folder-files"));

    write("three.mp3");
    std::fs::File::options()
        .write(true)
        .open(folder.join("three.mp3"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000))
        .unwrap();
    std::fs::remove_file(folder.join("one.mp3")).unwrap();
    rt.block_on(engine.refresh_one(podcast()));
    assert_eq!(guids(), ["three.mp3", "two.mp3"]);
    assert_eq!(engine.library().inbox().unwrap().len(), 1);

    std::fs::remove_dir_all(&folder).unwrap();
    rt.block_on(engine.refresh_one(podcast()));
    assert!(podcast().error.is_some());
    assert_eq!(guids().len(), 2);
}

#[test]
fn imports_from_antennapod() {
    let dir = temp_dir("antennapod");
    let (old, new) = (dir.join("old"), dir.join("new"));
    std::fs::create_dir_all(&old).unwrap();
    crate::library::tests::subscribe(&Library::open(&old).unwrap(), &["a", "b"]);
    let backup = dir.join("backup.db");
    antennapod::export_from(&old, &backup).unwrap();

    let engine = Engine::start(&new).unwrap();
    let mut notices = engine.notices();
    let mut told = |start: &str| {
        wait(start, || {
            let notice = notices.try_recv();
            notice.is_ok_and(|notice| notice.text.starts_with(start))
        });
    };
    engine.import_antennapod(backup.clone(), true);
    told("Imported 1 podcast, 2 episodes");
    assert!(!backup.exists());
    assert_eq!(engine.library().all_episodes().unwrap().len(), 2);
    std::fs::write(&backup, "something else").unwrap();
    engine.import_antennapod(backup.clone(), false);
    told("That is not an AntennaPod database");
    assert!(backup.exists());
    let _ = std::fs::remove_dir_all(dir);
}

fn podcast_at(place: Place) -> PodcastId {
    match place {
        Place::Podcast(id) => id,
        Place::Episode(id) => panic!("{id:?}"),
    }
}

fn episode_at(place: Place) -> EpisodeId {
    match place {
        Place::Episode(id) => id,
        Place::Podcast(id) => panic!("{id:?}"),
    }
}

#[test]
fn plays_without_subscribing() {
    let dir = temp_dir("preview");
    let server = Server::start();
    server.serve_feed(&["one", "two", "three"]);
    let engine = Engine::start(&dir).unwrap();
    let rt = Runtime::new().unwrap();
    let library = engine.library();
    let look = || rt.block_on(engine.look_up(format!("{}/feed", server.url)));
    let id = podcast_at(look().unwrap());
    let episodes = engine.episodes_of(id).unwrap();
    assert_eq!((id, episodes.len()), (podcast_at(look().unwrap()), 3));
    assert!(library.podcasts().unwrap().is_empty());
    engine.set_sort(id, Sort::Oldest);

    let two = &episodes[1];
    assert!(engine.notes(two.episode.id).unwrap().is_some());
    for _ in 0..2 {
        engine.act(two.episode.id, |engine, id| {
            engine.change(|library| library.enqueue(id, false));
        });
    }
    wait("the queue", || !library.queue_ids().is_empty());
    let kept = engine.current_podcast(id);
    assert_ne!(kept, id);
    assert_eq!(podcast_at(look().unwrap()), kept);
    let podcast = library.podcast(kept).unwrap().unwrap();
    assert!(podcast.archived && podcast.sort == Sort::Oldest);
    assert_eq!(library.episodes_of(kept).unwrap().len(), 3);
    assert_eq!(library.queue().unwrap()[0].episode.title, "two");
    assert_eq!(
        library.queue_ids(),
        [engine.current_episode(two.episode.id)]
    );
    assert!(library.inbox().unwrap().is_empty());

    engine.subscribe_here(id);
    assert!(!library.podcast(kept).unwrap().unwrap().archived);
    assert_eq!(library.podcasts().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn one_episode_does_not_hide_the_others() {
    use crate::feed::youtube::tests::{channel, fake, say};

    let dir = temp_dir("single");
    let tool = dir.join("tool");
    let youtube = fake(&tool);
    let net = Net {
        youtube,
        ..Net::new(http_client().unwrap())
    };
    let engine = Engine::with(&dir.join("data"), net).unwrap();
    let rt = Runtime::new().unwrap();
    let library = engine.library();
    let video = |id: &str| {
        let video = serde_json::json!({"id": id, "title": id, "channel": "Show",
            "channel_id": "UCabc", "timestamp": now(), "url": "http://127.0.0.1:1/x"});
        video.to_string()
    };
    let link = |id: &str| format!("https://youtu.be/{id}");
    let old = now() - 90 * 24 * 60 * 60;

    say(&tool, &video("new"), "");
    let id = episode_at(rt.block_on(engine.look_up(link("new"))).unwrap());
    assert!(library.podcasts().unwrap().is_empty());
    engine.act(id, |engine, id| {
        engine.change(|library| library.enqueue(id, false));
    });
    wait("the queue", || !library.queue_ids().is_empty());
    let podcast = library.podcasts().unwrap().remove(0).podcast;
    assert!(podcast.archived && podcast.is_partial());
    assert_eq!(library.episodes_of(podcast.id).unwrap().len(), 1);
    assert_eq!(
        episode_at(rt.block_on(engine.look_up(link("new"))).unwrap()),
        library.queue_ids()[0]
    );

    say(
        &tool,
        &channel(&[("new", now()), ("mid", old), ("old", old)]),
        "",
    );
    engine.complete(podcast.id);
    let count = || library.episodes_of(podcast.id).unwrap().len();
    wait("the other episodes", || count() == 3);
    let marks = library.podcast(podcast.id).unwrap().unwrap().synced;
    assert_ne!(marks, Synced::Never);
    assert!(engine.take_news().is_empty());

    say(&tool, &video("later"), "");
    let id = episode_at(rt.block_on(engine.look_up(link("later"))).unwrap());
    engine.act(id, |engine, id| engine.set_played(id, true));
    wait("the played one", || count() == 4);
    let now_there = library.podcast(podcast.id).unwrap().unwrap();
    assert_eq!((now_there.synced, now_there.archived), (marks, true));

    say(&tool, &video("alone").replace("UCabc", "UCxyz"), "");
    let id = episode_at(rt.block_on(engine.look_up(link("alone"))).unwrap());
    let other = engine.episode(id).unwrap().unwrap().episode.podcast;
    let listed = channel(&[("b", old), ("alone", now()), ("a", old)]);
    say(&tool, &listed.replace("UCabc", "UCxyz"), "");
    engine.complete(other);
    wait("the rest of the preview", || {
        engine.episodes_of(other).unwrap().len() == 3
    });
    assert_eq!(engine.episode(id).unwrap().unwrap().episode.title, "alone");
    engine.subscribe_here(other);
    wait("the subscription", || {
        library.podcasts().unwrap().len() == 2
    });
    let other = engine.current_podcast(other);
    wait("it out of the archive", || {
        !library.podcast(other).unwrap().unwrap().archived
    });
    assert_eq!(library.episodes_of(other).unwrap().len(), 3);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reads_nostr_web_addresses() {
    use crate::feed::nostr::{Nostr, tests::Relay};
    use ritualistic::{Kind, SecretKey};

    let dir = temp_dir("nip-ad");
    let server = Server::start();
    let rt = Runtime::new().unwrap();
    let (relay, url) = rt.block_on(Relay::start());
    let key = SecretKey::generate();
    relay.add(&key, Kind(10154), 1, &[&["title", "Show"]], "");
    relay.add_episode(&key, 5);
    relay.add_episode(&key, 6);
    let author = key.pubkey().to_hex();
    let place = |path: &str, filter: serde_json::Value| {
        let answer = serde_json::json!({path: {"filter": filter, "relays": [url]}});
        let place = format!("/.well-known/nostr.json?path={}", path.replace('/', "%2F"));
        server.serve(&place, "application/json", answer.to_string());
    };
    server.serve("/latest", "text/html", "<html></html>");
    place(
        "/latest",
        serde_json::json!({"kinds": [54], "authors": [author], "limit": 1}),
    );
    place(
        "/show",
        serde_json::json!({"kinds": [54], "authors": [author]}),
    );
    let net = Net {
        nostr: Nostr::with(vec![url.clone()]),
        ..Net::new(http_client().unwrap())
    };
    let engine = Engine::with(&dir, net).unwrap();
    let look = |path: &str| rt.block_on(engine.look_up(format!("{}{path}", server.url)));
    let episode = engine.episode(episode_at(look("/latest").unwrap()));
    let episode = episode.unwrap().unwrap();
    assert_eq!((&*episode.podcast, &*episode.episode.title), ("Show", "6"));
    let podcast = podcast_at(look("/show").unwrap());
    assert_eq!(engine.episodes_of(podcast).unwrap().len(), 2);
    assert!(look("/other").is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gets_older_episodes_on_sight() {
    use crate::{
        app::{Route, use_app},
        feed::youtube::tests::{channel, fake, say},
        ui::theme,
    };
    use freya::{prelude::*, router::*};

    let dir = temp_dir("older");
    let tool = dir.join("tool");
    let youtube = fake(&tool);
    let net = Net {
        youtube,
        ..Net::new(http_client().unwrap())
    };
    let engine = Engine::with(&dir.join("data"), net).unwrap();
    let rt = Runtime::new().unwrap();
    let library = engine.library();
    let old = now() - 90 * 24 * 60 * 60;
    say(&tool, &channel(&[("c", old), ("b", old - 1)]), "");
    let id = rt.block_on(engine.subscribe("@show".into())).unwrap();
    let podcast = || library.podcast(id).unwrap().unwrap();
    let count = || library.episodes_of(id).unwrap().len();
    assert_eq!((podcast().depth(), count()), (None, 2));

    let newest = vec!["c".to_owned()];
    let depth = Some(2);
    let synced = Synced::YouTube { newest, depth };
    library.change_podcast(id, |p| p.synced = synced).unwrap();
    let more = [("c", old), ("b", old - 1), ("a", old - 2)];
    say(&tool, "", "ERROR: [youtube] x: No luck");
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
    let settle = |runner: &mut freya_testing::TestingRunner| {
        runner.sync_and_update();
        runner.poll(Duration::from_millis(10), Duration::from_millis(700));
        runner.sync_and_update();
    };
    settle(&mut runner);
    assert!(podcast().error.is_some());
    let asked = || std::fs::read_to_string(tool.join("asked")).unwrap();
    let tries = asked().lines().count();
    settle(&mut runner);
    assert_eq!(asked().lines().count(), tries);
    if let Some(path) = std::env::var_os("OLDER_SHOT") {
        runner.render_to_file(path);
    }
    say(&tool, &channel(&more), "");
    let button = runner.find(|node, element| {
        let label = Label::try_downcast(element)?;
        (label.text.starts_with("Try again")).then(|| node.layout().area.center())
    });
    let at = button.unwrap();
    let at = (f64::from(at.x), f64::from(at.y));
    runner.press_touch_at(at);
    runner.release_touch_at(at);
    settle(&mut runner);
    assert_eq!((podcast().depth(), count()), (None, 3));

    let newest = vec!["c".to_owned()];
    let synced = Synced::YouTube { newest, depth };
    library.change_podcast(id, |p| p.synced = synced).unwrap();
    engine.changed();
    settle(&mut runner);
    assert_eq!(podcast().depth(), None);
    assert!(library.inbox().unwrap().is_empty() && engine.take_news().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn fetches_everything_again() {
    let dir = temp_dir("all");
    let server = Server::start();
    server.serve_feed(&["one", "two"]);
    let engine = Engine::start(&dir).unwrap();
    let rt = Runtime::new().unwrap();
    let library = engine.library();
    let feed = format!("{}/feed", server.url);
    let id = rt.block_on(engine.subscribe(feed)).unwrap();
    let one = library.episodes_of(id).unwrap()[0].episode.id;
    library.save_progress(one, 5_000, None).unwrap();
    server.serve_feed(&["one", "two", "three"]);
    let mut notices = engine.notices();
    engine.fetch_all(id);
    wait("the end", || {
        let notice = notices.try_recv();
        notice.is_ok_and(|notice| notice.text.ends_with("1 episode was missing"))
    });
    assert!(!engine.is_fetching(id));
    let kept = library.episode(one).unwrap().unwrap();
    assert_eq!(kept.episode.position_ms, 5_000);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reports_ads_in_downloads() {
    use crate::feed::nostr::{Nostr, tests::Relay};
    let dir = temp_dir("ads");
    let server = Server::start();
    server.serve_feed(&["one"]);
    server.serve("/one.mp3", "audio/mpeg", "hello");
    let rt = Runtime::new().unwrap();
    let (relay, url) = rt.block_on(Relay::start());
    let mut net = Net::new(http_client().unwrap());
    net.nostr = Nostr::with_ad_relay(url);
    let engine = Engine::with(&dir, net).unwrap();
    let library = engine.library();
    let feed = format!("{}/feed", server.url);
    let podcast = rt.block_on(engine.subscribe(feed)).unwrap();
    let id = library.episodes_of(podcast).unwrap()[0].episode.id;
    let mark = |ms| library.change_ads(id, |ads| ads.mark(ms));
    assert!(mark(0).is_err());

    engine.download(id);
    let done = || library.episode(id).unwrap().unwrap().can_mark_ads();
    wait("the download", done);
    assert!(library.ads(id).unwrap().url.is_some());
    library.change_settings(|s| s.delete_played = true).unwrap();
    for ms in [60_000, 90_500] {
        mark(ms).unwrap();
    }
    engine.set_played(id, true);
    assert!(done());

    engine.send_ads(id);
    wait("the report", || !engine.is_sending_ads(id));
    let [report] = &relay.events()[..] else {
        panic!("{:?}", relay.events());
    };
    let value = |key: &str| report.tags.find(key).unwrap()[1..].to_vec();
    assert_eq!(report.kind.0, 6412);
    assert_eq!(report.pubkey, library.nostr_key().unwrap().pubkey());
    let ids: Vec<_> = report.tags.find_all("i").map(|tag| &tag[1]).collect();
    assert!(ids[0].starts_with("podcast:guid:"));
    assert_eq!(ids[1], "podcast:item:guid:one");
    assert_eq!(value("url"), [format!("{}/one.mp3", server.url)]);
    assert_eq!(
        value("x"),
        ["2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"]
    );
    assert_eq!(value("segment"), ["60", "90.5"]);
    assert!(!done());
    let _ = std::fs::remove_dir_all(dir);
}
