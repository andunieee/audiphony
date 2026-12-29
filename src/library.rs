use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use anyhow::{Context, Result, bail};
use jiff::Timestamp;
use orangedb::Error;

use crate::{
    feed::{Feed, FeedChapters, Validators, youtube::Found},
    store::*,
};

const SETTINGS: SettingId = SettingId(0);
const SPEED_PRESETS: [u16; 4] = [100, 125, 150, 200];
const HISTORY_LEN: usize = 300;
const LOG_LEN: usize = 300;
const DAY: u64 = 24 * 60 * 60;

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
    pub favorite: bool,
    pub download: Option<Download>,
}

impl EpisodeView {
    /// Whether it is a file in a folder of the user's, with nothing to download.
    pub fn is_local(&self) -> bool {
        let mut audio = self.episode.audio.iter();
        audio.all(|audio| !audio.url.starts_with("http"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PodcastView {
    pub podcast: Podcast,
    pub unseen: usize,
    pub archived: bool,
}

impl Library {
    pub fn open(path: &Path) -> Result<Self> {
        Self::with(Db::open(path)?)
    }

    fn with(db: Db) -> Result<Self> {
        if !db.settings().contains(SETTINGS)? {
            db.settings().insert(&Setting::default())?;
        }
        if db.speed_presets().all()?.is_empty() {
            for speed in SPEED_PRESETS {
                let id = SpeedPresetId(speed);
                db.speed_presets().insert(&SpeedPreset { id })?;
            }
        }
        Ok(Self { db })
    }

    pub fn settings(&self) -> Result<Setting> {
        self.db
            .settings()
            .get(SETTINGS)?
            .context("the settings are missing")
    }

    pub fn change_settings(&self, change: impl FnOnce(&mut Setting)) -> Result<()> {
        self.db.write(|tx| {
            if let Some(mut settings) = tx.settings().get(SETTINGS)? {
                change(&mut settings);
                tx.settings().update(&settings)?;
            }
            Ok(())
        })
    }

    pub fn speed(&self) -> Result<u16> {
        Ok(self.settings()?.speed)
    }

    pub fn set_speed(&self, speed: u16) -> Result<()> {
        self.change_settings(|s| s.speed = speed)
    }

    /// From the slowest.
    pub fn speed_presets(&self) -> Result<Vec<u16>> {
        let presets = self.db.speed_presets().all()?;
        Ok(presets.into_iter().map(|preset| preset.id.0).collect())
    }

    pub fn add_speed_preset(&self, speed: u16) -> Result<()> {
        let preset = SpeedPreset {
            id: SpeedPresetId(speed),
        };
        if !self.db.speed_presets().contains(&preset.id)? {
            self.db.speed_presets().insert(&preset)?;
        }
        Ok(())
    }

    /// The last one stays.
    pub fn remove_speed_preset(&self, speed: u16) -> Result<()> {
        if self.speed_presets()?.len() > 1 {
            self.db.speed_presets().delete(SpeedPresetId(speed))?;
        }
        Ok(())
    }

    /// Changes the podcast's own speed if it has one, else the global one.
    pub fn change_speed(&self, id: PodcastId, speed: u16) -> Result<()> {
        match self.podcast(id)?.and_then(|p| p.speed) {
            Some(_) => self.set_podcast_speed(id, Some(speed)),
            None => self.set_speed(speed),
        }
    }

    pub fn current(&self) -> Result<Option<EpisodeId>> {
        Ok(self.settings()?.current)
    }

    pub fn set_current(&self, current: Option<EpisodeId>) -> Result<()> {
        self.change_settings(|s| s.current = current)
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
        let archived = self.archived()?;
        let mut podcasts: Vec<_> = self
            .db
            .podcasts()
            .all()?
            .into_iter()
            .map(|podcast| PodcastView {
                unseen: unseen.get(&podcast.id).copied().unwrap_or(0),
                archived: archived.contains(&podcast.id),
                podcast,
            })
            .collect();
        podcasts.sort_by_cached_key(|p| p.podcast.title.to_lowercase());
        Ok(podcasts)
    }

    fn archived(&self) -> Result<HashSet<PodcastId>> {
        let archivals = self.db.archivals().all()?;
        Ok(archivals.into_iter().map(|a| a.podcast).collect())
    }

    pub fn is_archived(&self, id: PodcastId) -> Result<bool> {
        Ok(!self.db.archivals().by_podcast(id)?.is_empty())
    }

    /// Hides a podcast and takes its episodes out of the inbox.
    pub fn archive(&self, id: PodcastId) -> Result<()> {
        self.db.write(|tx| {
            if tx.archivals().by_podcast(id)?.is_empty() {
                tx.archivals().create(|archival| Archival {
                    id: archival,
                    podcast: id,
                })?;
            }
            for episode in tx.episodes().by_podcast(id)? {
                see(tx, episode.id)?;
            }
            Ok(())
        })
    }

    /// Brings an archived podcast back. What came out in between is not news.
    pub fn restore(&self, id: PodcastId) -> Result<()> {
        self.db.write(|tx| {
            for archival in tx.archivals().by_podcast(id)? {
                tx.archivals().delete(archival.id)?;
            }
            if let Some(podcast) = tx.podcasts().get(id)? {
                tx.podcasts().update(&Podcast {
                    added_at: now(),
                    ..podcast
                })?;
            }
            Ok(())
        })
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

    pub fn change_podcast(&self, id: PodcastId, change: impl FnOnce(&mut Podcast)) -> Result<()> {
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
                boost_db: 0,
                arrivals: Arrivals::Inbox,
                delete_played: None,
                sort: Sort::Newest,
                added_at: now(),
                checked_at: now(),
                error: None,
                etag: validators.etag,
                last_modified: validators.last_modified,
            })?;
            merge_episodes(tx, podcast.id, feed, None)?;
            Ok(podcast.id)
        })
    }

    /// Takes in a feed fetched again and gives the titles of the new episodes.
    pub fn update_podcast(
        &self,
        id: PodcastId,
        feed: &Feed,
        validators: Validators,
    ) -> Result<Vec<String>> {
        self.db.write(|tx| {
            let Some(podcast) = tx.podcasts().get(id)? else {
                return Ok(vec![]);
            };
            let is_folder = podcast.source.is_folder();
            let arrivals = if tx.archivals().by_podcast(id)?.is_empty() {
                podcast.arrivals
            } else {
                Arrivals::Nowhere
            };
            // The date of a file does not tell when it got to the folder.
            let since = if is_folder { 0 } else { podcast.added_at };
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
            let added = merge_episodes(tx, id, feed, Some((arrivals, since)))?;
            if is_folder {
                let here: HashSet<_> = feed.episodes.iter().map(|e| e.guid.as_str()).collect();
                for episode in tx.episodes().by_podcast(id)? {
                    if !here.contains(episode.guid.as_str()) {
                        tx.episodes().delete(episode.id)?;
                    }
                }
            }
            Ok(added)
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
            let favorites: HashSet<_> = (tx.favorites().all()?.into_iter())
                .map(|f| f.episode)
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
                            favorite: favorites.contains(&episode.id),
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

    /// All but those of archived podcasts.
    pub fn all_episodes(&self) -> Result<Vec<EpisodeView>> {
        let archived = self.archived()?;
        let mut episodes = self.db.episodes().all()?;
        episodes.retain(|episode| !archived.contains(&episode.podcast));
        self.view(episodes)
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

    #[cfg(test)]
    pub fn change_listen(&self, id: EpisodeId, change: impl FnOnce(&mut Listen)) -> Result<()> {
        self.db.write(|tx| change_listen(tx, id, change))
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

    pub fn set_favorite(&self, id: EpisodeId, favorite: bool) -> Result<()> {
        self.db.write(|tx| {
            for old in tx.favorites().by_episode(id)? {
                tx.favorites().delete(old.id)?;
            }
            if favorite {
                tx.favorites().create(|favorite| Favorite {
                    id: favorite,
                    episode: id,
                })?;
            }
            Ok(())
        })
    }

    /// Whether the download of an episode should go, now that it was played.
    pub fn is_disposable(&self, id: EpisodeId) -> Result<bool> {
        let Some(view) = self.episode(id)? else {
            return Ok(false);
        };
        let podcast = self.podcast(view.episode.podcast)?;
        let wanted = match podcast.and_then(|p| p.delete_played) {
            Some(own) => own,
            None => self.settings()?.delete_played,
        };
        let done = view
            .download
            .is_some_and(|d| d.state == DownloadState::Done);
        Ok(wanted && done && view.played && !view.favorite)
    }

    pub fn chapters(&self, id: EpisodeId) -> Result<Option<ChapterList>> {
        Ok(self.db.chapter_lists().by_episode(id)?.pop())
    }

    pub fn set_chapters(&self, id: ChapterListId, chapters: Vec<Chapter>) -> Result<()> {
        self.db.write(|tx| {
            if let Some(list) = tx.chapter_lists().get(id)? {
                tx.chapter_lists()
                    .update(&ChapterList { chapters, ..list })?;
            }
            Ok(())
        })
    }

    /// Takes in what only looking a video up tells.
    pub fn set_found(&self, id: EpisodeId, found: &Found) -> Result<()> {
        self.db.write(|tx| {
            let Some(episode) = tx.episodes().get(id)? else {
                return Ok(());
            };
            tx.episodes().update(&Episode {
                published: found.published.unwrap_or(episode.published),
                ..episode
            })?;
            if let Some(note) = tx.notes().by_episode(id)?.pop() {
                tx.notes().update(&Note {
                    format: NotesFormat::Html,
                    text: found.notes.clone(),
                    ..note
                })?;
            }
            if !found.chapters.is_empty() {
                let chapters = FeedChapters::Here(found.chapters.clone());
                merge_chapters(tx, id, Some(&chapters))?;
            }
            Ok(())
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
            enqueue(tx, id, first)
        })
    }

    pub fn clear_queue(&self) -> Result<()> {
        self.db.write(|tx| {
            for item in tx.queue_items().all()? {
                tx.queue_items().delete(item.id)?;
            }
            Ok(())
        })
    }

    /// How long the queue takes at the speeds of its podcasts.
    pub fn queue_left_ms(&self) -> Result<u64> {
        let mut left = 0;
        for view in self.queue()? {
            let ms = view.duration_ms.unwrap_or(0);
            let speed = self.speed_of(view.episode.podcast)?.max(1);
            left += ms.saturating_sub(view.position_ms) * 100 / u64::from(speed);
        }
        Ok(left)
    }

    pub fn unqueue(&self, id: EpisodeId) -> Result<()> {
        self.db.write(|tx| unqueue(tx, id))
    }

    pub fn move_in_queue(&self, id: EpisodeId, to: Move) -> Result<()> {
        self.db.write(|tx| {
            let mut items = tx.queue_items().range_by_position(..)?;
            let Some(at) = items.iter().position(|item| item.episode == id) else {
                return Ok(());
            };
            let last = items.len() - 1;
            let to = match to {
                Move::Up => at.saturating_sub(1),
                Move::Down => (at + 1).min(last),
                Move::Top => 0,
                Move::Bottom => last,
            };
            let item = items.remove(at);
            items.insert(to, item);
            for (position, item) in (0..).zip(items) {
                if item.position != position {
                    tx.queue_items().update(&QueueItem { position, ..item })?;
                }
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Up,
    Down,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Filter {
    #[default]
    All,
    Unplayed,
    Started,
    Downloaded,
    Favorites,
}

/// The episodes that `query` and `filter` let through, in order.
pub fn arrange(
    mut episodes: Vec<EpisodeView>,
    query: &str,
    filter: Filter,
    sort: Sort,
) -> Vec<EpisodeView> {
    let query = query.trim().to_lowercase();
    episodes.retain(|view| {
        let kept = match filter {
            Filter::All => true,
            Filter::Unplayed => !view.played,
            Filter::Started => !view.played && view.position_ms > 0,
            Filter::Downloaded => {
                (view.download.as_ref()).is_some_and(|d| d.state == DownloadState::Done)
            }
            Filter::Favorites => view.favorite,
        };
        kept && (query.is_empty()
            || view.episode.title.to_lowercase().contains(&query)
            || view.podcast.to_lowercase().contains(&query))
    });
    match sort {
        Sort::Newest => {
            episodes.sort_by_key(|v| (std::cmp::Reverse(v.episode.published), v.episode.id.0))
        }
        Sort::Oldest => {
            episodes.sort_by_key(|v| (v.episode.published, std::cmp::Reverse(v.episode.id.0)))
        }
        Sort::Shortest => episodes.sort_by_key(|v| v.duration_ms.unwrap_or(u64::MAX)),
        Sort::Longest => episodes.sort_by_key(|v| std::cmp::Reverse(v.duration_ms)),
    }
    episodes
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

fn enqueue(tx: &WriteTx, id: EpisodeId, first: bool) -> Result<()> {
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

/// New episodes are news with `arrivals`, unless they are from well before the podcast was added.
/// Gives the titles of the news.
fn merge_episodes(
    tx: &WriteTx,
    podcast: PodcastId,
    feed: &Feed,
    arrivals: Option<(Arrivals, u64)>,
) -> Result<Vec<String>> {
    let is_news = |published: u64| {
        arrivals.is_some_and(|(_, since)| published == 0 || published + DAY >= since)
    };
    let arrivals = arrivals.map(|(arrivals, _)| arrivals);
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
    let mut added = vec![];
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
                let mut new = episode(old.id, old.seen);
                if item.is_outline && old.published > 0 {
                    new.published = old.published;
                }
                if new != *old {
                    tx.episodes().update(&new)?;
                }
                old.id
            }
            None => {
                let news = is_news(item.published);
                let seen = !news || arrivals != Some(Arrivals::Inbox);
                let new = tx.episodes().create(|id| episode(id, seen))?;
                let id = new.id;
                if news {
                    added.push(new);
                }
                id
            }
        };
        if item.is_outline && old.is_some() {
            continue;
        }
        merge_chapters(tx, id, item.chapters.as_ref())?;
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
    if arrivals == Some(Arrivals::Queue) {
        let mut oldest_first: Vec<_> = added.iter().rev().collect();
        oldest_first.sort_by_key(|e| e.published);
        for episode in oldest_first {
            enqueue(tx, episode.id, false)?;
        }
    }
    Ok(added.into_iter().map(|e| e.title).collect())
}

fn merge_chapters(tx: &WriteTx, episode: EpisodeId, new: Option<&FeedChapters>) -> Result<()> {
    let old = tx.chapter_lists().by_episode(episode)?.pop();
    let (url, chapters) = match (new, &old) {
        (None, None) => return Ok(()),
        (None, Some(old)) => {
            tx.chapter_lists().delete(old.id)?;
            return Ok(());
        }
        (Some(FeedChapters::At(url)), Some(old)) if old.url.as_ref() == Some(url) => return Ok(()),
        (Some(FeedChapters::At(url)), _) => (Some(url.clone()), vec![]),
        (Some(FeedChapters::Here(chapters)), _) => (None, chapters.clone()),
    };
    match old {
        Some(old) if old.url == url && old.chapters == chapters => {}
        Some(old) => {
            tx.chapter_lists().update(&ChapterList {
                url,
                chapters,
                ..old
            })?;
        }
        None => {
            tx.chapter_lists().create(|id| ChapterList {
                id,
                episode,
                url,
                chapters,
            })?;
        }
    }
    Ok(())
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
                        is_page: false,
                    }],
                    image: None,
                    link: None,
                    chapters: None,
                    duration_ms: Some(60_000),
                    published: 100 + i as u64,
                    notes: format!("notes {guid}"),
                    notes_format: NotesFormat::Html,
                    is_outline: false,
                })
                .collect(),
            source: None,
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
        library.change_podcast(podcast, |p| p.added_at = 0).unwrap();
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
        assert_eq!(update(&["a", "b", "c", "d"]).len(), 2);
        assert!(update(&["a", "b", "c", "d"]).is_empty());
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
        assert!(added.is_empty());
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
        library.move_in_queue(ids[2], Move::Up).unwrap();
        library.move_in_queue(ids[2], Move::Down).unwrap();
        assert_eq!(guids(library.queue().unwrap()), ["a", "c", "b"]);
        library.move_in_queue(ids[1], Move::Up).unwrap();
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
    fn archives_and_restores() {
        let library = library();
        let (podcast, ids) = subscribe(&library, &["a"]);
        let update = |guids: &[&str]| {
            library
                .update_podcast(podcast, &feed(guids), Validators::default())
                .unwrap()
        };
        library.change_podcast(podcast, |p| p.added_at = 0).unwrap();
        update(&["a", "b"]);
        assert_eq!(library.inbox().unwrap().len(), 1);
        library.save_progress(ids[0], 5_000, None).unwrap();

        library.archive(podcast).unwrap();
        library.archive(podcast).unwrap();
        assert!(library.podcasts().unwrap()[0].archived);
        assert!(library.inbox().unwrap().is_empty());
        assert!(library.all_episodes().unwrap().is_empty());
        assert_eq!(library.episodes_of(podcast).unwrap().len(), 2);
        assert_eq!(library.history().unwrap().len(), 1);
        update(&["a", "b", "c"]);
        assert!(library.inbox().unwrap().is_empty());

        library.restore(podcast).unwrap();
        assert!(!library.is_archived(podcast).unwrap());
        assert_eq!(library.all_episodes().unwrap().len(), 3);
        update(&["a", "b", "c", "d"]);
        assert!(library.inbox().unwrap().is_empty());
    }

    #[test]
    fn speed_presets() {
        let library = library();
        assert_eq!(library.speed_presets().unwrap(), SPEED_PRESETS);
        library.add_speed_preset(110).unwrap();
        library.add_speed_preset(110).unwrap();
        assert_eq!(library.speed_presets().unwrap(), [100, 110, 125, 150, 200]);
        for speed in library.speed_presets().unwrap() {
            library.remove_speed_preset(speed).unwrap();
        }
        assert_eq!(library.speed_presets().unwrap(), [200]);

        let (podcast, _) = subscribe(&library, &["a"]);
        library.change_speed(podcast, 125).unwrap();
        assert_eq!(library.speed().unwrap(), 125);
        library.set_podcast_speed(podcast, Some(80)).unwrap();
        library.change_speed(podcast, 200).unwrap();
        assert_eq!(library.speed_of(podcast).unwrap(), 200);
        assert_eq!(library.speed().unwrap(), 125);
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

    #[test]
    fn new_episodes_go_where_the_podcast_says() {
        let library = library();
        let (podcast, _) = subscribe(&library, &["a"]);
        let mut guids_so_far = vec!["a"];
        let mut arrive = |new: &[&'static str], arrivals| {
            guids_so_far.extend(new);
            library
                .change_podcast(podcast, |p| p.arrivals = arrivals)
                .unwrap();
            library
                .update_podcast(podcast, &feed(&guids_so_far), Validators::default())
                .unwrap()
        };
        assert_eq!(arrive(&["b", "c"], Arrivals::Queue).len(), 2);
        assert_eq!(arrive(&["d"], Arrivals::Nowhere), ["Episode d"]);
        assert!(library.inbox().unwrap().is_empty());
        assert_eq!(guids(library.queue().unwrap()), ["b", "c"]);
        library.set_speed(200).unwrap();
        assert_eq!(library.queue_left_ms().unwrap(), 60_000);
        library.clear_queue().unwrap();
        assert!(library.queue().unwrap().is_empty());
    }

    #[test]
    fn outlines_leave_what_was_found() {
        let library = library();
        let mut outline = feed(&["a"]);
        outline.episodes[0].is_outline = true;
        outline.episodes[0].published = 500;
        let podcast = library
            .add_podcast(source(), &outline, Validators::default())
            .unwrap();
        let id = library.episodes_of(podcast).unwrap()[0].episode.id;
        let found = Found {
            url: "https://a.com".into(),
            published: Some(512),
            notes: "All of them".into(),
            chapters: vec![Chapter {
                start_ms: 0,
                title: "Intro".into(),
            }],
        };
        library.set_found(id, &found).unwrap();
        outline.episodes[0].published = 400;
        outline.episodes[0].title = "New title".into();
        library
            .update_podcast(podcast, &outline, Validators::default())
            .unwrap();
        let episode = library.episode(id).unwrap().unwrap().episode;
        assert_eq!((episode.published, &*episode.title), (512, "New title"));
        assert_eq!(library.note(id).unwrap().unwrap().text, "All of them");
        assert_eq!(library.chapters(id).unwrap().unwrap().chapters.len(), 1);
    }

    #[test]
    fn moves_to_the_ends_of_the_queue() {
        let library = library();
        let (_, ids) = subscribe(&library, &["a", "b", "c"]);
        for id in &ids {
            library.enqueue(*id, false).unwrap();
        }
        library.move_in_queue(ids[2], Move::Top).unwrap();
        library.move_in_queue(ids[0], Move::Bottom).unwrap();
        library.move_in_queue(ids[0], Move::Down).unwrap();
        assert_eq!(guids(library.queue().unwrap()), ["c", "b", "a"]);
    }

    #[test]
    fn finds_and_sorts_episodes() {
        let library = library();
        let (_, ids) = subscribe(&library, &["a", "b", "c"]);
        library.set_favorite(ids[1], true).unwrap();
        library.set_favorite(ids[1], true).unwrap();
        library.finish(ids[0]).unwrap();
        library.save_progress(ids[2], 5, Some(9_000)).unwrap();
        let find = |query, filter, sort| {
            guids(arrange(
                library.all_episodes().unwrap(),
                query,
                filter,
                sort,
            ))
        };
        assert_eq!(find("", Filter::All, Sort::Newest), ["c", "b", "a"]);
        assert_eq!(find("", Filter::Unplayed, Sort::Oldest), ["b", "c"]);
        assert_eq!(find("", Filter::Started, Sort::Newest), ["c"]);
        assert_eq!(find("", Filter::Favorites, Sort::Newest), ["b"]);
        assert_eq!(find("", Filter::All, Sort::Shortest)[0], "c");
        assert_eq!(find(" EPISODE B", Filter::All, Sort::Newest), ["b"]);
        assert_eq!(find("show", Filter::All, Sort::Newest).len(), 3);
        library.set_favorite(ids[1], false).unwrap();
        assert!(find("", Filter::Favorites, Sort::Newest).is_empty());
    }

    #[test]
    fn played_downloads_can_go() {
        let library = library();
        let (podcast, ids) = subscribe(&library, &["a"]);
        library.start_download(ids[0]).unwrap();
        library
            .end_download(ids[0], Ok(("1.mp3".into(), 1)))
            .unwrap();
        library.finish(ids[0]).unwrap();
        let disposable = || library.is_disposable(ids[0]).unwrap();
        assert!(!disposable());
        library.change_settings(|s| s.delete_played = true).unwrap();
        assert!(disposable());
        library.set_favorite(ids[0], true).unwrap();
        assert!(!disposable());
        library.set_favorite(ids[0], false).unwrap();
        library
            .change_podcast(podcast, |p| p.delete_played = Some(false))
            .unwrap();
        assert!(!disposable());
    }

    #[test]
    fn keeps_fetched_chapters() {
        let library = library();
        let mut feed = feed(&["a"]);
        feed.episodes[0].chapters = Some(FeedChapters::At("https://a.com/c.json".into()));
        let podcast = library
            .add_podcast(source(), &feed, Validators::default())
            .unwrap();
        let id = library.episodes_of(podcast).unwrap()[0].episode.id;
        let list = library.chapters(id).unwrap().unwrap();
        let chapters = vec![Chapter {
            start_ms: 0,
            title: "Intro".into(),
        }];
        library.set_chapters(list.id, chapters.clone()).unwrap();
        let update = |feed: &Feed| {
            library
                .update_podcast(podcast, feed, Validators::default())
                .unwrap()
        };
        update(&feed);
        assert_eq!(library.chapters(id).unwrap().unwrap().chapters, chapters);
        feed.episodes[0].chapters = None;
        update(&feed);
        assert!(library.chapters(id).unwrap().is_none());
    }

    #[test]
    fn late_finds_are_not_news() {
        let library = library();
        let source = Source::Nostr {
            pubkey: "ab".into(),
            relays: vec![],
        };
        let id = library
            .add_podcast(source, &feed(&["a"]), Validators::default())
            .unwrap();
        let mut later = feed(&["old", "new"]);
        later.episodes[0].published = now() - 2 * DAY;
        later.episodes[1].published = now();
        let new = library
            .update_podcast(id, &later, Validators::default())
            .unwrap();
        assert_eq!(new, [later.episodes[1].title.clone()]);
        assert_eq!(library.inbox().unwrap().len(), 1);
        assert_eq!(library.episodes_of(id).unwrap().len(), 3);
    }
}
