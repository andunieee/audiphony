//! Podcasts looked at without having them. Their ids are never those of the library.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::{
    feed::Feed,
    library::{EpisodeView, as_episode, blank_podcast},
    store::*,
};

const FIRST: u64 = 1 << 62;
const EPISODE_BITS: u32 = 24;
const KEPT: usize = 20;
const FRESH: Duration = Duration::from_secs(10 * 60);

#[derive(Clone)]
pub struct Preview {
    pub podcast: Podcast,
    pub feed: Feed,
    asked: String,
    at: Instant,
}

#[derive(Default)]
pub struct Previews(Mutex<(u64, Vec<Arc<Preview>>)>);

pub fn is_preview(id: u64) -> bool {
    id >= FIRST
}

pub fn podcast_of(id: EpisodeId) -> PodcastId {
    PodcastId(FIRST | ((id.0 & !FIRST) >> EPISODE_BITS))
}

/// Its place in the feed.
pub fn index_of(id: EpisodeId) -> usize {
    (id.0 & ((1 << EPISODE_BITS) - 1)) as usize
}

pub fn episode_id(podcast: PodcastId, index: usize) -> EpisodeId {
    EpisodeId(FIRST | ((podcast.0 & !FIRST) << EPISODE_BITS) | index as u64)
}

fn with_feed(podcast: Podcast, feed: &Feed, synced: Synced) -> Podcast {
    Podcast {
        title: feed.title.clone(),
        author: feed.author.clone(),
        description: feed.description.clone(),
        website: feed.website.clone(),
        image: feed.image.clone(),
        synced: synced,
        error: None,
        ..podcast
    }
}

impl Preview {
    pub fn episodes(&self) -> Vec<EpisodeView> {
        (0..self.feed.episodes.len())
            .filter_map(|index| self.episode(index))
            .collect()
    }

    pub fn episode(&self, index: usize) -> Option<EpisodeView> {
        let item = self.feed.episodes.get(index)?;
        let id = episode_id(self.podcast.id, index);
        Some(EpisodeView {
            episode: Episode {
                seen: true,
                ..as_episode(item, id, self.podcast.id)
            },
            podcast: self.podcast.title.clone(),
            cover: self.podcast.image.clone(),
            duration_ms: item.duration_ms,
            queued: false,
            hidden: false,
            download: None,
        })
    }
}

impl Previews {
    /// Takes in a feed, which has only one episode if it was never `synced`.
    pub fn add(&self, asked: String, source: Source, feed: Feed, synced: Synced) -> PodcastId {
        let mut previews = self.0.lock().unwrap();
        previews.0 += 1;
        let id = PodcastId(FIRST | previews.0);
        let podcast = Podcast {
            id,
            ..blank_podcast(source)
        };
        let podcast = with_feed(podcast, &feed, synced);
        if previews.1.len() >= KEPT {
            previews.1.remove(0);
        }
        previews.1.push(Arc::new(Preview {
            podcast,
            feed,
            asked,
            at: Instant::now(),
        }));
        id
    }

    pub fn get(&self, id: PodcastId) -> Option<Arc<Preview>> {
        let previews = self.0.lock().unwrap();
        previews.1.iter().find(|p| p.podcast.id == id).cloned()
    }

    /// The podcast with that key, if it was looked at a moment ago.
    pub fn recent(&self, key: &str) -> Option<PodcastId> {
        let previews = self.0.lock().unwrap();
        let mut recent = previews.1.iter().rev();
        recent
            .find(|p| {
                !p.podcast.is_partial()
                    && p.at.elapsed() < FRESH
                    && (p.asked == key || p.podcast.key == key)
            })
            .map(|p| p.podcast.id)
    }

    /// Adds the episodes that were missing. Those there keep their ids.
    pub fn complete(&self, id: PodcastId, feed: Feed, synced: Synced) {
        self.change(id, |preview| {
            let mut episodes = std::mem::take(&mut preview.feed.episodes);
            let had: HashSet<_> = episodes.iter().map(|e| e.guid.clone()).collect();
            let others = feed.episodes.iter().filter(|e| !had.contains(&e.guid));
            episodes.extend(others.cloned());
            preview.podcast = with_feed(preview.podcast.clone(), &feed, synced);
            preview.feed = Feed { episodes, ..feed };
        });
    }

    pub fn change(&self, id: PodcastId, change: impl FnOnce(&mut Preview)) {
        let mut previews = self.0.lock().unwrap();
        if let Some(preview) = previews.1.iter_mut().find(|p| p.podcast.id == id) {
            change(Arc::make_mut(preview));
        }
    }
}
