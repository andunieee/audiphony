//! With a script in the place of `yt-dlp`.

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use super::*;

/// Says what is in `answer` and `errors` next to it, and keeps what it was asked in `asked`.
pub fn fake(dir: &Path) -> YouTube {
    std::fs::create_dir_all(dir).unwrap();
    let script = dir.join("yt-dlp");
    let body =
        "#!/bin/sh\ncd \"$(dirname \"$0\")\"\necho \"$@\" >> asked\ncat errors >&2\ncat answer\n";
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, PermissionsExt::from_mode(0o755)).unwrap();
    say(dir, "", "");
    YouTube::with(script.to_string_lossy().into_owned())
}

pub fn say(dir: &Path, answer: &str, errors: &str) {
    std::fs::write(dir.join("answer"), answer).unwrap();
    std::fs::write(dir.join("errors"), errors).unwrap();
}

/// A channel with these videos, as `yt-dlp` lists it.
pub fn channel(videos: &[(&str, u64)]) -> String {
    let entries: Vec<_> = videos
        .iter()
        .map(|(id, at)| {
            serde_json::json!({"id": id, "title": format!("Video {id}"), "duration": 90,
                "timestamp": at, "live_status": null, "availability": null})
        })
        .collect();
    let channel = serde_json::json!({
        "id": "UCabc", "channel_id": "UCabc", "channel": "Show", "title": "Show - Videos",
        "description": "One <b>\ntwo", "entries": entries, "thumbnails": [
            {"url": "https://a.com/banner", "width": 2000, "height": 300},
            {"url": "https://a.com/small", "width": 90, "height": 90},
            {"url": "https://a.com/avatar", "width": 900, "height": 900},
            {"url": "https://a.com/unknown", "id": "avatar_uncropped"}]});
    format!("{channel}\nnull\n")
}

fn temp_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("podmaster-youtube-{name}-{}", std::process::id()))
}

#[tokio::test]
async fn lists_channels() {
    let dir = temp_dir("lists");
    let youtube = fake(&dir);
    let no_streams = "ERROR: [youtube:tab] @show: This channel does not have a streams tab\n";
    say(
        &dir,
        &channel(&[("b", 20), ("a", 10), ("b", 20)]),
        no_streams,
    );
    let first = youtube.fetch("@show", &Synced::default(), Reach::New).await;
    let Fetched::Feed(feed, known) = first.unwrap() else {
        panic!("no feed")
    };
    assert_eq!((feed.title.as_str(), feed.author), ("Show", None));
    assert_eq!(crate::fmt::html_to_text(&feed.description), "One <b>\ntwo");
    assert_eq!(feed.image.as_deref(), Some("https://a.com/avatar"));
    assert_eq!(feed.source, Some(source("channel/UCabc".into())));
    let guids: Vec<_> = feed.episodes.iter().map(|e| e.guid.as_str()).collect();
    assert_eq!(guids, ["b", "a"]);
    let one = &feed.episodes[0];
    assert_eq!((one.duration_ms, one.published), (Some(90_000), 20));
    assert_eq!(one.audio[0].url, "https://www.youtube.com/watch?v=b");
    assert!(one.audio[0].is_page);

    youtube
        .fetch("channel/UCabc", &known, Reach::New)
        .await
        .unwrap();
    let asked = std::fs::read_to_string(dir.join("asked")).unwrap();
    let asked: Vec<_> = asked.lines().collect();
    assert!(asked[0].contains("--playlist-end=200 "));
    assert!(asked[0].ends_with(
        "-- https://www.youtube.com/@show/videos https://www.youtube.com/@show/streams"
    ));
    assert!(asked[1].contains("--playlist-end=30 "));

    say(&dir, "null\n", no_streams);
    let error = youtube
        .fetch("@show", &known, Reach::New)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(error, "YouTube: This channel does not have a streams tab");
    say(
        &dir,
        "null\n",
        "WARNING: x: HTTP Error 403: Forbidden\nERROR: [youtube] x: No formats",
    );
    let error = youtube.look_up("x").await.unwrap_err().to_string();
    assert!(error.contains("refuses"), "{error}");
    std::fs::remove_file(dir.join("asked")).unwrap();
    say(&dir, "null", "ERROR: [youtube] x: Video unavailable");
    let error = youtube.look_up("x").await.unwrap_err().to_string();
    assert_eq!(error, "YouTube: Video unavailable");
    let asked = std::fs::read_to_string(dir.join("asked")).unwrap();
    let quick: Vec<_> = asked.lines().map(|line| line.contains(QUICK)).collect();
    assert_eq!(quick, [true, false]);
    let missing = YouTube::with(dir.join("none").to_string_lossy().into_owned());
    let error = missing.look_up("x").await.unwrap_err().to_string();
    assert!(error.contains("not installed"), "{error}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reads_playlists() {
    let playlist = serde_json::json!({"id": "PLabc", "channel_id": "UCabc", "channel": "Ana",
        "title": "Talks", "thumbnails": [{"url": "https://a.com/1", "width": 336, "height": 188}],
        "entries": [
            {"id": "a", "title": "Fine"},
            {"id": "b", "title": "[Private video]"},
            {"id": "c", "title": "Soon", "live_status": "is_upcoming"},
            {"id": "d", "title": "Members", "availability": "subscriber_only"},
            {"id": "e", "title": "Was live", "live_status": "was_live"}]});
    let feed = feed(&[playlist]).unwrap();
    assert_eq!(
        (feed.title.as_str(), feed.author.as_deref()),
        ("Talks", Some("Ana"))
    );
    assert_eq!(feed.image.as_deref(), Some("https://a.com/1"));
    assert_eq!(feed.source, Some(source("playlist?list=PLabc".into())));
    let titles: Vec<_> = feed.episodes.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, ["Fine", "Was live"]);
}

