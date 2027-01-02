use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasher, RandomState},
    path::Path,
};

use anyhow::{Context, Result, bail};
use jiff::Timestamp;
use ritualistic::SecretKey;

use crate::{
    ads::Ads,
    downloads::{Download, DownloadState, Downloads, name_of},
    feed::{Feed, FeedChapters, FeedEpisode, youtube::Found},
    state::{Settings, StateFile},
    store::*,
};

const HISTORY_LEN: usize = 300;
const LOG_LEN: usize = 300;
const DAY: u64 = 24 * 60 * 60;

pub fn now() -> u64 {
    Timestamp::now().as_second().max(0) as u64
}

/// What is kept, and every way of reading and changing it.
pub struct Library {
    db: Db,
    state: StateFile,
    downloads: Downloads,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EpisodeView {
    pub episode: Episode,
    pub podcast: String,
    pub cover: Option<String>,
    pub duration_ms: Option<u64>,
    pub queued: bool,
    pub hidden: bool,
    pub download: Option<Download>,
}

impl EpisodeView {
    /// Whether it is a file in a folder of the user's, with nothing to download.
    pub fn is_local(&self) -> bool {
        let mut audio = self.episode.audio.iter();
        audio.all(|audio| !audio.url.starts_with("http"))
    }

    /// YouTube videos have to be downloaded.
    pub fn can_stream(&self) -> bool {
        let mut audio = self.episode.audio.iter();
        audio.any(|audio| audio.url.starts_with("http") && !audio.is_page)
    }

    /// Whether it cannot be played before it is downloaded.
    pub fn needs_download(&self) -> bool {
        !self.is_local() && !self.can_stream() && !self.is_downloaded()
    }

    pub fn is_downloaded(&self) -> bool {
        (self.download.as_ref()).is_some_and(|d| d.state == DownloadState::Done)
    }

