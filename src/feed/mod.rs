mod nostr;
pub mod opml;
mod rss;
pub mod search;

use anyhow::{Context, Result, bail};

use crate::store::{Audio, Chapter, NotesFormat, Source};

/// What the sources reach their podcasts through.
#[derive(Clone)]
pub struct Net {
    pub http: reqwest::Client,
    pub nostr: nostr::Nostr,
}

impl Net {
    pub fn new(http: reqwest::Client) -> Self {
        let nostr = nostr::Nostr::default();
        Self { http, nostr }
    }
}

/// What a source gave to ask it only for what changed since.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Fetched {
    NotModified,
    Feed(Feed, Validators),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Feed {
    pub title: String,
    pub author: Option<String>,
    pub description: String,
    pub website: Option<String>,
    pub image: Option<String>,
    pub episodes: Vec<FeedEpisode>,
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
}

/// Whether what was typed is an address, and not words to search for.
pub fn is_address(input: &str) -> bool {
    let input = input.trim();
    let nostr = ["npub1", "nprofile1", "naddr1", "nostr:"];
    input.contains("://")
        || input.starts_with("feed:")
        || nostr.iter().any(|start| input.starts_with(start))
        || (input.contains('.') && !input.contains(char::is_whitespace) && !input.ends_with('.'))
}

impl Source {
    /// Reads what a person types or pastes: a feed address or a nostr identifier.
    pub fn parse(input: &str) -> Result<Source> {
        let input = input.trim();
        if input.is_empty() {
            bail!("Paste the address of a feed");
        }
        if let Some(source) = nostr::parse(input)? {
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
        }
    }

    pub fn address(&self) -> String {
        match self {
            Source::Rss { url } => url.clone(),
            Source::Nostr { pubkey, relays } => nostr::address(pubkey, relays),
        }
    }

    pub async fn fetch(&self, net: &Net, known: &Validators) -> Result<Fetched> {
        match self {
            Source::Rss { url } => rss::fetch(&net.http, url, known).await,
            Source::Nostr { pubkey, relays } => net.nostr.fetch(pubkey, relays, known).await,
        }
    }
}

/// Reads a `podcast:chapters` file.
pub fn parse_chapters(json: &[u8]) -> Result<Vec<Chapter>> {
    let file: serde_json::Value = serde_json::from_slice(json)?;
    let listed = file["chapters"].as_array().context("no chapters in it")?;
    let mut chapters: Vec<_> = listed
        .iter()
        .filter(|chapter| chapter["toc"] != false)
        .filter_map(|chapter| {
            let start = &chapter["startTime"];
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
    Ok(chapters)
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
        assert!(!is_address("planet money") && !is_address("Mr. Robot"));
        for input in ["", "ftp://a.com/feed", "not an address"] {
            assert!(Source::parse(input).is_err(), "{input}");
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
