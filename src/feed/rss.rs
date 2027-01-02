use std::collections::HashSet;

use anyhow::{Context, Result};
use jiff::{Timestamp, fmt::rfc2822};
use reqwest::{StatusCode, header};
use uuid::Uuid;

use super::{Feed, FeedChapters, FeedEpisode, Fetched};
use crate::store::{Audio, Chapter, NotesFormat, Synced};

pub async fn fetch(http: &reqwest::Client, url: &str, known: &Synced) -> Result<Fetched> {
    let mut request = http.get(url);
    let (etag, last_modified) = match known {
        Synced::Rss {
            etag,
            last_modified,
        } => (etag.as_ref(), last_modified.as_ref()),
        _ => (None, None),
    };
    if let Some(etag) = etag {
        request = request.header(header::IF_NONE_MATCH, etag);
    }
    if let Some(at) = last_modified {
        request = request.header(header::IF_MODIFIED_SINCE, at);
    }
    let response = request.send().await?;
    if response.status() == StatusCode::NOT_MODIFIED {
        return Ok(Fetched::NotModified);
    }
    let response = response.error_for_status()?;
    let read = |name| {
        let value = response.headers().get(name)?;
        Some(value.to_str().ok()?.to_owned())
    };
    let synced = Synced::Rss {
        etag: read(header::ETAG),
        last_modified: read(header::LAST_MODIFIED),
    };
    let bytes = response.bytes().await?;
    let feed = tokio::task::spawn_blocking(move || parse(&bytes)).await??;
    Ok(Fetched::Feed(feed, synced))
}

/// The `podcast:guid` of a feed, or the one its address gives it.
pub async fn podcast_guid(http: &reqwest::Client, url: &str) -> Result<String> {
    let response = http.get(url).send().await?.error_for_status()?;
    let bytes = response.bytes().await?;
    let own = tokio::task::spawn_blocking(move || own_guid(&bytes)).await??;
    Ok(own.unwrap_or_else(|| guid_of(url)))
}

fn own_guid(bytes: &[u8]) -> Result<Option<String>> {
    let channel = rss::Channel::read_from(bytes).context("That address is not an RSS feed")?;
    let guid = (channel.extensions().get("podcast"))
        .and_then(|podcast| podcast.get("guid")?.first()?.value())
        .and_then(text);
    Ok(guid)
}

/// As the podcast namespace says to make it.
fn guid_of(url: &str) -> String {
    const PODCASTS: Uuid = uuid::uuid!("ead4c236-bf58-58c6-a2c6-a6b28d128cb6");
    let address = url.split_once("://").map_or(url, |(_, rest)| rest);
    Uuid::new_v5(&PODCASTS, address.trim_end_matches('/').as_bytes()).to_string()
}

pub fn parse(bytes: &[u8]) -> Result<Feed> {
    let channel = rss::Channel::read_from(bytes).context("That address is not an RSS feed")?;
    let itunes = channel.itunes_ext();
    let image = itunes
        .and_then(|i| i.image())
        .or(channel.image().map(|i| i.url()));
    Ok(Feed {
        title: text(channel.title()).unwrap_or_else(|| "Untitled podcast".into()),
        author: itunes.and_then(|i| i.author()).and_then(text),
        description: channel.description().trim().to_owned(),
        website: text(channel.link()),
        image: image.and_then(text),
        episodes: channel.items().iter().filter_map(episode).collect(),
        source: None,
        deleted: HashSet::new(),
    })
}

fn episode(item: &rss::Item) -> Option<FeedEpisode> {
    let enclosure = item.enclosure()?;
    let url = text(enclosure.url())?;
    let mime = text(enclosure.mime_type());
    if mime.as_ref().is_some_and(|m| m.starts_with("image/")) {
        return None;
    }
    let itunes = item.itunes_ext();
    let notes = [
        item.content(),
        item.description(),
        itunes.and_then(|i| i.summary()),
    ]
    .into_iter()
    .flatten()
    .max_by_key(|notes| notes.len())
    .unwrap_or_default();
    Some(FeedEpisode {
        guid: item
            .guid()
            .and_then(|g| text(g.value()))
            .unwrap_or_else(|| url.clone()),
        title: item
            .title()
            .and_then(text)
            .unwrap_or_else(|| "Untitled episode".into()),
        audio: vec![Audio {
            url,
            mime,
            is_page: false,
        }],
        image: itunes.and_then(|i| i.image()).and_then(text),
        link: item.link().and_then(text),
        duration_ms: itunes.and_then(|i| i.duration()).and_then(duration_ms),
        published: item.pub_date().and_then(date).unwrap_or(0),
        chapters: chapters(item),
        notes: notes.to_owned(),
        notes_format: NotesFormat::Html,
        is_outline: false,
        event_id: None,
    })
}

