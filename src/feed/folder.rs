//! Folders of audio files on this device.

use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufReader, Read},
};

use anyhow::{Context, Result, bail};
use lofty::{
    file::{AudioFile, FileType, TaggedFile, TaggedFileExt},
    probe::Probe,
    tag::{Accessor, ItemKey},
};

use super::{Feed, FeedEpisode, Fetched, Validators};
use crate::store::{Audio, NotesFormat, Source};

const AUDIO: [&str; 13] = [
    "mp3", "m4a", "m4b", "mp4", "ogg", "oga", "opus", "aac", "flac", "wav", "webm", "aif", "aiff",
];
const IMAGES: [&str; 4] = ["jpg", "jpeg", "png", "webp"];
const COVER_NAMES: [&str; 4] = ["cover", "folder", "front", "album"];

struct Entry {
    /// A path, or an address of Android's.
    place: String,
    name: String,
    /// Unix seconds.
    modified: u64,
    size: u64,
}

impl Entry {
    fn split(&self) -> (&str, String) {
        let (stem, extension) = self.name.rsplit_once('.').unwrap_or((&self.name, ""));
        (stem, extension.to_lowercase())
    }

    fn is_audio(&self) -> bool {
        !self.name.starts_with('.') && AUDIO.contains(&self.split().1.as_str())
    }

    fn is_cover(&self) -> bool {
        let (stem, extension) = self.split();
        IMAGES.contains(&extension.as_str()) && COVER_NAMES.contains(&stem.to_lowercase().as_str())
    }
}

pub async fn fetch(place: &str, known: &Validators) -> Result<Fetched> {
    let (place, known) = (place.to_owned(), known.etag.clone());
    tokio::task::spawn_blocking(move || read(&place, known.as_deref())).await?
}

