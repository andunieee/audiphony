//! Reports of ads in downloaded episodes, for the relay of podcast-ad-blocker.

use std::{fs::File, io, path::Path};

use anyhow::{Context, Result, bail};
use ritualistic::{EventTemplate, Kind, Timestamp};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    feed::{Net, rss},
    store::{Episode, Source},
};

const REPORT: Kind = Kind(6412);
const MIN_MS: u64 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// The ads marked in a downloaded file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ads {
    /// Where the file came from.
    pub url: Option<String>,
    /// In order, and apart from each other.
    pub segments: Vec<Segment>,
    /// The start of an ad whose end is not marked yet.
    pub started_ms: Option<u64>,
    pub sent: bool,
}

impl Ads {
    pub fn is_unsent(&self) -> bool {
        self.started_ms.is_some() || (!self.segments.is_empty() && !self.sent)
    }

    /// Starts an ad, or ends the one that was started.
    pub fn mark(&mut self, ms: u64) {
        match self.started_ms.take() {
            None => self.started_ms = Some(ms),
            Some(from) => self.add(from.min(ms), from.max(ms)),
        }
    }

    fn add(&mut self, start_ms: u64, end_ms: u64) {
        if start_ms == end_ms {
            return;
        }
        let mut new = Segment { start_ms, end_ms };
        self.segments.retain(|old| {
            let apart = old.end_ms < new.start_ms || old.start_ms > new.end_ms;
            if !apart {
                new.start_ms = new.start_ms.min(old.start_ms);
                new.end_ms = new.end_ms.max(old.end_ms);
            }
            apart
        });
        self.segments.push(new);
        self.segments.sort_by_key(|segment| segment.start_ms);
        self.sent = false;
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.segments.len() {
            self.segments.remove(index);
            self.sent = false;
        }
    }

    /// Moves an edge of an ad, no further than its other edge and the ads around it.
    pub fn shift(&mut self, index: usize, edge: Edge, by_ms: i64, duration_ms: Option<u64>) {
        let Some(Segment { start_ms, end_ms }) = self.segments.get(index).copied() else {
            return;
        };
        let before = index.checked_sub(1).map_or(0, |i| self.segments[i].end_ms);
        let after = self.segments.get(index + 1).map(|next| next.start_ms);
        let segment = &mut self.segments[index];
        match edge {
            Edge::Start => {
                let last = end_ms.saturating_sub(MIN_MS).max(before);
                segment.start_ms = start_ms.saturating_add_signed(by_ms).clamp(before, last);
            }
            Edge::End => {
                let first = start_ms + MIN_MS;
                let last = after.or(duration_ms).unwrap_or(u64::MAX).max(first);
                segment.end_ms = end_ms.saturating_add_signed(by_ms).clamp(first, last);
            }
        }
        self.sent = false;
    }
}

pub fn sha256_of(file: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(file)?, &mut hasher)?;
    let hash = hasher.finalize();
    Ok(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The tags that tell which episode it is.
pub async fn identify(net: &Net, source: &Source, episode: &Episode) -> Result<Vec<Vec<String>>> {
    match source {
        Source::Rss { url } => {
            let podcast = rss::podcast_guid(&net.http, url).await;
            let podcast = podcast.context("Could not read the feed of the podcast")?;
            Ok(vec![
                tag(["i", &format!("podcast:guid:{podcast}")]),
                tag(["i", &format!("podcast:item:guid:{}", episode.guid)]),
            ])
        }
        Source::Nostr { pubkey, relays } => {
            let event = episode.event_id.as_ref();
            let event = event.context("The nostr event of the episode is not known")?;
            let mut event = tag(["e", event]);
            event.extend(relays.first().cloned());
            Ok(vec![tag(["p", pubkey]), event])
        }
        Source::YouTube { .. } | Source::Folder { .. } => {
            bail!("Ads can only be reported for RSS and nostr podcasts")
        }
    }
}

pub fn report(
    mut tags: Vec<Vec<String>>,
    url: &str,
    sha256: &str,
    segments: &[Segment],
) -> EventTemplate {
    tags.push(tag(["url", url]));
    tags.push(tag(["x", sha256]));
    let secs = |ms: u64| (ms as f64 / 1000.).to_string();
    tags.extend(
        segments
            .iter()
            .map(|s| tag(["segment", &secs(s.start_ms), &secs(s.end_ms)])),
    );
    EventTemplate {
        created_at: Timestamp::now(),
        kind: REPORT,
        tags: tags.into(),
        content: String::new(),
    }
}

fn tag<const N: usize>(values: [&str; N]) -> Vec<String> {
    values.map(str::to_owned).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(ads: &Ads) -> Vec<(u64, u64)> {
        let segments = ads.segments.iter();
        segments.map(|s| (s.start_ms, s.end_ms)).collect()
    }

    #[test]
    fn marks_and_merges() {
        let mut ads = Ads::default();
        for ms in [60_000, 90_000, 20_000, 10_000] {
            ads.mark(ms);
            assert!(ads.is_unsent());
        }
        assert_eq!(times(&ads), [(10_000, 20_000), (60_000, 90_000)]);
        ads.sent = true;
        ads.mark(80_000);
        ads.mark(100_000);
        assert!(!ads.sent);
        assert_eq!(times(&ads), [(10_000, 20_000), (60_000, 100_000)]);
        ads.mark(5_000);
        ads.mark(5_000);
        assert_eq!((ads.segments.len(), ads.started_ms), (2, None));
        ads.remove(0);
        ads.remove(7);
        assert_eq!(times(&ads), [(60_000, 100_000)]);
    }

    #[test]
    fn edges_stay_in_order() {
        let mut ads = Ads::default();
        for ms in [500, 3_000, 4_000, 6_000] {
            ads.mark(ms);
        }
        ads.shift(0, Edge::Start, -1000, None);
        ads.shift(0, Edge::End, 5_000, None);
        ads.shift(1, Edge::Start, -1000, None);
        ads.shift(1, Edge::End, 5_000, Some(8_000));
        assert_eq!(times(&ads), [(0, 4_000), (4_000, 8_000)]);
        ads.shift(1, Edge::Start, 9_000, None);
        ads.shift(0, Edge::End, -9_000, None);
        assert_eq!(times(&ads), [(0, 1_000), (7_000, 8_000)]);
    }
}
