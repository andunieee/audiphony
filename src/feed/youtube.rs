//! YouTube channels and playlists, read with `yt-dlp`.

use std::{collections::HashSet, io::ErrorKind, process::Stdio, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::{process::Command, sync::Semaphore, time::timeout};

use super::{Feed, FeedEpisode, Fetched, Validators, chapters_in};
use crate::store::{Audio, Chapter, NotesFormat, Source};

const SITE: &str = "https://www.youtube.com/";
const FIRST_VIDEOS: usize = 200;
const NEXT_VIDEOS: usize = 30;
const PLAYLIST_VIDEOS: usize = 1000;
const LISTS_AT_ONCE: usize = 2;
const WAIT: Duration = Duration::from_secs(120);
/// One file over plain HTTP, and rather what every player knows.
const FORMAT: &str = "ba[ext=m4a][protocol^=http]/ba[protocol^=http]/b[protocol^=http]";
/// The other clients need a script run, which takes a phone most of a minute.
const QUICK: &str = "--extractor-args=youtube:player_client=visionos";

/// Reads the address of a channel or playlist, or a handle, `None` if `input` is something else.
pub fn parse(input: &str) -> Result<Option<Source>> {
    if let Some(handle) = input.strip_prefix('@') {
        if handle.is_empty() || handle.contains(|c: char| c.is_whitespace() || "/?#".contains(c)) {
            bail!("That is not a YouTube handle");
        }
        return parse(&format!("{SITE}@{handle}"));
    }
    let full = match input.contains("://") {
        true => input.to_owned(),
        false => format!("https://{input}"),
    };
    let Ok(url) = reqwest::Url::parse(&full) else {
        return Ok(None);
    };
    let host = url.host_str().unwrap_or_default();
    let host = ["www.", "m.", "music."]
        .iter()
        .find_map(|sub| host.strip_prefix(sub))
        .unwrap_or(host);
    if !matches!(host, "youtube.com" | "youtu.be") {
        return Ok(None);
    }
    let asked = |key: &str| {
        let mut pairs = url.query_pairs();
        pairs.find(|(k, _)| k == key).map(|(_, v)| v.into_owned())
    };
    let is_id = |id: &String| id.len() > 2 && id.chars().all(is_id_char);
    // Mixes and the private lists of whoever is logged in are nobody's podcast.
    let playlist = (asked("list").or_else(|| asked("playlist_id")))
        .filter(|list| is_id(list) && !["RD", "WL", "LL"].iter().any(|own| list.starts_with(own)));
    if let Some(list) = playlist {
        return Ok(Some(source(format!("playlist?list={list}"))));
    }
    if let Some(channel) = asked("channel_id").filter(is_id) {
        return Ok(Some(source(format!("channel/{channel}"))));
    }
    let mut parts = url.path().split('/').filter(|part| !part.is_empty());
    let path = match (parts.next(), parts.next()) {
        (Some(handle), _) if handle.starts_with('@') || handle.starts_with("%40") => {
            handle.replace("%40", "@").to_lowercase()
        }
        (Some(kind @ ("channel" | "c" | "user")), Some(name)) => format!("{kind}/{name}"),
        _ => bail!("Paste the address of a YouTube channel or playlist, not of one video"),
    };
    Ok(Some(source(path)))
}

fn source(path: String) -> Source {
    Source::YouTube { path }
}

fn is_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

pub fn address(path: &str) -> String {
    format!("{SITE}{path}")
}

/// What there is to know of a video once it is looked up.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Works for some hours, and only from here.
    pub url: String,
    pub published: Option<u64>,
    pub notes: String,
    pub chapters: Vec<Chapter>,
}

#[derive(Clone)]
pub struct YouTube {
    #[cfg_attr(target_os = "android", allow(dead_code))]
    program: String,
    slots: Arc<Semaphore>,
}

impl Default for YouTube {
    fn default() -> Self {
        Self::with("yt-dlp".into())
    }
}

impl YouTube {
    pub fn with(program: String) -> Self {
        let slots = Arc::new(Semaphore::new(LISTS_AT_ONCE));
        Self { program, slots }
    }

    pub async fn fetch(&self, path: &str, known: &Validators) -> Result<Fetched> {
        let address = address(path);
        let (pages, count) = if path.starts_with("playlist") {
            (vec![address], PLAYLIST_VIDEOS)
        } else {
            let tabs = ["videos", "streams"].map(|tab| format!("{address}/{tab}"));
            let count = known.etag.as_ref().map_or(FIRST_VIDEOS, |_| NEXT_VIDEOS);
            (tabs.to_vec(), count)
        };
        let count = format!("--playlist-end={count}");
        let mut args = vec![
            "--flat-playlist",
            "--extractor-args=youtubetab:approximate_date",
            &count,
            "--",
        ];
        args.extend(pages.iter().map(String::as_str));
        let _slot = self.slots.acquire().await;
        let feed = feed(&self.run(&args).await?)?;
        let validators = Validators {
            etag: Some("listed".into()),
            last_modified: None,
        };
        Ok(Fetched::Feed(feed, validators))
    }

    /// Finds the audio of a video.
    pub async fn look_up(&self, page: &str) -> Result<Found> {
        let args = ["--no-playlist", "--format", FORMAT, "--", page];
        let (mut answers, said) = self.ask(&[&[QUICK][..], &args].concat()).await?;
        if answers.is_empty() && !is_refusal(&said) {
            answers = self.run(&args).await?;
        }
        match answers.first() {
            Some(video) => found(video),
            None => bail!(complaint(&said)),
        }
    }

    async fn run(&self, args: &[&str]) -> Result<Vec<Value>> {
        let (answers, said) = self.ask(args).await?;
        if answers.is_empty() {
            bail!(complaint(&said));
        }
        Ok(answers)
    }