fn chapters(item: &rss::Item) -> Option<FeedChapters> {
    let named = |space: &str| {
        let mut found = item.extensions().get(space)?.get("chapters")?.iter();
        found.next()
    };
    if let Some(simple) = named("psc") {
        let listed = simple.children().get("chapter")?.iter();
        let chapters: Vec<_> = listed
            .filter_map(|chapter| {
                Some(Chapter {
                    start_ms: clock_ms(chapter.attrs().get("start")?)?,
                    title: text(chapter.attrs().get("title")?)?,
                })
            })
            .collect();
        return (!chapters.is_empty()).then_some(FeedChapters::Here(chapters));
    }
    let url = text(named("podcast")?.attrs().get("url")?)?;
    Some(FeedChapters::At(url))
}

fn text(s: &str) -> Option<String> {
    let s = html_escape::decode_html_entities(s.trim());
    (!s.is_empty()).then(|| s.into_owned())
}

/// `3661`, `61:01` or `1:01:01`.
pub fn duration_ms(s: &str) -> Option<u64> {
    clock_ms(s).filter(|ms| *ms >= 1000)
}

fn clock_ms(s: &str) -> Option<u64> {
    let mut secs = 0f64;
    for part in s.trim().split(':') {
        secs = secs * 60. + part.trim().parse::<f64>().ok()?;
    }
    (secs.is_finite() && secs >= 0.).then_some((secs * 1000.) as u64)
}

fn date(s: &str) -> Option<u64> {
    static PARSER: rfc2822::DateTimeParser = rfc2822::DateTimeParser::new().relaxed_weekday(true);
    let s = s.trim();
    let at = PARSER
        .parse_timestamp(s)
        .or_else(|_| s.parse::<Timestamp>())
        .ok()?;
    at.as_second().try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd" xmlns:content="http://purl.org/rss/1.0/modules/content/" xmlns:podcast="https://podcastindex.org/namespace/1.0" xmlns:psc="http://podlove.org/simple-chapters">
<channel>
<title>Salt &amp; Pepper</title><link>https://a.com</link><description>About food</description>
<itunes:author>Ana</itunes:author><itunes:image href="https://a.com/cover.jpg"/>
<item>
  <title>Second &amp; last</title><guid isPermaLink="false">two</guid>
  <pubDate>Fri, 03 Jan 2023 10:00:00 GMT</pubDate>
  <enclosure url="https://a.com/2.mp3?a=1&amp;b=2" length="10" type="audio/mpeg"/>
  <itunes:duration>1:01:01</itunes:duration>
  <psc:chapters version="1.2"><psc:chapter start="00:00:00.000" title="Intro"/><psc:chapter start="00:01:30.500" title="Q &amp;amp; A"/></psc:chapters>
  <description>short</description><content:encoded><![CDATA[<p>Longer notes</p>]]></content:encoded>
</item>
<item><title>First</title><enclosure url="https://a.com/1.mp3" type="audio/mpeg"/><itunes:duration>90</itunes:duration><podcast:chapters url="https://a.com/1.json" type="application/json+chapters"/></item>
<item><title>A blog post</title><guid>post</guid></item>
</channel></rss>"#;

    #[test]
    fn parses_a_feed() {
        let feed = parse(FEED.as_bytes()).unwrap();
        assert_eq!(feed.title, "Salt & Pepper");
        assert_eq!(feed.author.as_deref(), Some("Ana"));
        assert_eq!(feed.image.as_deref(), Some("https://a.com/cover.jpg"));
        let [two, one] = &feed.episodes[..] else {
            panic!("{:?}", feed.episodes);
        };
        assert_eq!(two.title, "Second & last");
        assert_eq!(two.guid, "two");
        assert_eq!(two.audio[0].url, "https://a.com/2.mp3?a=1&b=2");
        assert_eq!(two.duration_ms, Some(3_661_000));
        assert_eq!(two.published, 1_672_740_000);
        assert_eq!(two.notes, "<p>Longer notes</p>");
        assert_eq!(one.guid, "https://a.com/1.mp3");
        assert_eq!(one.duration_ms, Some(90_000));
        assert_eq!(one.published, 0);
    }

    #[test]
    fn identifies_podcasts() {
        assert_eq!(
            guid_of("https://mp3s.nashownotes.com/pc20rss.xml"),
            "917393e3-1b1e-5cef-ace4-edaa54e1f810"
        );
        assert_eq!(guid_of("http://a.com/feed/"), guid_of("https://a.com/feed"));
        assert_eq!(own_guid(FEED.as_bytes()).unwrap(), None);
        let tagged = FEED.replace("<channel>", "<channel><podcast:guid> abc </podcast:guid>");
        let guid = own_guid(tagged.as_bytes()).unwrap();
        assert_eq!(guid.as_deref(), Some("abc"));
    }

    #[test]
    fn refuses_a_web_page() {
        assert!(parse(b"<!doctype html><html><body>hi</body></html>").is_err());
    }
}
