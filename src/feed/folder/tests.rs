use std::{path::PathBuf, time::Duration};

use lofty::{
    config::WriteOptions,
    picture::{MimeType, Picture},
};

use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("podmaster-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn feed(place: &str) -> (Feed, Validators) {
    match read(place, None).unwrap() {
        Fetched::Feed(feed, validators) => (feed, validators),
        Fetched::NotModified => panic!("nothing was known"),
    }
}

fn titles(feed: &Feed) -> Vec<&str> {
    feed.episodes.iter().map(|e| e.title.as_str()).collect()
}

#[test]
fn lists_audio_without_tags() {
    let dir = temp_dir("folder");
    let place = dir.to_str().unwrap();
    assert!(read(place, None).is_err());
    std::fs::create_dir(dir.join("sub.mp3")).unwrap();
    for name in ["2.mp3", "1.MP3", "._1.mp3", "notes.txt", "Cover.jpg"] {
        std::fs::write(dir.join(name), "x").unwrap();
        let file = std::fs::File::options().write(true).open(dir.join(name));
        let at = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000);
        file.unwrap().set_modified(at).unwrap();
    }
    let (first, known) = feed(place);
    assert_eq!(first.title, dir.file_name().unwrap().to_str().unwrap());
    assert_eq!(titles(&first), ["2", "1"]);
    assert_eq!(first.episodes[0].published, 1_000_000);
    assert_eq!(first.episodes[0].guid, "2.mp3");
    assert!(first.image.unwrap().ends_with("Cover.jpg"));

    let etag = known.etag.as_deref();
    assert_eq!(read(place, etag).unwrap(), Fetched::NotModified);
    std::fs::write(dir.join("3.ogg"), "x").unwrap();
    assert_ne!(read(place, etag).unwrap(), Fetched::NotModified);
    assert!(read("/nowhere/at/all", None).is_err());
}

#[test]
fn reads_only_whole_dates() {
    assert_eq!(day("1970-01-02"), Some(86_400));
    assert_eq!(day("1970-01-02T10:00:00"), Some(86_400));
    assert_eq!(day("1970"), None);
}

#[test]
#[ignore = "needs ffmpeg"]
fn reads_tags_and_pictures() {
    let dir = temp_dir("tags");
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::new(64, 64)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    for (name, title) in [("a.mp3", "First"), ("b.m4a", "Second")] {
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=duration=3"])
            .args(["-metadata", &format!("title={title}")])
            .args(["-metadata", "artist=Ana", "-metadata", "comment=Hello"])
            .args(["-metadata", "date=2020-05-04"])
            .arg(dir.join(name))
            .status()
            .unwrap();
        assert!(made.success());
        let mut tags = tags(dir.join(name).to_str().unwrap(), "").unwrap();
        let picture = Picture::unchecked(png.get_ref().clone())
            .mime_type(MimeType::Png)
            .build();
        tags.primary_tag_mut().unwrap().push_picture(picture);
        tags.save_to_path(dir.join(name), WriteOptions::default())
            .unwrap();
    }
    let (feed, _) = feed(dir.to_str().unwrap());
    assert_eq!(titles(&feed), ["Second", "First"]);
    assert_eq!(feed.author.as_deref(), Some("Ana"));
    for episode in &feed.episodes {
        assert_eq!(episode.published, 1_588_550_400);
        assert_eq!(episode.notes, "Hello");
        assert_eq!(episode.duration_ms.unwrap() / 100, 30, "{episode:?}");
        let picture = picture(&episode.audio[0].url, 1 << 20).unwrap();
        assert_eq!(image::load_from_memory(&picture).unwrap().width(), 64);
    }
    assert!(feed.image.unwrap().ends_with("a.mp3"));
}
