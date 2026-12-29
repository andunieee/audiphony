use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use anyhow::{Context, Result, bail};
use jiff::Timestamp;
use orangedb::Error;

use crate::{
    feed::{Feed, Validators},
    store::*,
};

const SETTINGS: SettingId = SettingId(0);
const HISTORY_LEN: usize = 300;
const LOG_LEN: usize = 300;

pub fn now() -> u64 {
    Timestamp::now().as_second().max(0) as u64
}

/// What is kept, and every way of reading and changing it.
pub struct Library {
    db: Db,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EpisodeView {
    pub episode: Episode,
    pub podcast: String,
    pub cover: Option<String>,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub played: bool,
    pub listened_at: u64,
    pub queued: bool,
    pub download: Option<Download>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PodcastView {
    pub podcast: Podcast,
    pub unseen: usize,
}

impl Library {
    pub fn open(path: &Path) -> Result<Self> {
        Self::with(Db::open(path)?)
    }

    fn with(db: Db) -> Result<Self> {
        if !db.settings().contains(SETTINGS)? {
            db.settings().insert(&Setting {
                id: SETTINGS,
                speed: 100,
                current: None,
            })?;
        }
        Ok(Self { db })
    }

    fn settings(&self) -> Result<Setting> {
        self.db
            .settings()
            .get(SETTINGS)?
            .context("the settings are missing")
    }

    pub fn speed(&self) -> Result<u16> {
        Ok(self.settings()?.speed)
    }

    pub fn set_speed(&self, speed: u16) -> Result<()> {
        let settings = self.settings()?;
        self.db.settings().update(&Setting { speed, ..settings })?;
        Ok(())
    }

    pub fn current(&self) -> Result<Option<EpisodeId>> {
        Ok(self.settings()?.current)
    }

    pub fn set_current(&self, current: Option<EpisodeId>) -> Result<()> {
        let settings = self.settings()?;
        self.db.settings().update(&Setting {
            current,
            ..settings
        })?;
        Ok(())
    }

    /// The podcast's own speed, or the global one.
    pub fn speed_of(&self, id: PodcastId) -> Result<u16> {
        match self.podcast(id)?.and_then(|p| p.speed) {
            Some(speed) => Ok(speed),
            None => self.speed(),
        }
    }

    pub fn podcast(&self, id: PodcastId) -> Result<Option<Podcast>> {
        Ok(self.db.podcasts().get(id)?)
    }

    pub fn podcast_with_key(&self, key: &str) -> Result<Option<Podcast>> {
        Ok(self.db.podcasts().by_key(key.to_owned())?)
    }

    pub fn podcasts(&self) -> Result<Vec<PodcastView>> {
        let mut unseen = HashMap::<PodcastId, usize>::new();
        for episode in self.db.episodes().by_seen(false)? {
            *unseen.entry(episode.podcast).or_default() += 1;
        }
        let mut podcasts: Vec<_> = self
            .db
            .podcasts()
            .all()?
            .into_iter()
            .map(|podcast| PodcastView {
                unseen: unseen.get(&podcast.id).copied().unwrap_or(0),
                podcast,
            })
            .collect();
        podcasts.sort_by_cached_key(|p| p.podcast.title.to_lowercase());
        Ok(podcasts)
    }

    pub fn set_podcast_speed(&self, id: PodcastId, speed: Option<u16>) -> Result<()> {
        self.change_podcast(id, |p| p.speed = speed)
    }

    pub fn set_checked(&self, id: PodcastId, error: Option<String>) -> Result<()> {
        self.change_podcast(id, |p| {
            p.checked_at = now();
            p.error = error;
        })
    }

    fn change_podcast(&self, id: PodcastId, change: impl FnOnce(&mut Podcast)) -> Result<()> {
        self.db.write(|tx| {
            if let Some(mut podcast) = tx.podcasts().get(id)? {
                change(&mut podcast);
                tx.podcasts().update(&podcast)?;
            }
            Ok::<_, anyhow::Error>(())
        })
    }

    pub fn remove_podcast(&self, id: PodcastId) -> Result<()> {
        self.db.podcasts().delete(id)?;
        Ok(())
    }

    /// Subscribes. The episodes a podcast comes with are not news, so they start as seen.
    pub fn add_podcast(
        &self,
        source: Source,
        feed: &Feed,
        validators: Validators,
    ) -> Result<PodcastId> {
        self.db.write(|tx| {
            let key = source.key();
            if tx.podcasts().by_key(key.clone())?.is_some() {
                bail!("You already have that podcast");
            }
            let podcast = tx.podcasts().create(|id| Podcast {
                id,
                key,
                source,
                title: feed.title.clone(),
                author: feed.author.clone(),
                description: feed.description.clone(),
                website: feed.website.clone(),
                image: feed.image.clone(),
                speed: None,
                added_at: now(),
                checked_at: now(),
                error: None,
                etag: validators.etag,
                last_modified: validators.last_modified,
            })?;
            merge_episodes(tx, podcast.id, feed, true)?;
            Ok(podcast.id)
        })
    }

    /// Takes in a feed fetched again and says how many episodes are new.
    pub fn update_podcast(
        &self,
        id: PodcastId,
        feed: &Feed,
        validators: Validators,
    ) -> Result<usize> {
        self.db.write(|tx| {
            let Some(podcast) = tx.podcasts().get(id)? else {
                return Ok(0);
            };
            tx.podcasts().update(&Podcast {
                title: feed.title.clone(),
                author: feed.author.clone(),
                description: feed.description.clone(),
                website: feed.website.clone(),
                image: feed.image.clone(),
                checked_at: now(),
                error: None,
                etag: validators.etag,
                last_modified: validators.last_modified,
                ..podcast
            })?;
            merge_episodes(tx, id, feed, false)
        })
    }

    fn view(&self, episodes: Vec<Episode>) -> Result<Vec<EpisodeView>> {
        Ok(self.db.read(|tx| {
            let podcasts: HashMap<_, _> = (tx.podcasts().all()?.into_iter())
                .map(|p| (p.id, p))
                .collect();
            let listens: HashMap<_, _> = (tx.listens().all()?.into_iter())
                .map(|l| (l.episode, l))
                .collect();
            let queued: HashSet<_> = (tx.queue_items().all()?.into_iter())
                .map(|q| q.episode)
                .collect();
            let mut downloads: HashMap<_, _> = (tx.downloads().all()?.into_iter())
                .map(|d| (d.episode, d))
                .collect();
            Ok::<_, Error>(
                episodes
                    .into_iter()
                    .filter_map(|episode| {
                        let podcast = podcasts.get(&episode.podcast)?;
                        let listen = listens.get(&episode.id);
                        Some(EpisodeView {
                            podcast: podcast.title.clone(),
                            cover: podcast.image.clone(),
                            position_ms: listen.map_or(0, |l| l.position_ms),
                            duration_ms: listen.and_then(|l| l.duration_ms).or(episode.duration_ms),
                            played: listen.is_some_and(|l| l.played),
                            listened_at: listen.map_or(0, |l| l.last_at),
                            queued: queued.contains(&episode.id),
                            download: downloads.remove(&episode.id),
                            episode,
                        })
                    })
                    .collect(),
            )
        })?)
    }

    fn view_ids(&self, ids: impl IntoIterator<Item = EpisodeId>) -> Result<Vec<EpisodeView>> {
        let mut episodes = vec![];
        for id in ids {
            episodes.extend(self.db.episodes().get(id)?);
        }
        self.view(episodes)
    }

    pub fn episode(&self, id: EpisodeId) -> Result<Option<EpisodeView>> {
        Ok(self.view_ids([id])?.pop())
    }

    pub fn note(&self, id: EpisodeId) -> Result<Option<Note>> {
        Ok(self.db.notes().by_episode(id)?.pop())
    }

    pub fn episodes_of(&self, id: PodcastId) -> Result<Vec<EpisodeView>> {
        self.view(newest_first(self.db.episodes().by_podcast(id)?))
    }

    pub fn inbox(&self) -> Result<Vec<EpisodeView>> {
        self.view(newest_first(self.db.episodes().by_seen(false)?))
    }

    pub fn queue(&self) -> Result<Vec<EpisodeView>> {
        self.view_ids(self.queue_ids()?)
    }

    pub fn history(&self) -> Result<Vec<EpisodeView>> {
        let mut listens = self.db.listens().range_by_last_at(1..)?;
        listens.reverse();
        self.view_ids(listens.into_iter().take(HISTORY_LEN).map(|l| l.episode))
    }

    pub fn downloads(&self) -> Result<Vec<EpisodeView>> {
        let mut downloads = self.db.downloads().all()?;
        downloads.sort_by_key(|d| std::cmp::Reverse((d.at, d.id.0)));
        self.view_ids(downloads.into_iter().map(|d| d.episode))
    }

    pub fn see(&self, id: EpisodeId) -> Result<()> {
        self.db.write(|tx| see(tx, id))
    }

    pub fn see_all(&self) -> Result<()> {
        self.db.write(|tx| {
            for episode in tx.episodes().by_seen(false)? {
                tx.episodes().update(&Episode {
                    seen: true,
                    ..episode
                })?;
            }
            Ok(())
        })
    }

    pub fn set_played(&self, id: EpisodeId, played: bool) -> Result<()> {
        self.db.write(|tx| {
            see(tx, id)?;
            change_listen(tx, id, |listen| {
                listen.played = played;
                listen.position_ms = 0;
            })
        })
    }

    pub fn save_progress(
        &self,
        id: EpisodeId,
        position_ms: u64,
        duration_ms: Option<u64>,
    ) -> Result<()> {
        self.db.write(|tx| {
            change_listen(tx, id, |listen| {
                listen.position_ms = position_ms;
                listen.duration_ms = duration_ms.or(listen.duration_ms);
                listen.last_at = now();
            })
        })
    }

    pub fn finish(&self, id: EpisodeId) -> Result<()> {
        self.db.write(|tx| {
            change_listen(tx, id, |listen| {
                listen.played = true;
                listen.position_ms = 0;
                listen.last_at = now();
            })
        })
    }

    pub fn queue_ids(&self) -> Result<Vec<EpisodeId>> {
        let items = self.db.queue_items().range_by_position(..)?;
        Ok(items.into_iter().map(|item| item.episode).collect())
    }

    /// Puts an episode last in the queue, or first.
    pub fn enqueue(&self, id: EpisodeId, first: bool) -> Result<()> {
        self.db.write(|tx| {
            see(tx, id)?;
            unqueue(tx, id)?;
            let items = tx.queue_items().range_by_position(..)?;
            let position = if first {
                items.first().map_or(0, |i| i.position - 1)
            } else {
                items.last().map_or(0, |i| i.position + 1)
            };
            tx.queue_items().create(|item| QueueItem {
                id: item,
                episode: id,
                position,
            })?;
            Ok(())
        })
    }

    pub fn unqueue(&self, id: EpisodeId) -> Result<()> {
        self.db.write(|tx| unqueue(tx, id))
    }

    /// Swaps an episode with the one before it in the queue, or after it.
    pub fn move_in_queue(&self, id: EpisodeId, up: bool) -> Result<()> {
        self.db.write(|tx| {
            let mut items = tx.queue_items().range_by_position(..)?;
            if !up {
                items.reverse();
            }
            let at = items.iter().position(|item| item.episode == id);
            if let Some(at) = at.filter(|at| *at > 0) {
                let (a, b) = (items[at].clone(), items[at - 1].clone());
                let (a_position, b_position) = (a.position, b.position);
                tx.queue_items().update(&QueueItem {
                    position: b_position,
                    ..a
                })?;
                tx.queue_items().update(&QueueItem {
                    position: a_position,
                    ..b
                })?;
            }
            Ok(())
        })
    }

    pub fn download(&self, id: EpisodeId) -> Result<Option<Download>> {
        Ok(self.db.downloads().by_episode(id)?.pop())
    }

    pub fn pending_downloads(&self) -> Result<Vec<EpisodeId>> {
        let downloads = self.db.downloads().all()?.into_iter();
        Ok(downloads
            .filter(|d| d.state == DownloadState::Pending)
            .map(|d| d.episode)
            .collect())
    }

    pub fn start_download(&self, id: EpisodeId) -> Result<()> {
        self.db.write(|tx| {
            see(tx, id)?;
            for old in tx.downloads().by_episode(id)? {
                tx.downloads().delete(old.id)?;
            }
            tx.downloads().create(|download| Download {
                id: download,
                episode: id,
                state: DownloadState::Pending,
                file: None,
                size: 0,
                at: now(),
            })?;
            Ok(())
        })
    }

    /// Records how a download went. False if it was removed meanwhile.
    pub fn end_download(
        &self,
        id: EpisodeId,
        outcome: std::result::Result<(String, u64), String>,
    ) -> Result<bool> {
        self.db.write(|tx| {
            let Some(download) = tx.downloads().by_episode(id)?.pop() else {
                return Ok(false);
            };
            let (state, file, size) = match outcome {
                Ok((file, size)) => (DownloadState::Done, Some(file), size),
                Err(reason) => (DownloadState::Failed { reason }, None, 0),
            };
            tx.downloads().update(&Download {
                state,
                file,
                size,
                at: now(),
                ..download
            })?;
            Ok(true)
        })
    }

    pub fn remove_download(&self, id: EpisodeId) -> Result<()> {
        self.db.write(|tx| {
            for download in tx.downloads().by_episode(id)? {
                tx.downloads().delete(download.id)?;
            }
            Ok(())
        })
    }

    pub fn log(&self) -> Result<Vec<LogEntry>> {
        let mut log = self.db.log_entries().all()?;
        log.reverse();
        Ok(log)
    }

    pub fn add_log(&self, kind: LogKind, title: String, detail: String, ok: bool) -> Result<()> {
        self.db.write(|tx| {
            tx.log_entries().create(|id| LogEntry {
                id,
                at: now(),
                kind,
                title,
                detail,
                ok,
            })?;
            let log = tx.log_entries().all()?;
            for old in &log[..log.len().saturating_sub(LOG_LEN)] {
                tx.log_entries().delete(old.id)?;
            }
            Ok(())
        })
    }
}

fn newest_first(mut episodes: Vec<Episode>) -> Vec<Episode> {
    episodes.sort_by_key(|e| (std::cmp::Reverse(e.published), e.id.0));
    episodes
}

fn see(tx: &WriteTx, id: EpisodeId) -> Result<()> {
    if let Some(episode) = tx.episodes().get(id)?.filter(|e| !e.seen) {
        tx.episodes().update(&Episode {
            seen: true,
            ..episode
        })?;
    }
    Ok(())
}

fn unqueue(tx: &WriteTx, id: EpisodeId) -> Result<()> {
    for item in tx.queue_items().by_episode(id)? {
        tx.queue_items().delete(item.id)?;
    }
    Ok(())
}

fn change_listen(tx: &WriteTx, id: EpisodeId, change: impl FnOnce(&mut Listen)) -> Result<()> {
    if !tx.episodes().contains(id)? {
        return Ok(());
    }
    let mut listen = match tx.listens().by_episode(id)?.pop() {
        Some(listen) => listen,
        None => tx.listens().create(|listen| Listen {
            id: listen,
            episode: id,
            position_ms: 0,
            duration_ms: None,
            played: false,
            last_at: 0,
        })?,
    };
    change(&mut listen);
    tx.listens().update(&listen)?;
    Ok(())
}

fn merge_episodes(tx: &WriteTx, podcast: PodcastId, feed: &Feed, seen: bool) -> Result<usize> {
    let known = tx.episodes().by_podcast(podcast)?;
    let mut by_guid: HashMap<_, _> = known.iter().map(|e| (e.guid.clone(), e)).collect();
    // A feed that moves hosts can change every guid: the same audio is the same episode.
    let by_audio: HashMap<_, _> = known
        .iter()
        .flat_map(|e| e.audio.iter().map(move |a| (a.url.clone(), e)))
        .collect();
    let in_feed: HashSet<_> = feed.episodes.iter().map(|e| e.guid.as_str()).collect();
    let mut done = HashSet::new();
    let mut taken = HashSet::new();
    let mut added = 0;
    for item in &feed.episodes {
        if !done.insert(item.guid.as_str()) {
            continue;
        }
        let old = by_guid.remove(&item.guid).or_else(|| {
            let old = item.audio.iter().find_map(|a| by_audio.get(&a.url))?;
            (!in_feed.contains(old.guid.as_str())).then_some(*old)
        });
        let old = old.filter(|old| taken.insert(old.id));
        let episode = |id, seen| Episode {
            id,
            podcast,
            guid: item.guid.clone(),
            title: item.title.clone(),
            audio: item.audio.clone(),
            image: item.image.clone(),
            link: item.link.clone(),
            duration_ms: item.duration_ms,
            published: item.published,
            seen,
        };
        let id = match old {
            Some(old) => {
                let new = episode(old.id, old.seen);
                if new != *old {
                    tx.episodes().update(&new)?;
                }
                old.id
            }
            None => {
                added += 1;
                tx.episodes().create(|id| episode(id, seen))?.id
            }
        };
        match tx.notes().by_episode(id)?.pop() {
            Some(old) if old.text == item.notes && old.format == item.notes_format => {}
            Some(old) => {
                tx.notes().update(&Note {
                    format: item.notes_format,
                    text: item.notes.clone(),
                    ..old
                })?;
            }
            None => {
                tx.notes().create(|note| Note {
                    id: note,
                    episode: id,
                    format: item.notes_format,
                    text: item.notes.clone(),
                })?;
            }
        }
    }
    Ok(added)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::feed::FeedEpisode;

    pub(crate) fn library() -> Library {
        Library::with(Db::in_memory().unwrap()).unwrap()
    }

    pub(crate) fn feed(guids: &[&str]) -> Feed {
        Feed {
            title: "Show".into(),
            author: None,
            description: String::new(),
            website: None,
            image: None,
            episodes: guids
                .iter()
                .enumerate()
                .map(|(i, guid)| FeedEpisode {
                    guid: guid.to_string(),
                    title: format!("Episode {guid}"),
                    audio: vec![Audio {
                        url: format!("https://a.com/{guid}.mp3"),
                        mime: None,
                    }],
                    image: None,
                    link: None,
                    duration_ms: Some(60_000),
                    published: 100 + i as u64,
                    notes: format!("notes {guid}"),
                    notes_format: NotesFormat::Html,
                })
                .collect(),
        }
    }

    fn source() -> Source {
        Source::Rss {
            url: "https://a.com/feed".into(),
        }
    }

    fn guids(episodes: Vec<EpisodeView>) -> Vec<String> {
        episodes.into_iter().map(|e| e.episode.guid).collect()
    }

    pub(crate) fn subscribe(library: &Library, guids: &[&str]) -> (PodcastId, Vec<EpisodeId>) {
        let podcast = library
            .add_podcast(source(), &feed(guids), Validators::default())
            .unwrap();
        let mut episodes = library.episodes_of(podcast).unwrap();
        episodes.reverse();
        (podcast, episodes.iter().map(|e| e.episode.id).collect())
    }

    #[test]
    fn inbox_has_only_what_is_new() {
        let library = library();
        let (podcast, _) = subscribe(&library, &["a", "b"]);
        assert!(library.inbox().unwrap().is_empty());
        let update = |guids| {
            library
                .update_podcast(podcast, &feed(guids), Validators::default())
                .unwrap()
        };
        assert_eq!(update(&["a", "b", "c", "d"]), 2);
        assert_eq!(update(&["a", "b", "c", "d"]), 0);
        assert_eq!(guids(library.inbox().unwrap()), ["d", "c"]);
        let first = library.inbox().unwrap()[0].episode.id;
        library.see(first).unwrap();
        assert_eq!(guids(library.inbox().unwrap()), ["c"]);
        library.see_all().unwrap();
        assert!(library.inbox().unwrap().is_empty());
        assert!(
            library
                .add_podcast(source(), &feed(&[]), Validators::default())
                .is_err()
        );
    }

    #[test]
    fn keeps_progress_when_guids_change() {
        let library = library();
        let (podcast, ids) = subscribe(&library, &["a", "b"]);
        library.save_progress(ids[0], 5_000, None).unwrap();
        let mut moved = feed(&["a", "b"]);
        moved.episodes[0].guid = "moved".into();
        moved.episodes.push(moved.episodes[1].clone());
        let added = library
            .update_podcast(podcast, &moved, Validators::default())
            .unwrap();
        assert_eq!(added, 0);
        let episode = library.episode(ids[0]).unwrap().unwrap();
        assert_eq!(episode.episode.guid, "moved");
        assert_eq!(episode.position_ms, 5_000);
    }

    #[test]
    fn queue_keeps_its_order() {
        let library = library();
        let (_, ids) = subscribe(&library, &["a", "b", "c"]);
        library.enqueue(ids[0], false).unwrap();
        library.enqueue(ids[1], false).unwrap();
        library.enqueue(ids[2], true).unwrap();
        assert_eq!(guids(library.queue().unwrap()), ["c", "a", "b"]);
        library.move_in_queue(ids[2], true).unwrap();
        library.move_in_queue(ids[2], false).unwrap();
        assert_eq!(guids(library.queue().unwrap()), ["a", "c", "b"]);
        library.move_in_queue(ids[1], true).unwrap();
        library.unqueue(ids[0]).unwrap();
        assert_eq!(guids(library.queue().unwrap()), ["b", "c"]);
    }

    #[test]
    fn tells_what_was_heard() {
        let library = library();
        let (_, ids) = subscribe(&library, &["a", "b"]);
        library.save_progress(ids[0], 5_000, Some(61_000)).unwrap();
        library.set_played(ids[1], true).unwrap();
        let history = library.history().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].position_ms, 5_000);
        assert_eq!(history[0].duration_ms, Some(61_000));
        assert!(!history[0].played);
        library.finish(ids[0]).unwrap();
        let episode = library.episode(ids[0]).unwrap().unwrap();
        assert!(episode.played);
        assert_eq!(episode.position_ms, 0);
    }

    #[test]
    fn speeds_and_removal() {
        let library = library();
        let (podcast, ids) = subscribe(&library, &["a"]);
        library.set_speed(150).unwrap();
        assert_eq!(library.speed_of(podcast).unwrap(), 150);
        library.set_podcast_speed(podcast, Some(80)).unwrap();
        assert_eq!(library.speed_of(podcast).unwrap(), 80);
        library.enqueue(ids[0], false).unwrap();
        library.start_download(ids[0]).unwrap();
        library.save_progress(ids[0], 1, None).unwrap();
        library.set_current(Some(ids[0])).unwrap();
        library.remove_podcast(podcast).unwrap();
        assert!(library.queue().unwrap().is_empty());
        assert!(library.downloads().unwrap().is_empty());
        assert!(library.history().unwrap().is_empty());
        assert_eq!(library.current().unwrap(), None);
        assert!(!library.end_download(ids[0], Err("x".into())).unwrap());
    }
}