    /// What `yt-dlp` says of each address, but for those it can say nothing of, and its complaints.
    async fn ask(&self, args: &[&str]) -> Result<(Vec<Value>, String)> {
        let mut command = self.command().await?;
        command
            .args(["--ignore-config", "--dump-single-json"])
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let output = match timeout(WAIT, command.output()).await {
            Err(_) => bail!("YouTube took too long to answer"),
            Ok(Err(e)) if e.kind() == ErrorKind::NotFound => {
                bail!("YouTube podcasts need yt-dlp, which is not installed")
            }
            Ok(output) => output.context("Could not run yt-dlp")?,
        };
        let answers: Vec<Value> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .filter(Value::is_object)
            .collect();
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if answers.is_empty() {
            log::warn!("yt-dlp: {said}");
        }
        Ok((answers, said))
    }

    #[cfg(not(target_os = "android"))]
    async fn command(&self) -> Result<Command> {
        let mut command = Command::new(&self.program);
        if cfg!(target_os = "macos") {
            // Apps opened from the Finder do not get Homebrew's folders.
            let path = std::env::var("PATH").unwrap_or_default();
            command.env("PATH", format!("{path}:/opt/homebrew/bin:/usr/local/bin"));
        }
        Ok(command)
    }

    #[cfg(target_os = "android")]
    async fn command(&self) -> Result<Command> {
        let command = tokio::task::spawn_blocking(crate::android::yt_dlp).await?;
        Ok(command.context("yt-dlp could not be unpacked")?.into())
    }
}

fn is_refusal(said: &str) -> bool {
    let refusals = ["HTTP Error 403", "HTTP Error 429", "not a bot"];
    refusals.iter().any(|refusal| said.contains(refusal))
}

/// The last error in what `yt-dlp` said, for people.
fn complaint(said: &str) -> String {
    if is_refusal(said) {
        return "YouTube refuses to answer this network for now. Try again later".into();
    }
    let mut errors = said.lines().filter_map(|line| line.strip_prefix("ERROR: "));
    let Some(error) = errors.next_back() else {
        return "yt-dlp failed".into();
    };
    let error = error.split("; please report").next().unwrap_or(error);
    // As in `[youtube:tab] @name: What happened`.
    let error = match error.strip_prefix('[') {
        Some(rest) => rest.split_once(": ").map_or(rest, |(_, what)| what),
        None => error,
    };
    format!("YouTube: {error}")
}

fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn plain(value: &Value) -> String {
    html_escape::encode_text(value.as_str().unwrap_or_default().trim()).into_owned()
}

fn feed(lists: &[Value]) -> Result<Feed> {
    let list = &lists[0];
    let channel = text(&list["channel"]);
    let id = text(&list["id"]).unwrap_or_default();
    let is_channel = text(&list["channel_id"]).is_some_and(|channel| channel == id);
    let path = match is_channel {
        true => format!("channel/{id}"),
        false => format!("playlist?list={id}"),
    };
    let title = match is_channel {
        true => channel.clone(),
        false => text(&list["title"]),
    };
    let mut seen = HashSet::new();
    let entries = lists.iter().filter_map(|list| list["entries"].as_array());
    let episodes = (entries.flatten().filter_map(episode))
        .filter(|episode| seen.insert(episode.guid.clone()))
        .collect();
    Ok(Feed {
        title: title.context("That is not a YouTube channel or playlist")?,
        author: channel.filter(|_| !is_channel),
        description: plain(&list["description"]),
        website: Some(address(&path)),
        image: image(&list["thumbnails"], is_channel),
        episodes,
        source: Some(source(path)),
        deleted: HashSet::new(),
    })
}

/// The largest one, and square for channels: they have banners too.
fn image(images: &Value, square: bool) -> Option<String> {
    let images = images.as_array()?.iter();
    let sized = images.filter_map(|image| {
        let (width, height) = (image["width"].as_u64()?, image["height"].as_u64()?);
        (!square || width == height).then_some((width, text(&image["url"])?))
    });
    sized.max_by_key(|(width, _)| *width).map(|(_, url)| url)
}

fn episode(video: &Value) -> Option<FeedEpisode> {
    let id = text(&video["id"]).filter(|id| id.chars().all(is_id_char))?;
    let title = text(&video["title"])?;
    let is_open = matches!(
        video["availability"].as_str(),
        None | Some("public" | "unlisted")
    );
    let is_over = !matches!(
        video["live_status"].as_str(),
        Some("is_live" | "is_upcoming")
    );
    let is_gone = ["[Private video]", "[Deleted video]"].contains(&title.as_str());
    if !is_open || !is_over || is_gone {
        return None;
    }
    let page = format!("{SITE}watch?v={id}");
    Some(FeedEpisode {
        image: Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")),
        guid: id,
        title,
        audio: vec![Audio {
            url: page.clone(),
            mime: None,
            is_page: true,
        }],
        link: Some(page),
        duration_ms: video["duration"].as_f64().map(|secs| (secs * 1000.) as u64),
        published: video["timestamp"].as_u64().unwrap_or(0),
        chapters: None,
        notes: plain(&video["description"]),
        notes_format: NotesFormat::Html,
        is_outline: true,
        event_id: None,
    })
}

fn found(video: &Value) -> Result<Found> {
    let url = text(&video["url"]).filter(|url| url.starts_with("http"));
    Ok(Found {
        url: url.context("YouTube has no audio of that video")?,
        published: video["timestamp"].as_u64(),
        notes: plain(&video["description"]),
        chapters: chapters_in(&video["chapters"], "start_time"),
    })
}

#[cfg(test)]
pub mod tests;
