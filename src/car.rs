//! What a car shows of the library, as Android Auto asks for it.

use anyhow::Result;

use crate::{
    engine::Engine,
    library::{EpisodeView, Filters, arrange},
    screens::summary,
    store::{EpisodeId, PodcastId, Sort},
};

/// Cars only let drivers go through a few.
const MOST: usize = 100;

const ROOTS: [(&str, &str); 4] = [
    ("queue", "Queue"),
    ("inbox", "Inbox"),
    ("podcasts", "Podcasts"),
    ("downloads", "Downloads"),
];

#[derive(Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub cover: Option<String>,
    pub plays: bool,
}

pub fn browse(engine: &Engine, at: &str) -> Result<Vec<Item>> {
    let library = engine.library();
    let episodes = match at {
        "root" => {
            let roots = ROOTS.map(|(id, title)| folder(id.into(), title.into(), None));
            return Ok(roots.into());
        }
        "podcasts" => {
            let podcasts = library.podcasts()?.into_iter().map(|view| view.podcast);
            return Ok(podcasts
                .filter(|podcast| !podcast.archived)
                .map(|podcast| {
                    let id = format!("podcast:{}", podcast.id.0);
                    folder(id, podcast.title, podcast.image)
                })
                .collect());
        }
        "queue" => library.queue()?,
        "inbox" => library.inbox()?,
        "downloads" => library.downloads()?,
        _ => match number(at, "podcast:").map(PodcastId) {
            Some(id) => {
                let sort = library.podcast(id)?.map_or(Sort::Newest, |p| p.sort);
                arrange(library.episodes_of(id)?, "", Filters::default(), sort)
            }
            None => vec![],
        },
    };
    let with_podcast = !at.starts_with("podcast:");
    let episodes = episodes.into_iter().take(MOST);
    Ok(episodes.map(|view| episode(view, with_podcast)).collect())
}

pub fn episode_at(id: &str) -> Option<EpisodeId> {
    number(id, "episode:").map(EpisodeId)
}

/// The latest unplayed episode that what was said fits.
pub fn find(engine: &Engine, words: &str) -> Result<Option<EpisodeId>> {
    let all = engine.library().all_episodes()?;
    let unplayed = Filters {
        played: Some(false),
        ..Filters::default()
    };
    let found = arrange(all, words, unplayed, Sort::Newest);
    Ok(found.first().map(|view| view.episode.id))
}

fn number(id: &str, kind: &str) -> Option<u64> {
    id.strip_prefix(kind)?.parse().ok()
}

fn folder(id: String, title: String, cover: Option<String>) -> Item {
    Item {
        id,
        title,
        detail: String::new(),
        cover,
        plays: false,
    }
}

fn episode(view: EpisodeView, with_podcast: bool) -> Item {
    Item {
        id: format!("episode:{}", view.episode.id.0),
        detail: summary(&view, with_podcast, false),
        title: view.episode.title,
        cover: view.cover,
        plays: true,
    }
}