#[test]
fn parses_addresses() {
    for (input, path) in [
        ("@Show", "@show"),
        ("youtube.com/@Show/videos", "@show"),
        (
            "https://m.youtube.com/channel/UCa-b_c?si=x",
            "channel/UCa-b_c",
        ),
        ("https://www.youtube.com/c/Show", "c/Show"),
        (
            "https://www.youtube.com/playlist?list=PLabc",
            "playlist?list=PLabc",
        ),
        (
            "https://www.youtube.com/watch?v=x&list=PLabc",
            "playlist?list=PLabc",
        ),
        (
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCabc",
            "channel/UCabc",
        ),
    ] {
        let parsed = parse(input).unwrap();
        assert_eq!(parsed, Some(source(path.into())), "{input}");
        assert_eq!(parse(&address(path)).unwrap(), parsed, "{input}");
    }
    for input in [
        "https://youtu.be/x",
        "https://www.youtube.com/watch?v=x&list=RDx",
        "@a b",
    ] {
        assert!(parse(input).is_err(), "{input}");
    }
    for input in ["https://a.com/@show", "npub1", "a.com"] {
        assert_eq!(parse(input).unwrap(), None, "{input}");
    }
}

#[tokio::test]
async fn goes_back_to_what_it_knows() {
    let dir = temp_dir("gap");
    let youtube = fake(&dir);
    let videos = |from: u64, to: u64| {
        let ids: Vec<_> = (from..to).rev().map(|i| (format!("v{i}"), i)).collect();
        let ids: Vec<_> = ids.iter().map(|(id, at)| (id.as_str(), *at)).collect();
        channel(&ids)
    };
    let counts = || {
        let asked = std::fs::read_to_string(dir.join("asked")).unwrap();
        std::fs::remove_file(dir.join("asked")).unwrap();
        let counts = asked.lines().map(|line| {
            let (_, count) = line.split_once("--playlist-end=").unwrap();
            count.split(' ').next().unwrap().parse().unwrap()
        });
        counts.collect::<Vec<usize>>()
    };
    let read = async |known: &Synced| {
        let read = youtube
            .fetch("channel/UCabc", known, Reach::New)
            .await
            .unwrap();
        let Fetched::Feed(_, marks) = read else {
            panic!("no feed")
        };
        marks
    };
    say(&dir, &videos(0, 40), "");
    let known = read(&Synced::Never).await;
    assert_eq!(counts(), [200]);
    say(&dir, &videos(5, 45), "");
    read(&known).await;
    assert_eq!(counts(), [30]);
    say(&dir, &videos(100, 140), "");
    let known = read(&known).await;
    assert_eq!(counts(), [30, 200]);
    read(&known).await;
    assert_eq!(counts(), [30]);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn reads_one_video() {
    let dir = temp_dir("single");
    let youtube = fake(&dir);
    let mut video = serde_json::json!({"id": "abc", "title": "One", "channel": "Show", "channel_id": "UCabc",
        "timestamp": 7, "duration": 19, "live_status": "not_live", "availability": "public",
        "description": "a <b>", "chapters": [{"start_time": 1, "title": "Intro"}]});
    say(&dir, &video.to_string(), "");
    let feed = youtube.single("abc").await.unwrap();
    assert_eq!(feed.title, "Show");
    assert_eq!(feed.source, Some(source("channel/UCabc".into())));
    let [one] = &feed.episodes[..] else {
        panic!("{:?}", feed.episodes)
    };
    assert_eq!((one.guid.as_str(), one.published), ("abc", 7));
    assert_eq!(one.notes, "a &lt;b&gt;");
    assert!(matches!(&one.chapters, Some(FeedChapters::Here(c)) if c.len() == 1));
    video["live_status"] = "is_upcoming".into();
    say(&dir, &video.to_string(), "");
    assert!(youtube.single("abc").await.is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn goes_further_back() {
    let dir = temp_dir("older");
    let youtube = fake(&dir);
    let ids: Vec<_> = (0..450u64).rev().map(|i| (format!("v{i}"), i)).collect();
    let listing = |count: usize| {
        let some = ids[..count].iter().map(|(id, at)| (id.as_str(), *at));
        say(&dir, &channel(&some.collect::<Vec<_>>()), "");
    };
    let read = async |known: &Synced, reach: Reach| {
        let read = youtube.fetch("channel/UCabc", known, reach).await.unwrap();
        let Fetched::Feed(feed, synced) = read else {
            panic!("no feed")
        };
        let Synced::YouTube { depth, .. } = synced else {
            panic!("{synced:?}")
        };
        (feed.episodes.len(), depth, synced)
    };
    listing(200);
    let (_, depth, known) = read(&Synced::Never, Reach::New).await;
    assert_eq!(depth, Some(200));
    listing(30);
    let (_, depth, known) = read(&known, Reach::New).await;
    assert_eq!(depth, Some(200));
    listing(400);
    let (count, depth, known) = read(&known, Reach::Older).await;
    assert_eq!((count, depth), (400, Some(400)));
    listing(450);
    let (count, depth, known) = read(&known, Reach::Older).await;
    assert_eq!((count, depth), (450, None));
    listing(30);
    assert_eq!(read(&known, Reach::New).await.1, None);
    listing(450);
    assert_eq!(read(&known, Reach::All).await.1, None);
    let asked = std::fs::read_to_string(dir.join("asked")).unwrap();
    for (line, count) in asked.lines().zip([200, 30, 400, 600, 30, ALL_VIDEOS]) {
        assert!(line.contains(&format!("--playlist-end={count} ")), "{line}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
