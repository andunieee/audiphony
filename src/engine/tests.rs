//! Against a small HTTP server on this machine.

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
};

use super::*;

type Pages = Arc<Mutex<HashMap<String, (String, Vec<u8>)>>>;

struct Server {
    url: String,
    pages: Pages,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let pages = Pages::default();
        let served = pages.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = lines.next().unwrap().unwrap();
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let path = request.split(' ').nth(1).unwrap();
                let page = served.lock().unwrap().get(path).cloned();
                let (status, (mime, body)) = match page {
                    Some(page) => ("200 OK", page),
                    None => ("404 Not Found", ("text/plain".into(), vec![])),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        Self { url, pages }
    }

    fn serve(&self, path: &str, mime: &str, body: impl Into<Vec<u8>>) {
        let page = (mime.to_owned(), body.into());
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
    let dir = std::env::temp_dir().join(format!("podmaster-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn wait(what: &str, done: impl Fn() -> bool) {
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
    engine.refresh();
    wait("the new episode", || {
        engine.library().inbox().unwrap().len() == 1
    });

    let episodes = engine.library().episodes_of(id).unwrap();
    let state = |i: usize| {
        let download = engine.library().download(episodes[i].episode.id).unwrap();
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
    let file = dir
        .join("audio")
        .join(format!("{}.mp3", episodes[0].episode.id.0));
    assert_eq!(std::fs::metadata(&file).unwrap().len(), 300_000);
    wait("the log", || engine.library().log().unwrap().len() == 3);

    engine.unsubscribe(id);
    assert!(!file.exists());
    assert!(engine.cover(podcast.image.as_deref()).is_none());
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
        let download = engine.library().download(two).unwrap().unwrap();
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
        engine.library().episode(one).unwrap().unwrap().position_ms,
        at
    );
    engine.player().send(Command::SeekTo(6_000));
    engine.player().send(Command::Toggle);
    server.pages.lock().unwrap().clear();
    wait("the downloaded file", || playing(two));
    assert!(engine.library().episode(one).unwrap().unwrap().played);
    engine.player().shutdown();
    let _ = std::fs::remove_dir_all(dir);
}
