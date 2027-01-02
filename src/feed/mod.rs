pub mod folder;
pub mod nostr;
pub mod opml;
pub mod rss;
pub mod search;
pub mod youtube;

use std::collections::HashSet;

use anyhow::{Context, Result, bail};

use crate::store::{Audio, Chapter, NotesFormat, Source, Synced};

/// What the sources reach their podcasts through.
#[derive(Clone)]
pub struct Net {
    pub http: reqwest::Client,
    pub nostr: nostr::Nostr,
    pub youtube: youtube::YouTube,
}

impl Net {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            nostr: Default::default(),
            youtube: Default::default(),
        }
    }
}

/// What to ask a source for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    /// What changed since the last time.
    New,
    /// Some more of what is older than all there is.
    Older,
    /// Everything, as if it was never read.
    All,
}

#[derive(Debug, PartialEq)]
pub enum Fetched {
    NotModified,
    Feed(Feed, Synced),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Feed {
    pub title: String,
    pub author: Option<String>,
    pub description: String,
    pub website: Option<String>,
    pub image: Option<String>,
    pub episodes: Vec<FeedEpisode>,
    /// Where to find it from now on, if the address given was only one of several.
    pub source: Option<Source>,
    /// Nostr events that were taken back.
    pub deleted: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FeedChapters {
    Here(Vec<Chapter>),
    At(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedEpisode {
    pub guid: String,
    pub title: String,
    pub audio: Vec<Audio>,
    pub image: Option<String>,
    pub link: Option<String>,
    pub duration_ms: Option<u64>,
    /// Unix seconds, 0 when unknown.
    pub published: u64,
    pub chapters: Option<FeedChapters>,
    pub notes: String,
    pub notes_format: NotesFormat,
    /// Its date is rough and more can be known of it: for an episode there already, that stays.
    pub is_outline: bool,
    pub event_id: Option<String>,
}

/// Whether what was typed is an address, and not words to search for.
pub fn is_address(input: &str) -> bool {
    let input = input.trim();
    let nostr = ["npub1", "nprofile1", "naddr1", "nevent1", "note1", "nostr:"];
    input.contains("://")
        || input.starts_with("feed:")
        || (input.starts_with('@') && !input.contains(char::is_whitespace))
        || nostr.iter().any(|start| input.starts_with(start))
        || (input.contains('.') && !input.contains(char::is_whitespace) && !input.ends_with('.'))
}

/// The address in what another app shares, which can come with a title.
#[cfg(any(test, target_os = "android"))]
pub fn address_in(text: &str) -> Option<&str> {
    let starts = [
        "https://", "http://", "feed:", "itpc:", "pcast:", "podcast:", "nostr:",
    ];
    let mut words = text.split_whitespace();
    let found = words.find(|word| {
        let word = word.to_ascii_lowercase();
        starts.iter().any(|start| word.starts_with(start))
    });
    found.or_else(|| Some(text.trim()).filter(|text| is_address(text)))
}

/// An episode that can be had without the rest of its podcast.
#[derive(Clone, Debug, PartialEq)]
pub enum Single {
    /// Hex id and pubkey of a nostr event.
    Event {
        id: String,
        author: Option<String>,
        relays: Vec<String>,
    },
    Video(String),
}

impl Single {
    /// Its podcast with only that episode, and the source set.
    pub async fn fetch(&self, net: &Net) -> Result<Feed> {
        match self {
            Single::Event { id, author, relays } => {
                net.nostr.single(id, author.as_deref(), relays).await
            }
            Single::Video(id) => net.youtube.single(id).await,
        }
    }
}

/// What an address is of.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Podcast(Source),
    Episode(Single),
}

impl Target {
    pub fn parse(input: &str) -> Result<Target> {
        let input = input.trim();
        if let Some(event) = nostr::parse_event(input)? {
            return Ok(Target::Episode(event));
        }
        if let Some(video) = youtube::parse_video(input) {
            return Ok(Target::Episode(Single::Video(video)));
        }
        Source::parse(input).map(Target::Podcast)
    }
}

impl Source {
    /// Reads what a person types or pastes: a feed address, a nostr identifier or a YouTube channel.
    pub fn parse(input: &str) -> Result<Source> {
        let input = input.trim();
        if input.is_empty() {
            bail!("Paste the address of a feed");
        }
        if let Some(source) =
            nostr::parse(input)?.map_or_else(|| youtube::parse(input), |s| Ok(Some(s)))?
        {
            return Ok(source);
        }
        let rest = ["feed:", "itpc:", "pcast:", "podcast:"]
            .iter()
            .find_map(|scheme| input.strip_prefix(scheme))
            .unwrap_or(input)
            .trim_start_matches("//");
        let url = if rest.contains("://") {
            rest.to_owned()
        } else {
            format!("https://{rest}")
        };
        let url = reqwest::Url::parse(&url).context("That is not a valid address")?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            bail!("That is not a valid address");
        }
        Ok(Source::Rss { url: url.into() })
    }

    pub fn key(&self) -> String {
        match self {
            Source::Rss { url } => format!("rss:{url}"),
            Source::Nostr { pubkey, .. } => format!("nostr:{pubkey}"),
            Source::YouTube { path } => format!("youtube:{path}"),
            Source::Folder { place } => format!("folder:{place}"),
        }
    }

    /// How long to leave it alone between checks nobody asked for.
    pub fn rest_secs(&self) -> u64 {
        match self {
            Source::YouTube { .. } => 3 * 60 * 60 - 5 * 60,
            _ => 0,
        }
    }

    pub fn address(&self) -> String {
        match self {
            Source::Rss { url } => url.clone(),
            Source::Nostr { pubkey, relays } => nostr::address(pubkey, relays),
            Source::YouTube { path } => youtube::address(path),
            Source::Folder { place } => place.clone(),
        }
    }

    pub async fn fetch(&self, net: &Net, known: &Synced, reach: Reach) -> Result<Fetched> {
        let known = match reach {
            Reach::All => &Synced::Never,
            _ => known,
        };
        match self {
            Source::Rss { url } => rss::fetch(&net.http, url, known).await,
            Source::Nostr { pubkey, relays } => net.nostr.fetch(pubkey, relays, known).await,
            Source::YouTube { path } => net.youtube.fetch(path, known, reach).await,
            Source::Folder { place } => folder::fetch(place, known).await,
        }
    }
}

/// Reads a `podcast:chapters` file.
pub fn parse_chapters(json: &[u8]) -> Result<Vec<Chapter>> {
    let file: serde_json::Value = serde_json::from_slice(json)?;
    anyhow::ensure!(file["chapters"].is_array(), "no chapters in it");
    Ok(chapters_in(&file["chapters"], "startTime"))
}

fn chapters_in(listed: &serde_json::Value, start_key: &str) -> Vec<Chapter> {
    let mut chapters: Vec<_> = (listed.as_array().into_iter().flatten())
        .filter(|chapter| chapter["toc"] != false)
        .filter_map(|chapter| {
            let start = &chapter[start_key];
            let secs = match start.as_str() {
                Some(text) => text.parse().ok()?,
                None => start.as_f64()?,
            };
            Some(Chapter {
                start_ms: (secs * 1000.) as u64,
                title: chapter["title"].as_str()?.trim().to_owned(),
            })
        })
        .collect();
    chapters.sort_by_key(|c| c.start_ms);
    chapters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_addresses() {
        let rss = |url: &str| Source::Rss { url: url.into() };
        for (input, url) in [
            (" https://a.com/feed.xml ", "https://a.com/feed.xml"),
            ("a.com/feed", "https://a.com/feed"),
            ("feed://a.com/feed", "https://a.com/feed"),
            ("feed:http://a.com/feed", "http://a.com/feed"),
        ] {
            assert!(is_address(input), "{input}");
            assert_eq!(Source::parse(input).unwrap(), rss(url), "{input}");
        }
        for (text, address) in [
            (
                "A video\nhttps://youtu.be/x?si=y",
                Some("https://youtu.be/x?si=y"),
            ),
            ("feed://a.com/feed", Some("feed://a.com/feed")),
            (" npub1abc ", Some("npub1abc")),
            ("Planet Money", None),
        ] {
            assert_eq!(address_in(text), address);
        }
        assert!(!is_address("planet money") && !is_address("Mr. Robot"));
        for input in ["", "ftp://a.com/feed", "not an address"] {
            assert!(Source::parse(input).is_err(), "{input}");
        }
    }

    #[test]
    fn tells_episodes_from_podcasts() {
        for (input, video) in [
            ("https://youtu.be/dQw4w9WgXcQ?si=x", Some("dQw4w9WgXcQ")),
            (
                "youtube.com/watch?v=dQw4w9WgXcQ&t=3&list=RDx",
                Some("dQw4w9WgXcQ"),
            ),
            (
                "https://m.youtube.com/shorts/dQw4w9WgXcQ",
                Some("dQw4w9WgXcQ"),
            ),
            ("https://www.youtube.com/watch?v=x&list=PLabc", None),
            ("@show", None),
            ("https://a.com/watch?v=x", None),
        ] {
            let video = video.map(|id| Target::Episode(Single::Video(id.into())));
            let podcast = || Target::Podcast(Source::parse(input).unwrap());
            assert_eq!(
                Target::parse(input).unwrap(),
                video.unwrap_or_else(podcast),
                "{input}"
            );
        }
    }

    #[test]
    fn reads_chapter_files() {
        let json = br#"{"version":"1.2.0","chapters":[
            {"startTime":90.5,"title":"News","url":"https://a.com"},
            {"startTime":0,"title":" Intro "},
            {"startTime":60,"title":"Hidden","toc":false},
            {"startTime":70,"img":"https://a.com/a.png"}]}"#;
        let chapters = parse_chapters(json).unwrap();
        let read: Vec<_> = (chapters.iter())
            .map(|c| (c.start_ms, c.title.as_str()))
            .collect();
        assert_eq!(read, [(0, "Intro"), (90_500, "News")]);
        assert!(parse_chapters(b"<html>").is_err());
    }
}
