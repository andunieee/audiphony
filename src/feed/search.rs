use std::collections::HashSet;

use anyhow::{Context, Result};
use serde_json::Value;

use super::Net;

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub title: String,
    pub author: String,
    pub url: String,
    pub image: Option<String>,
}

/// Asks Apple Podcasts, fyyd and nostr. Fails only if they all do.
pub async fn search(net: &Net, words: &str) -> Result<Vec<Found>> {
    let http = &net.http;
    let apple = ask(
        http,
        "https://itunes.apple.com/search?media=podcast&limit=40",
        words,
        "results",
        apple,
    );
    let fyyd = ask(
        http,
        "https://api.fyyd.de/0.2/search/podcast?count=20",
        words,
        "data",
        fyyd,
    );
    let (nostr, apple, fyyd) = tokio::join!(net.nostr.search(words), apple, fyyd);
    let (mut found, mut failure) = (vec![], None);
    for result in [nostr, apple, fyyd] {
        match result {
            Ok(some) => found.extend(some),
            Err(e) => {
                log::warn!("part of a search: {e:#}");
                failure = Some(e);
            }
        }
    }
    match failure {
        Some(e) if found.is_empty() => Err(e).context("The search failed"),
        _ => Ok(unique(found)),
    }
}

async fn ask(
    http: &reqwest::Client,
    url: &str,
    words: &str,
    list: &str,
    read: fn(&Value) -> Option<Found>,
) -> Result<Vec<Found>> {
    let mut url = reqwest::Url::parse(url)?;
    url.query_pairs_mut().append_pair("term", words);
    let response = http.get(url).send().await?.error_for_status()?;
    let answer: Value = serde_json::from_slice(&response.bytes().await?)?;
    let found = answer[list]
        .as_array()
        .context("no results in the answer")?;
    Ok(found.iter().filter_map(read).collect())
}

fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn apple(item: &Value) -> Option<Found> {
    Some(Found {
        title: text(&item["collectionName"])?,
        author: text(&item["artistName"]).unwrap_or_default(),
        url: text(&item["feedUrl"])?,
        image: text(&item["artworkUrl100"]),
    })
}

fn fyyd(item: &Value) -> Option<Found> {
    Some(Found {
        title: text(&item["title"])?,
        author: text(&item["author"]).unwrap_or_default(),
        url: text(&item["xmlURL"])?,
        image: text(&item["thumbImageURL"]),
    })
}

/// Directories list some feeds twice, and the same ones as each other.
fn unique(found: impl IntoIterator<Item = Found>) -> Vec<Found> {
    let mut seen = HashSet::new();
    let mut found: Vec<_> = found.into_iter().collect();
    found.retain(|item| {
        let url = &item.url;
        let bare = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
        seen.insert(bare.trim_end_matches('/').to_lowercase())
    });
    found
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn merges_directories() {
        let a = apple(&json!({"collectionName": "A", "artistName": "Ana",
            "feedUrl": "https://a.com/feed", "artworkUrl100": "https://a.com/100.jpg"}));
        let same = fyyd(&json!({"title": "A", "author": "", "xmlURL": "http://a.com/feed/"}));
        let other = fyyd(&json!({"title": "B", "author": null, "xmlURL": "https://b.com"}));
        assert_eq!(apple(&json!({"collectionName": "No feed"})), None);
        let found = unique([a.clone(), a, same, other].map(Option::unwrap));
        let titles: Vec<_> = found.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(titles, ["A", "B"]);
        assert_eq!(found[0].author, "Ana");
    }
}