    /// Others could not get the same file from a page.
    pub fn can_mark_ads(&self) -> bool {
        self.is_downloaded() && self.can_stream()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PodcastView {
    pub podcast: Podcast,
    pub unseen: usize,
}

impl Library {
    pub fn open(dir: &Path) -> Result<Self> {
        let db = Db::open(dir.join("audiphony.redb"))?;
        let state = StateFile::open(dir.join("state.json"))?;
        let downloads = Downloads::open(dir.join("audio"), || {
            let podcasts = db.podcasts().all()?.into_iter();
            let keys: HashMap<_, _> = podcasts.map(|p| (p.id, p.key)).collect();
            let episodes = db.episodes().all()?.into_iter();
            Ok(episodes
                .filter_map(|e| Some((name_of(keys.get(&e.podcast)?, &e.guid), e.id)))
                .collect())
        })?;
        let mut gone = vec![];
        for id in state.read(|s| s.queue.iter().copied().chain(s.current).collect::<Vec<_>>()) {
            if !db.episodes().contains(id)? {
                gone.push(id);
            }
        }
        let library = Self {
            db,
            state,
            downloads,
        };
        library.forget(&gone)?;
        Ok(library)
    }

    pub fn settings(&self) -> Settings {
        self.state.read(|s| s.settings.clone())
    }

    pub fn change_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<()> {
        self.state.change(|s| change(&mut s.settings))
    }

    #[cfg(test)]
    pub fn set_speed(&self, speed: u16) -> Result<()> {
        self.change_settings(|s| s.speed = speed)
    }

    pub fn add_speed_preset(&self, speed: u16) -> Result<()> {
        self.change_settings(|s| {
            s.speed_presets.push(speed);
            s.speed_presets.sort();
            s.speed_presets.dedup();
        })
    }

    /// Removes a preset, unless it is the last one.
    pub fn remove_speed_preset(&self, speed: u16) -> Result<()> {
        self.change_settings(|s| {
            if s.speed_presets.len() > 1 {
                s.speed_presets.retain(|preset| *preset != speed);
            }
        })
    }

    /// Changes the speed of the podcast if it has its own, or else the global one.
    pub fn change_speed(&self, id: PodcastId, speed: u16) -> Result<()> {
        match self.podcast(id)?.and_then(|p| p.speed) {
            Some(_) => self.set_podcast_speed(id, Some(speed)),
            None => self.change_settings(|s| s.speed = speed),
        }
    }

    pub fn current(&self) -> Option<EpisodeId> {
        self.state.read(|s| s.current)
    }

    pub fn set_current(&self, current: Option<EpisodeId>) -> Result<()> {
        self.state.change(|s| s.current = current)
    }

    pub fn device(&self) -> Result<u64> {
        if let Some(device) = self.state.read(|s| s.device) {
            return Ok(device);
        }
        let random = RandomState::new().hash_one(now());
        self.state.change(|s| {
            s.device.get_or_insert(random);
        })?;
        Ok(self.state.read(|s| s.device).unwrap_or(random))
    }

    /// The key of this device on nostr, made when it is first needed.
    pub fn nostr_key(&self) -> Result<SecretKey> {
        let random = SecretKey::generate().to_hex();
        self.state.change(|s| {
            s.nostr_key.get_or_insert(random);
        })?;
        let key = self.state.read(|s| s.nostr_key.clone());
        let key = key.context("There is no nostr key")?;
        key.parse().context("The nostr key is broken")
    }

    pub fn ads(&self, id: EpisodeId) -> Result<Ads> {
        self.downloads.ads(id)
    }

    pub fn change_ads(&self, id: EpisodeId, change: impl FnOnce(&mut Ads)) -> Result<()> {
        self.downloads.change_ads(id, change)
    }

    pub fn speed_of(&self, id: PodcastId) -> Result<u16> {
        match self.podcast(id)?.and_then(|p| p.speed) {
            Some(speed) => Ok(speed),
            None => Ok(self.settings().speed),
        }
    }

    pub fn podcast(&self, id: PodcastId) -> Result<Option<Podcast>> {
        Ok(self.db.podcasts().get(id)?)
    }

    pub fn podcast_with_key(&self, key: &str) -> Result<Option<Podcast>> {
        Ok(self.db.podcasts().by_key(key.to_owned())?)
    }

    /// Favorites first.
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
        podcasts.sort_by_cached_key(|p| (!p.podcast.favorite, p.podcast.title.to_lowercase()));
        Ok(podcasts)
    }

    /// Hides a podcast and takes its episodes out of the inbox.
    pub fn archive(&self, id: PodcastId) -> Result<()> {
        self.db.write(|tx| {
            change_podcast(tx, id, |p| p.archived = true)?;
            for episode in tx.episodes().by_podcast(id)? {
                see(tx, episode.id)?;
            }
            Ok(())
        })
    }

    /// Brings an archived podcast back. What came out in between is not news.
    pub fn restore(&self, id: PodcastId) -> Result<()> {
        self.change_podcast(id, |p| {
            p.archived = false;
            p.added_at = now();
        })
    }

    /// What came out while a podcast was not updated is not news.
    pub fn set_updates(&self, id: PodcastId, updates: bool) -> Result<()> {
        self.change_podcast(id, |p| {
            if updates && !p.updates {
                p.added_at = now();
            }
            p.updates = updates;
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
        self.db.write(|tx| change_podcast(tx, id, change))
    }

    pub fn remove_podcast(&self, id: PodcastId) -> Result<()> {
        let episodes = self.db.episodes().by_podcast(id)?;
        self.db.podcasts().delete(id)?;
        self.forget(&episodes.iter().map(|e| e.id).collect::<Vec<_>>())
    }

    /// Drops what is kept outside the database of episodes that are gone.
    fn forget(&self, gone: &[EpisodeId]) -> Result<()> {
        self.state.change(|s| {
            s.queue.retain(|id| !gone.contains(id));
            s.current = s.current.filter(|id| !gone.contains(id));
        })?;
        for id in gone {
            self.downloads.remove(*id)?;
        }
        Ok(())
    }

    /// Subscribes. The episodes a podcast comes with are not news, so they start as seen.
    pub fn add_podcast(&self, source: Source, feed: &Feed, synced: Synced) -> Result<PodcastId> {
        self.db.write(|tx| {
            let key = source.key();
            if tx.podcasts().by_key(key.clone())?.is_some() {
                bail!("You already have that podcast");
            }
            let podcast = tx.podcasts().create(|id| Podcast {
                id,
                title: feed.title.clone(),
                author: feed.author.clone(),
                description: feed.description.clone(),
                website: feed.website.clone(),
                image: feed.image.clone(),
                synced: synced,
                ..blank_podcast(source)
            })?;
            merge_episodes(tx, podcast.id, feed, None)?;
            Ok(podcast.id)
        })
    }

    /// Keeps a podcast that was only looked at, archived, and gives the id its episode at `index` has.
    /// What the podcast was read up to stays as it is if it is there already.
    pub fn keep(
        &self,
        podcast: Podcast,
        feed: &Feed,
        index: Option<usize>,
    ) -> Result<(PodcastId, Option<EpisodeId>)> {
        self.db.write(|tx| {
            let id = match tx.podcasts().by_key(podcast.key.clone())? {
                Some(old) => old.id,
                None => {
                    let new = tx.podcasts().create(|id| Podcast {
                        id,
                        archived: true,
                        ..podcast
                    })?;
                    new.id
                }
            };
            let known = tx.episodes().by_podcast(id)?;
            let new = Feed {
                episodes: without_known(&feed.episodes, &known),
                ..feed.clone()
            };
            merge_episodes(tx, id, &new, None)?;
            let wanted = index.and_then(|index| feed.episodes.get(index));
            let kept = tx.episodes().by_podcast(id)?;
            let episode = wanted.and_then(|item| find_item(&kept, item));
            Ok((id, episode))
        })
    }

    /// The episode that a feed has as `item`.
    pub fn episode_like(
        &self,
        podcast: PodcastId,
        item: &FeedEpisode,
    ) -> Result<Option<EpisodeId>> {
        Ok(find_item(&self.db.episodes().by_podcast(podcast)?, item))
    }

    /// Takes in a podcast from another app, with its episodes and their notes.
    /// Of what is here already, only the progress changes, where theirs is the latest.
    /// Gives the id each episode has here.
    pub fn take_in(
        &self,
        podcast: Podcast,
        episodes: Vec<(Episode, String)>,
    ) -> Result<Vec<EpisodeId>> {
        self.db.write(|tx| {
            let podcast = match tx.podcasts().by_key(podcast.key.clone())? {
                Some(old) => old.id,
                None => tx.podcasts().create(|id| Podcast { id, ..podcast })?.id,
            };
            let (mut by_guid, mut by_audio) = (HashMap::new(), HashMap::new());
            for episode in tx.episodes().by_podcast(podcast)? {
                by_audio.extend(episode.audio.iter().map(|a| (a.url.clone(), episode.id)));
                by_guid.insert(episode.guid, episode.id);
            }
            let mut ids = vec![];
            for (theirs, notes) in episodes {
                let mut audio = theirs.audio.iter();
                let known = (by_guid.get(&theirs.guid))
                    .or_else(|| audio.find_map(|audio| by_audio.get(&audio.url)));
                if let Some(id) = known.copied() {
                    if let Some(ours) = tx.episodes().get(id)? {
                        tx.episodes().update(&merge_progress(ours, &theirs))?;
                    }
                    ids.push(id);
                    continue;
                }
                let new = tx.episodes().create(|id| Episode {
                    id,
                    podcast,
                    ..theirs
                })?;
                tx.notes().create(|id| Note {
                    id,
                    episode: new.id,
                    format: NotesFormat::Html,
                    text: notes,
                })?;
                by_audio.extend(new.audio.into_iter().map(|a| (a.url, new.id)));
                by_guid.insert(new.guid, new.id);
                ids.push(new.id);
            }
            Ok(ids)
        })
    }

    /// Puts episodes last in the queue, but for those in it already.
    pub fn extend_queue(&self, ids: Vec<EpisodeId>) -> Result<()> {
        self.state.change(|s| {
            for id in ids {
                if !s.queue.contains(&id) {
                    s.queue.push(id);
                }
            }
        })
    }

    /// Takes in a feed fetched again and gives the titles of the new episodes.
    pub fn update_podcast(
        &self,
        id: PodcastId,
        feed: &Feed,
        synced: Synced,
    ) -> Result<Vec<String>> {
        let Some((key, arrivals, merged, gone)) = self.db.write(|tx| {
            let Some(podcast) = tx.podcasts().get(id)? else {
                return anyhow::Ok(None);
            };
            let is_folder = podcast.source.is_folder();
            let key = podcast.key.clone();
            let arrivals = if podcast.archived {
                Arrivals::Nowhere
            } else {
                podcast.arrivals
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
                synced: synced,
                ..podcast
            })?;
            let merged = merge_episodes(tx, id, feed, Some((arrivals, since)))?;
            let mut gone = vec![];
            if is_folder || !feed.deleted.is_empty() {
                let here: HashSet<_> = feed.episodes.iter().map(|e| e.guid.as_str()).collect();
                for episode in tx.episodes().by_podcast(id)? {
                    let deleted = (episode.event_id.as_ref())
                        .is_some_and(|event| feed.deleted.contains(event));
                    let goes = if is_folder {
                        !here.contains(episode.guid.as_str())
                    } else {
                        deleted && !self.is_wanted(&episode)
                    };
                    if goes {
                        tx.episodes().delete(episode.id)?;
                        gone.push(episode.id);
                    }
                }
            }
            Ok(Some((key, arrivals, merged, gone)))
        })?
        else {
            return Ok(vec![]);
        };
        self.forget(&gone)?;
        for (episode, guid) in &merged.renamed {
            self.downloads.rename(*episode, &name_of(&key, guid))?;
        }
        let mut added = merged.added;
        if arrivals == Arrivals::Queue {
            added.reverse();
            added.sort_by_key(|e| e.published);
            let ids: Vec<_> = added.iter().map(|e| e.id).collect();
            self.state.change(|s| s.queue.extend(ids))?;
        }
        Ok(added.into_iter().map(|e| e.title).collect())
    }

    /// Whether the user did something with an episode that is worth keeping it for.
    fn is_wanted(&self, episode: &Episode) -> bool {
        episode.played
            || episode.listened_at > 0
            || episode.favorite
            || self.state.read(|s| s.queue.contains(&episode.id))
            || self.downloads.get(episode.id).is_some()
    }

    fn view(&self, episodes: Vec<Episode>) -> Result<Vec<EpisodeView>> {
        let hidden = self.db.hidden().all()?.into_iter();
        let hidden: HashSet<_> = hidden.map(|row| row.episode).collect();
        let queued: HashSet<_> = self.state.read(|s| s.queue.iter().copied().collect());
        let mut podcasts = HashMap::new();
        for episode in &episodes {
            if !podcasts.contains_key(&episode.podcast) {
                podcasts.insert(episode.podcast, self.podcast(episode.podcast)?);
            }
        }
        let views = episodes.into_iter().filter_map(|episode| {
            let podcast = podcasts.get(&episode.podcast)?.as_ref()?;
            Some(EpisodeView {
                podcast: podcast.title.clone(),
                cover: podcast.image.clone(),
                duration_ms: episode.real_duration_ms.or(episode.duration_ms),
                queued: queued.contains(&episode.id),
                hidden: hidden.contains(&episode.id),
                download: self.downloads.get(episode.id),
                episode,
            })
        });
        Ok(views.collect())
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
        let podcasts = self.db.podcasts().all()?.into_iter();
        let active: HashSet<_> = podcasts.filter(|p| !p.archived).map(|p| p.id).collect();
        let mut episodes = self.db.episodes().all()?;
        episodes.retain(|episode| active.contains(&episode.podcast));
        self.view(episodes)
    }

    pub fn inbox(&self) -> Result<Vec<EpisodeView>> {
        self.view(newest_first(self.db.episodes().by_seen(false)?))
    }

    pub fn queue(&self) -> Result<Vec<EpisodeView>> {
        self.view_ids(self.queue_ids())
    }

    pub fn history(&self) -> Result<Vec<EpisodeView>> {
        let mut heard = self.db.episodes().range_by_listened_at(1..)?;
        heard.reverse();
        heard.truncate(HISTORY_LEN);
        self.view(heard)
    }

    pub fn downloads(&self) -> Result<Vec<EpisodeView>> {
        self.view_ids(self.downloads.ids())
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
        self.change_episode(id, |episode| {
            episode.seen = true;
            episode.played = played;
            episode.position_ms = 0;
        })
    }

    pub fn set_all_played(&self, ids: &[EpisodeId], played: bool) -> Result<()> {
        self.db.write(|tx| {
            for id in ids {
                if let Some(episode) = tx.episodes().get(*id)? {
                    tx.episodes().update(&Episode {
                        seen: true,
                        played,
                        position_ms: 0,
                        ..episode
                    })?;
                }
            }
            Ok(())
        })
    }

    pub fn save_progress(
        &self,
        id: EpisodeId,
        position_ms: u64,
        duration_ms: Option<u64>,
    ) -> Result<()> {
        self.change_episode(id, |episode| {
            episode.position_ms = position_ms;
            episode.real_duration_ms = duration_ms.or(episode.real_duration_ms);
            episode.listened_at = now();
        })
    }

    pub fn change_episode(&self, id: EpisodeId, change: impl FnOnce(&mut Episode)) -> Result<()> {
        self.db.write(|tx| {
            if let Some(mut episode) = tx.episodes().get(id)? {
                change(&mut episode);
                tx.episodes().update(&episode)?;
            }
            Ok(())
        })
    }

    /// Counts an episode as played to its end.
    pub fn finish(&self, id: EpisodeId) -> Result<()> {
        self.change_episode(id, |episode| {
            episode.played = true;
            episode.position_ms = 0;
            episode.listened_at = now();
        })?;
        if self.settings().unqueue_played {
            self.unqueue(id)?;
        }
        Ok(())
    }

    pub fn set_hidden(&self, ids: &[EpisodeId], hidden: bool) -> Result<()> {
        self.db.write(|tx| {
            for id in ids {
                let there = tx.hidden().by_episode(*id)?;
                if hidden {
                    see(tx, *id)?;
                    if there.is_empty() && tx.episodes().get(*id)?.is_some() {
                        tx.hidden().create(|row| Hidden {
                            id: row,
                            episode: *id,
                        })?;
                    }
                } else {
                    for row in there {
                        tx.hidden().delete(row.id)?;
                    }
                }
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
            None => self.settings().delete_played,
        };
        let done = view
            .download
            .is_some_and(|d| d.state == DownloadState::Done);
        Ok(wanted
            && done
            && view.episode.played
            && !view.episode.favorite
            && !self.ads(id)?.is_unsent())
    }

    pub fn set_chapters(&self, id: EpisodeId, chapters: Vec<Chapter>) -> Result<()> {
        self.change_episode(id, |episode| episode.chapters = chapters)
    }

    /// Takes in what only looking a video up tells.
    pub fn set_found(&self, id: EpisodeId, found: &Found) -> Result<()> {
        self.db.write(|tx| {
            let Some(episode) = tx.episodes().get(id)? else {
                return Ok(());
            };
            let (chapters_url, chapters) = if found.chapters.is_empty() {
                (episode.chapters_url, episode.chapters)
            } else {
                (None, found.chapters.clone())
            };
            tx.episodes().update(&Episode {
                published: found.published.unwrap_or(episode.published),
                chapters_url,
                chapters,
                ..episode
            })?;
            if let Some(note) = tx.notes().by_episode(id)?.pop() {
                tx.notes().update(&Note {
                    format: NotesFormat::Html,
                    text: found.notes.clone(),
                    ..note
                })?;
            }
            Ok(())
        })
    }

    pub fn queue_ids(&self) -> Vec<EpisodeId> {
        self.state.read(|s| s.queue.clone())
    }

    /// What plays after the current episode, which stays in the queue until it ends.
    /// Passes over what has to be downloaded first.
    pub fn next_in_queue(&self) -> Result<Option<EpisodeId>> {
        let after = self.state.read(|s| s.queue[next_place(s)..].to_vec());
        self.first_playable(&after, |view| !view.needs_download())
    }

    /// The next after `id` in the queue that needs no network.
    pub fn next_offline(&self, id: EpisodeId) -> Result<Option<EpisodeId>> {
        let queue = self.queue_ids();
        let after = queue.iter().position(|queued| *queued == id);
        let after = after.map_or(&[][..], |at| &queue[at + 1..]);
        self.first_playable(after, |view| view.is_local() || view.is_downloaded())
    }

    fn first_playable(
        &self,
        ids: &[EpisodeId],
        fits: impl Fn(&EpisodeView) -> bool,
    ) -> Result<Option<EpisodeId>> {
        let any = self.settings().unqueue_played;
        for id in ids {
            let view = self.episode(*id)?;
            if view.is_some_and(|v| (any || !v.episode.played) && fits(&v)) {
                return Ok(Some(*id));
            }
        }
        Ok(None)
    }

    /// Puts an episode last in the queue, or right after the current one.
    pub fn enqueue(&self, id: EpisodeId, next: bool) -> Result<()> {
        self.see(id)?;
        self.state.change(|s| {
            if next && s.current == Some(id) && s.queue.contains(&id) {
                return;
            }
            s.queue.retain(|queued| *queued != id);
            let place = if next { next_place(s) } else { s.queue.len() };
            s.queue.insert(place, id);
        })
    }

    /// Puts those that are not in the queue at its end.
    pub fn enqueue_all(&self, ids: &[EpisodeId]) -> Result<()> {
        self.db
            .write(|tx| ids.iter().try_for_each(|id| see(tx, *id)))?;
        self.state.change(|s| {
            for id in ids {
                if !s.queue.contains(id) {
                    s.queue.push(*id);
                }
            }
        })
    }

    pub fn unqueue_all(&self, ids: &[EpisodeId]) -> Result<()> {
        self.state
            .change(|s| s.queue.retain(|id| !ids.contains(id)))
    }

    pub fn clear_queue(&self) -> Result<()> {
        self.state.change(|s| s.queue.clear())
    }

    pub fn unqueue(&self, id: EpisodeId) -> Result<()> {
        self.state
            .change(|s| s.queue.retain(|queued| *queued != id))
    }

    pub fn move_in_queue(&self, id: EpisodeId, to: usize) -> Result<()> {
        self.state.change(|s| {
            let Some(at) = s.queue.iter().position(|queued| *queued == id) else {
                return;
            };
            let last = s.queue.len() - 1;
            let to = to.min(last);
            s.queue.remove(at);
            s.queue.insert(to, id);
        })
    }

    pub fn download(&self, id: EpisodeId) -> Option<Download> {
        self.downloads.get(id)
    }

    pub fn pending_downloads(&self) -> Vec<EpisodeId> {
        self.downloads.pending()
    }

    pub fn start_download(&self, id: EpisodeId) -> Result<()> {
        self.see(id)?;
        self.downloads.start(id, &self.file_name(id)?, false)
    }

    /// Keeps a download for when there is Wi-Fi.
    pub fn queue_download(&self, id: EpisodeId) -> Result<()> {
        self.see(id)?;
        self.downloads.start(id, &self.file_name(id)?, true)
    }

    pub fn resume_waiting_downloads(&self) -> Vec<EpisodeId> {
        self.downloads.resume_waiting()
    }

    pub fn hold_download(&self, id: EpisodeId) -> bool {
        self.downloads.hold(id)
    }

    /// Keeps a file that is complete, with its address, and gives its size.
    pub fn finish_download(
        &self,
        id: EpisodeId,
        extension: &str,
        from: Option<String>,
    ) -> Result<u64> {
        (self.downloads).finish(id, &self.file_name(id)?, extension, from)
    }

    pub fn fail_download(&self, id: EpisodeId, reason: String) {
        self.downloads.fail(id, reason);
    }

    pub fn remove_download(&self, id: EpisodeId) -> Result<()> {
        self.downloads.remove(id)
    }

    fn file_name(&self, id: EpisodeId) -> Result<String> {
        let episode = self.db.episodes().get(id)?;
        let episode = episode.context("The episode is gone")?;
        let podcast = self.podcast(episode.podcast)?;
        let podcast = podcast.context("The podcast is gone")?;
        Ok(name_of(&podcast.key, &episode.guid))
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

/// Lets through only the episodes that are so, or only those that are not. None is for both.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filters {
    pub played: Option<bool>,
    pub started: Option<bool>,
    pub downloaded: Option<bool>,
    pub favorite: Option<bool>,
    pub hidden: Option<bool>,
}

impl Default for Filters {
    fn default() -> Self {
        Self::USUAL
    }
}

impl Filters {
    pub const NONE: Self = Self {
        played: None,
        started: None,
        downloaded: None,
        favorite: None,
        hidden: None,
    };
    pub const USUAL: Self = Self {
        hidden: Some(false),
        ..Self::NONE
    };

    fn lets(&self, view: &EpisodeView) -> bool {
        let episode = &view.episode;
        let is_done = |d: &Download| d.state == DownloadState::Done;
        [
            (self.played, episode.played),
            (self.started, !episode.played && episode.position_ms > 0),
            (self.downloaded, view.download.as_ref().is_some_and(is_done)),
            (self.favorite, episode.favorite),
            (self.hidden, view.hidden),
        ]
        .into_iter()
        .all(|(wanted, is)| wanted.is_none_or(|wanted| wanted == is))
    }
}

/// The episodes that `query` and `filters` let through, sorted unless they are to stay as they are.
pub fn arrange(
    mut episodes: Vec<EpisodeView>,
    query: &str,
    filters: Filters,
    sort: impl Into<Option<Sort>>,
) -> Vec<EpisodeView> {
    let query = query.trim().to_lowercase();
    episodes.retain(|view| {
        filters.lets(view)
            && (query.is_empty()
                || view.episode.title.to_lowercase().contains(&query)
                || view.podcast.to_lowercase().contains(&query))
    });
    let Some(sort) = sort.into() else {
        return episodes;
    };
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

fn next_place(state: &crate::state::State) -> usize {
    let current = (state.queue.iter()).position(|id| Some(*id) == state.current);
    current.map_or(0, |at| at + 1)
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

fn merge_progress(ours: Episode, theirs: &Episode) -> Episode {
    let mut merged = Episode {
        seen: ours.seen || theirs.seen,
        favorite: ours.favorite || theirs.favorite,
        played: ours.played || theirs.played,
        ..ours
    };
    if theirs.listened_at > merged.listened_at {
        merged.listened_at = theirs.listened_at;
        merged.position_ms = theirs.position_ms;
        merged.real_duration_ms = theirs.real_duration_ms;
    }
    merged
}

fn change_podcast(tx: &WriteTx, id: PodcastId, change: impl FnOnce(&mut Podcast)) -> Result<()> {
    if let Some(mut podcast) = tx.podcasts().get(id)? {
        change(&mut podcast);
        tx.podcasts().update(&podcast)?;
    }
    Ok(())
}

struct Merged {
    /// The news.
    added: Vec<Episode>,
    /// The new guids of episodes that had another.
    renamed: Vec<(EpisodeId, String)>,
}

/// New episodes are news with `arrivals`, unless they are from well before the podcast was added.
fn merge_episodes(
    tx: &WriteTx,
    podcast: PodcastId,
    feed: &Feed,
    arrivals: Option<(Arrivals, u64)>,
) -> Result<Merged> {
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
    let (mut added, mut renamed) = (vec![], vec![]);
    for item in &feed.episodes {
        if !done.insert(item.guid.as_str()) {
            continue;
        }
        let old = by_guid.remove(&item.guid).or_else(|| {
            let old = item.audio.iter().find_map(|a| by_audio.get(&a.url))?;
            (!in_feed.contains(old.guid.as_str())).then_some(*old)
        });
        let old = old.filter(|old| taken.insert(old.id));
        let id = match old {
            Some(old) => {
                let mut new = from_feed(item, old.clone());
                if item.is_outline {
                    if old.published > 0 {
                        new.published = old.published;
                    }
                } else {
                    set_feed_chapters(&mut new, item.chapters.as_ref());
                }
                if new.guid != old.guid {
                    renamed.push((old.id, new.guid.clone()));
                }
                if new != *old {
                    tx.episodes().update(&new)?;
                }
                old.id
            }
            None => {
                let news = is_news(item.published);
                let new = tx.episodes().create(|id| {
                    let mut new = as_episode(item, id, podcast);
                    new.seen = !news || arrivals != Some(Arrivals::Inbox);
                    new
                })?;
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
    Ok(Merged { added, renamed })
}

fn find_item(episodes: &[Episode], item: &FeedEpisode) -> Option<EpisodeId> {
    let same_guid = episodes.iter().find(|e| e.guid == item.guid);
    let same_audio =
        |e: &&Episode| (e.audio.iter()).any(|a| item.audio.iter().any(|b| a.url == b.url));
    let found = same_guid.or_else(|| episodes.iter().find(same_audio));
    found.map(|e| e.id)
}

fn without_known(items: &[FeedEpisode], known: &[Episode]) -> Vec<FeedEpisode> {
    let guids: HashSet<_> = known.iter().map(|e| e.guid.as_str()).collect();
    let audio = known.iter().flat_map(|e| &e.audio);
    let audio: HashSet<_> = audio.map(|a| a.url.as_str()).collect();
    let is_new = |item: &&FeedEpisode| {
        !guids.contains(item.guid.as_str())
            && !item.audio.iter().any(|a| audio.contains(a.url.as_str()))
    };
    items.iter().filter(is_new).cloned().collect()
}

pub fn blank_podcast(source: Source) -> Podcast {
    Podcast {
        id: PodcastId(0),
        key: source.key(),
        source,
        title: String::new(),
        author: None,
        description: String::new(),
        website: None,
        image: None,
        speed: None,
        boost_db: 0,
        arrivals: Arrivals::Inbox,
        delete_played: None,
        sort: Sort::Newest,
        favorite: false,
        archived: false,
        updates: true,
        added_at: now(),
        checked_at: now(),
        error: None,
        synced: Synced::Never,
    }
}

pub fn blank_episode(id: EpisodeId, podcast: PodcastId) -> Episode {
    Episode {
        id,
        podcast,
        guid: String::new(),
        title: String::new(),
        audio: vec![],
        image: None,
        link: None,
        duration_ms: None,
        published: 0,
        event_id: None,
        chapters_url: None,
        chapters: vec![],
        seen: false,
        favorite: false,
        played: false,
        position_ms: 0,
        real_duration_ms: None,
        listened_at: 0,
    }
}

pub fn as_episode(item: &FeedEpisode, id: EpisodeId, podcast: PodcastId) -> Episode {
    let mut episode = from_feed(item, blank_episode(id, podcast));
    set_feed_chapters(&mut episode, item.chapters.as_ref());
    episode
}

/// The episode with what the feed says of it, and what is the user's as it was.
fn from_feed(item: &FeedEpisode, episode: Episode) -> Episode {
    Episode {
        guid: item.guid.clone(),
        title: item.title.clone(),
        audio: item.audio.clone(),
        image: item.image.clone(),
        link: item.link.clone(),
        duration_ms: item.duration_ms,
        published: item.published,
        event_id: item.event_id.clone(),
        ..episode
    }
}

fn set_feed_chapters(episode: &mut Episode, chapters: Option<&FeedChapters>) {
    let (url, chapters) = match chapters {
        Some(FeedChapters::At(url)) if episode.chapters_url.as_ref() == Some(url) => return,
        Some(FeedChapters::At(url)) => (Some(url.clone()), vec![]),
        Some(FeedChapters::Here(chapters)) => (None, chapters.clone()),
        // They can be from elsewhere.
        None if episode.chapters_url.is_none() => return,
        None => (None, vec![]),
    };
    episode.chapters_url = url;
    episode.chapters = chapters;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn library() -> Library {
        Library {
            db: Db::in_memory().unwrap(),
            state: StateFile::default(),
            downloads: Downloads::nowhere(),
        }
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
                    event_id: None,
                    is_outline: false,
                })
                .collect(),
            source: None,
            deleted: HashSet::new(),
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
            .add_podcast(source(), &feed(guids), Synced::default())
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
                .update_podcast(podcast, &feed(guids), Synced::default())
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
                .add_podcast(source(), &feed(&[]), Synced::default())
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
            .update_podcast(podcast, &moved, Synced::default())
            .unwrap();
        assert!(added.is_empty());
        let episode = library.episode(ids[0]).unwrap().unwrap();
        assert_eq!(episode.episode.guid, "moved");
        assert_eq!(episode.episode.position_ms, 5_000);
    }

    #[test]
    fn queue_keeps_its_order() {
        let library = library();
        let (_, ids) = subscribe(&library, &["a", "b", "c"]);
        library.enqueue(ids[0], false).unwrap();
        library.enqueue(ids[1], false).unwrap();
        library.enqueue(ids[2], true).unwrap();
        assert_eq!(guids(library.queue().unwrap()), ["c", "a", "b"]);
        library.move_in_queue(ids[2], 0).unwrap();
        library.move_in_queue(ids[2], 1).unwrap();
        assert_eq!(guids(library.queue().unwrap()), ["a", "c", "b"]);
        library.move_in_queue(ids[1], 1).unwrap();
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
        assert_eq!(history[0].episode.position_ms, 5_000);
        assert_eq!(history[0].duration_ms, Some(61_000));
        assert!(!history[0].episode.played);
        library.finish(ids[0]).unwrap();
        let episode = library.episode(ids[0]).unwrap().unwrap();
        assert!(episode.episode.played);
        assert_eq!(episode.episode.position_ms, 0);
    }

    #[test]
    fn archives_and_restores() {
        let library = library();
        let (podcast, ids) = subscribe(&library, &["a"]);
        let update = |guids: &[&str]| {
            library
                .update_podcast(podcast, &feed(guids), Synced::default())
                .unwrap()
        };
        library.change_podcast(podcast, |p| p.added_at = 0).unwrap();
        update(&["a", "b"]);
        assert_eq!(library.inbox().unwrap().len(), 1);
        library.save_progress(ids[0], 5_000, None).unwrap();

        library.archive(podcast).unwrap();
        library.archive(podcast).unwrap();
        assert!(library.podcasts().unwrap()[0].podcast.archived);
        assert!(library.inbox().unwrap().is_empty());
        assert!(library.all_episodes().unwrap().is_empty());
        assert_eq!(library.episodes_of(podcast).unwrap().len(), 2);
        assert_eq!(library.history().unwrap().len(), 1);
        update(&["a", "b", "c"]);
        assert!(library.inbox().unwrap().is_empty());

        library.restore(podcast).unwrap();
        assert!(!library.podcast(podcast).unwrap().unwrap().archived);
        assert_eq!(library.all_episodes().unwrap().len(), 3);
        update(&["a", "b", "c", "d"]);
        assert!(library.inbox().unwrap().is_empty());
    }

    #[test]
    fn speed_presets() {
        let library = library();
        assert_eq!(library.settings().speed_presets, [100, 125, 150, 200]);
        library.add_speed_preset(110).unwrap();
        library.add_speed_preset(110).unwrap();
        assert_eq!(library.settings().speed_presets, [100, 110, 125, 150, 200]);
        for speed in library.settings().speed_presets {
            library.remove_speed_preset(speed).unwrap();
        }
        assert_eq!(library.settings().speed_presets, [200]);

        let (podcast, _) = subscribe(&library, &["a"]);
        library.change_speed(podcast, 125).unwrap();
        assert_eq!(library.settings().speed, 125);
        library.set_podcast_speed(podcast, Some(80)).unwrap();
        library.change_speed(podcast, 200).unwrap();
        assert_eq!(library.speed_of(podcast).unwrap(), 200);
        assert_eq!(library.settings().speed, 125);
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
        library.save_progress(ids[0], 1, None).unwrap();
        library.set_current(Some(ids[0])).unwrap();
        library.remove_podcast(podcast).unwrap();
        assert!(library.queue().unwrap().is_empty());
        assert!(library.history().unwrap().is_empty());
        assert_eq!(library.current(), None);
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
                .update_podcast(podcast, &feed(&guids_so_far), Synced::default())
                .unwrap()
        };
        assert_eq!(arrive(&["b", "c"], Arrivals::Queue).len(), 2);
        assert_eq!(arrive(&["d"], Arrivals::Nowhere), ["Episode d"]);
        assert!(library.inbox().unwrap().is_empty());
        assert_eq!(guids(library.queue().unwrap()), ["b", "c"]);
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
            .add_podcast(source(), &outline, Synced::default())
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
            .update_podcast(podcast, &outline, Synced::default())
            .unwrap();
        let episode = library.episode(id).unwrap().unwrap().episode;
        assert_eq!((episode.published, &*episode.title), (512, "New title"));
        assert_eq!(library.note(id).unwrap().unwrap().text, "All of them");
        assert_eq!(
            library.episode(id).unwrap().unwrap().episode.chapters.len(),
            1
        );
    }

    #[test]
    fn moves_to_the_ends_of_the_queue() {
        let library = library();
        let (_, ids) = subscribe(&library, &["a", "b", "c"]);
        for id in &ids {
            library.enqueue(*id, false).unwrap();
        }
        library.move_in_queue(ids[2], 0).unwrap();
        library.move_in_queue(ids[0], usize::MAX).unwrap();
        library.move_in_queue(ids[0], 9).unwrap();
        assert_eq!(guids(library.queue().unwrap()), ["c", "b", "a"]);
    }

    #[test]
    fn finds_and_sorts_episodes() {
        let library = library();
        let (_, ids) = subscribe(&library, &["a", "b", "c"]);
        library
            .change_episode(ids[1], |e| e.favorite = true)
            .unwrap();
        library.finish(ids[0]).unwrap();
        library.save_progress(ids[2], 5, Some(9_000)).unwrap();
        let all = Filters::default();
        let unplayed = Filters {
            played: Some(false),
            ..all
        };
        let started = Filters {
            started: Some(true),
            ..all
        };
        let favorites = Filters {
            favorite: Some(true),
            ..all
        };
        let find = |query, filter, sort| {
            guids(arrange(
                library.all_episodes().unwrap(),
                query,
                filter,
                sort,
            ))
        };
        assert_eq!(find("", all, Sort::Newest), ["c", "b", "a"]);
        assert_eq!(find("", unplayed, Sort::Oldest), ["b", "c"]);
        assert_eq!(find("", started, Sort::Newest), ["c"]);
        assert_eq!(find("", favorites, Sort::Newest), ["b"]);
        assert_eq!(find("", all, Sort::Shortest)[0], "c");
        assert_eq!(find(" EPISODE B", all, Sort::Newest), ["b"]);
        assert_eq!(find("show", all, Sort::Newest).len(), 3);
        library.set_hidden(&ids[..2], true).unwrap();
        library.set_hidden(&ids[..1], true).unwrap();
        assert_eq!(find("", all, Sort::Newest), ["c"]);
        let hidden = |hidden| Filters { hidden, ..all };
        assert_eq!(find("", hidden(Some(true)), Sort::Newest), ["b", "a"]);
        assert_eq!(find("", hidden(None), Sort::Newest).len(), 3);
        library.set_hidden(&ids, false).unwrap();
        assert_eq!(find("", all, Sort::Newest).len(), 3);
        library
            .change_episode(ids[1], |e| e.favorite = false)
            .unwrap();
        assert!(find("", favorites, Sort::Newest).is_empty());
    }

    #[test]
    fn finds_downloads_by_their_files() {
        let dir = std::env::temp_dir().join(format!("audiphony-library-{}", std::process::id()));
        let audio = dir.join("audio");
        std::fs::create_dir_all(&dir).unwrap();
        let library = Library::open(&dir).unwrap();
        let (podcast, ids) = subscribe(&library, &["a", "b", "c"]);
        let state = |library: &Library, i: usize| library.download(ids[i]).map(|d| d.state);
        for id in &ids[..2] {
            library.start_download(*id).unwrap();
        }
        let part = library.download(ids[0]).unwrap().file;
        std::fs::write(&part, "sound").unwrap();
        assert_eq!(library.finish_download(ids[0], "mp3", None).unwrap(), 5);
        library.fail_download(ids[1], "x".into());
        assert!(library.finish_download(ids[2], "mp3", None).is_err());
        library.enqueue(ids[2], false).unwrap();
        library.set_current(Some(ids[1])).unwrap();
        std::fs::write(audio.join("stranger.mp3"), "sound").unwrap();
        drop(library);

        let library = Library::open(&dir).unwrap();
        assert_eq!(state(&library, 0), Some(DownloadState::Done));
        assert_eq!(state(&library, 1), Some(DownloadState::Pending));
        assert_eq!(state(&library, 2), None);
        assert!(!library.hold_download(ids[1]));
        library.queue_download(ids[2]).unwrap();
        assert_eq!(library.pending_downloads(), [ids[1]]);
        assert_eq!(library.queue_ids(), [ids[2]]);
        let mut moved = feed(&["a", "b", "c"]);
        moved.episodes[0].guid = "moved".into();
        moved.episodes[2].guid = "moved too".into();
        library
            .update_podcast(podcast, &moved, Synced::default())
            .unwrap();
        drop(library);

        let library = Library::open(&dir).unwrap();
        assert_eq!(state(&library, 2), Some(DownloadState::Waiting));
        assert_eq!(library.resume_waiting_downloads(), [ids[2]]);
        assert!(library.hold_download(ids[2]));
        assert_eq!(state(&library, 2), Some(DownloadState::Waiting));
        let file = library.download(ids[0]).unwrap().file;
        assert_eq!(std::fs::read(&file).unwrap(), b"sound");
        library.finish(ids[0]).unwrap();
        let disposable = || library.is_disposable(ids[0]).unwrap();
        assert!(!disposable());
        library.change_settings(|s| s.delete_played = true).unwrap();
        assert!(disposable());
        let favorite = |on| library.change_episode(ids[0], |e| e.favorite = on).unwrap();
        favorite(true);
        assert!(!disposable());
        favorite(false);
        library
            .change_podcast(podcast, |p| p.delete_played = Some(false))
            .unwrap();
        assert!(!disposable());

        library.remove_podcast(podcast).unwrap();
        assert!(library.downloads().unwrap().is_empty());
        assert!(library.queue_ids().is_empty() && library.current().is_none());
        assert_eq!(std::fs::read_dir(&audio).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleted_events_go_unless_wanted() {
        let library = library();
        let mut with_events = feed(&["a", "b", "c"]);
        for episode in &mut with_events.episodes {
            episode.event_id = Some(format!("event {}", episode.guid));
        }
        let podcast = library
            .add_podcast(source(), &with_events, Synced::default())
            .unwrap();
        let ids = library.episodes_of(podcast).unwrap();
        library.save_progress(ids[0].episode.id, 5, None).unwrap();
        let mut later = feed(&[]);
        later.deleted = ["event b", "event c"].map(String::from).into();
        library
            .update_podcast(podcast, &later, Synced::default())
            .unwrap();
        assert_eq!(guids(library.episodes_of(podcast).unwrap()), ["c", "a"]);
    }

    #[test]
    fn favorite_podcasts_come_first() {
        let library = library();
        subscribe(&library, &["a"]);
        let mut last = feed(&["b"]);
        last.title = "Zebra".into();
        let source = Source::Rss {
            url: "https://z.com".into(),
        };
        let id = library
            .add_podcast(source, &last, Synced::default())
            .unwrap();
        let first = || library.podcasts().unwrap()[0].podcast.id;
        assert_ne!(first(), id);
        library.change_podcast(id, |p| p.favorite = true).unwrap();
        assert_eq!(first(), id);
        library
            .update_podcast(id, &last, Synced::default())
            .unwrap();
        assert_eq!(first(), id);
    }

    #[test]
    fn keeps_fetched_chapters() {
        let library = library();
        let mut feed = feed(&["a"]);
        feed.episodes[0].chapters = Some(FeedChapters::At("https://a.com/c.json".into()));
        let podcast = library
            .add_podcast(source(), &feed, Synced::default())
            .unwrap();
        let id = library.episodes_of(podcast).unwrap()[0].episode.id;
        let episode = || library.episode(id).unwrap().unwrap().episode;
        let chapters = vec![Chapter {
            start_ms: 0,
            title: "Intro".into(),
        }];
        library.set_chapters(id, chapters.clone()).unwrap();
        let update = |feed: &Feed| {
            library
                .update_podcast(podcast, feed, Synced::default())
                .unwrap()
        };
        update(&feed);
        assert_eq!(episode().chapters, chapters);
        feed.episodes[0].chapters = None;
        update(&feed);
        assert!(episode().chapters.is_empty() && episode().chapters_url.is_none());
    }

    #[test]
    fn late_finds_are_not_news() {
        let library = library();
        let source = Source::Nostr {
            pubkey: "ab".into(),
            relays: vec![],
        };
        let id = library
            .add_podcast(source, &feed(&["a"]), Synced::default())
            .unwrap();
        let mut later = feed(&["old", "new"]);
        later.episodes[0].published = now() - 2 * DAY;
        later.episodes[1].published = now();
        let new = library
            .update_podcast(id, &later, Synced::default())
            .unwrap();
        assert_eq!(new, [later.episodes[1].title.clone()]);
        assert_eq!(library.inbox().unwrap().len(), 1);
        assert_eq!(library.episodes_of(id).unwrap().len(), 3);
    }
}