fn read(place: &str, known: Option<&str>) -> Result<Fetched> {
    let (title, mut files) = platform::list(place)?;
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let mut hasher = DefaultHasher::new();
    for file in &files {
        (&file.name, file.modified, file.size).hash(&mut hasher);
    }
    let etag = format!("{:016x}", hasher.finish());
    // A drive that is not there can look like an empty folder.
    if !files.iter().any(Entry::is_audio) {
        bail!("There are no audio files in that folder");
    }
    if known == Some(etag.as_str()) {
        return Ok(Fetched::NotModified);
    }
    let mut image = (files.iter())
        .find(|file| file.is_cover())
        .map(|file| file.place.clone());
    let mut artists = vec![];
    let mut episodes = vec![];
    for file in files.iter().filter(|file| file.is_audio()) {
        let tags = tags(&file.place, &file.split().1)
            .inspect_err(|e| log::warn!("no tags in {}: {e:#}", file.name))
            .ok();
        let tag = (tags.as_ref()).and_then(|tags| tags.primary_tag().or_else(|| tags.first_tag()));
        if image.is_none() && tag.is_some_and(|tag| tag.picture_count() > 0) {
            image = Some(file.place.clone());
        }
        let text = |text: Option<&str>| {
            let text = text?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        artists.push(text(tag.and_then(|tag| tag.artist()).as_deref()));
        let title = text(tag.and_then(|tag| tag.title()).as_deref());
        let date = tag.and_then(|tag| tag.get_string(ItemKey::RecordingDate));
        let duration = tags.as_ref().map(|t| t.properties().duration().as_millis());
        episodes.push(FeedEpisode {
            guid: file.name.clone(),
            title: title.unwrap_or_else(|| file.split().0.to_owned()),
            audio: vec![Audio {
                url: file.place.clone(),
                mime: None,
                is_page: false,
            }],
            image: None,
            link: None,
            duration_ms: duration.map(|ms| ms as u64).filter(|ms| *ms > 0),
            published: date.and_then(day).unwrap_or(file.modified),
            chapters: None,
            notes: text(tag.and_then(|tag| tag.comment()).as_deref()).unwrap_or_default(),
            notes_format: NotesFormat::Markdown,
            is_outline: false,
            event_id: None,
        });
    }
    // Newest first, as feeds are. Of files copied together, the last by name counts as the newest.
    episodes.reverse();
    episodes.sort_by_key(|episode| std::cmp::Reverse(episode.published));
    artists.dedup();
    let author = artists.pop().flatten().filter(|_| artists.is_empty());
    let feed = Feed {
        title,
        author,
        description: String::new(),
        website: None,
        image,
        episodes,
        source: None,
        deleted: HashSet::new(),
    };
    let validators = Validators {
        etag: Some(etag),
        last_modified: None,
    };
    Ok(Fetched::Feed(feed, validators))
}

fn tags(place: &str, extension: &str) -> Result<TaggedFile> {
    let mut probe = Probe::new(BufReader::new(platform::open(place)?));
    if let Some(kind) = FileType::from_ext(extension) {
        probe = probe.set_file_type(kind);
    }
    Ok(probe.guess_file_type()?.read()?)
}

/// Reads a whole date, as a year alone says too little.
fn day(date: &str) -> Option<u64> {
    let date: jiff::civil::Date = date.get(..10)?.parse().ok()?;
    let start = date
        .at(0, 0, 0, 0)
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .ok()?;
    u64::try_from(start.timestamp().as_second()).ok()
}

/// The image at `place`, or the one inside of the audio there.
pub fn picture(place: &str, max_bytes: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    let limit = max_bytes as u64 + 1;
    (platform::open(place)?.take(limit)).read_to_end(&mut bytes)?;
    if bytes.len() <= max_bytes && image::guess_format(&bytes).is_ok() {
        return Ok(bytes);
    }
    let tags = tags(place, "")?;
    let picture = tags.tags().iter().find_map(|tag| tag.pictures().first());
    Ok(picture
        .context("there is no picture in it")?
        .data()
        .to_vec())
}

impl Source {
    pub fn is_folder(&self) -> bool {
        matches!(self, Source::Folder { .. })
    }
}

#[cfg(not(target_os = "android"))]
mod platform {
    use std::{fs::File, path::Path, time::UNIX_EPOCH};

    use super::*;

    pub fn list(place: &str) -> Result<(String, Vec<Entry>)> {
        let path = Path::new(place);
        let title = path.file_name().unwrap_or(path.as_os_str());
        let mut files = vec![];
        for entry in path.read_dir().context("Could not read the folder")? {
            let path = entry?.path();
            let Ok(meta) = path.metadata() else {
                continue;
            };
            let (Some(place), Some(name)) = (path.to_str(), path.file_name()) else {
                continue;
            };
            if meta.is_file() {
                let modified = meta.modified().ok();
                files.push(Entry {
                    place: place.to_owned(),
                    name: name.to_string_lossy().into_owned(),
                    modified: modified
                        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |since| since.as_secs()),
                    size: meta.len(),
                });
            }
        }
        Ok((title.to_string_lossy().into_owned(), files))
    }

    pub fn open(place: &str) -> Result<File> {
        Ok(File::open(place)?)
    }
}

#[cfg(target_os = "android")]
mod platform {
    use std::fs::File;

    use super::*;

    pub fn list(place: &str) -> Result<(String, Vec<Entry>)> {
        let listing = crate::android::list_folder(place).context("Could not read the folder")?;
        let mut lines = listing.lines();
        let title = lines.next().unwrap_or_default().to_owned();
        let files = lines.filter_map(|line| {
            let mut parts = line.splitn(4, '\t');
            Some(Entry {
                place: parts.next()?.to_owned(),
                modified: parts.next()?.parse::<u64>().ok()? / 1000,
                size: parts.next()?.parse().ok()?,
                name: parts.next()?.to_owned(),
            })
        });
        Ok((title, files.collect()))
    }

    pub fn open(place: &str) -> Result<File> {
        crate::android::open_document(place).context("Android could not open the file")
    }
}

#[cfg(test)]
mod tests;
