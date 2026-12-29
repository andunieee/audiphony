mod nostr;
mod rss;

use anyhow::{Context, Result, bail};

use crate::store::{Audio, NotesFormat, Source};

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
pub struct FeedEpisode {
    pub guid: String,
    pub title: String,
    pub audio: Vec<Audio>,
    pub image: Option<String>,
    pub link: Option<String>,
    pub duration_ms: Option<u64>,
    /// Unix seconds, 0 when unknown.
    pub published: u64,
    pub notes: String,
    pub notes_format: NotesFormat,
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
            Source::Nostr { pubkey, .. } => format!("nostr:{pubkey}"),
        }
    }

    pub async fn fetch(&self, http: &reqwest::Client, known: &Validators) -> Result<Fetched> {
        match self {
            Source::Rss { url } => rss::fetch(http, url, known).await,
            Source::Nostr { pubkey, relays } => nostr::fetch(pubkey, relays).await,
        }
    }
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
            assert_eq!(Source::parse(input).unwrap(), rss(url), "{input}");
        }
        for input in ["", "ftp://a.com/feed", "not an address"] {
            assert!(Source::parse(input).is_err(), "{input}");
        }
    }
}
