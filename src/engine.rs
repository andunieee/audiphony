use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Result, bail};
use reqwest::{StatusCode, header};
use tokio::{
    fs,
    io::AsyncWriteExt,
    runtime::Runtime,
    sync::{Semaphore, broadcast, watch},
    task::{AbortHandle, JoinSet},
    time::Instant,
};

use crate::{
    USER_AGENT, antennapod,
    downloads::tag_of,
    feed::{
        Fetched, Net, Validators, folder, opml, parse_chapters,
        search::{self, Found},
    },
    library::{Library, now},
    player::{Command, Player, Surroundings},
    store::*,
};

const COVER_SIZE: u32 = 512;
const MAX_COVER_BYTES: usize = 32 * 1024 * 1024;
const DOWNLOADS_AT_ONCE: usize = 3;
const REFRESHES_AT_ONCE: usize = 6;
const STALE_SECS: u64 = 60 * 60;
const CHECK_EVERY: Duration = Duration::from_secs(5 * 60);
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

const TRIES: u32 = 5;
const PIECE: u64 = if cfg!(test) { 100_000 } else { 10 << 20 };
const RETRY_AFTER: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 2 });

/// What to tell the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    pub is_error: bool,
}

/// Bytes had so far, and expected.
pub type Progress = HashMap<EpisodeId, (u64, Option<u64>)>;

/// The podcasts, their downloads and the player, behind the screens.
#[derive(Clone)]
pub struct Engine(Arc<Inner>);

struct Inner {
    rt: &'static Runtime,
    library: Arc<Library>,
    net: Net,
    covers: PathBuf,
    /// Covers of search results, dropped at the next start.
    previews: PathBuf,
    player: Player,
    changes: watch::Sender<u64>,
    progress: watch::Sender<Progress>,
    refreshing: watch::Sender<bool>,
    notices: broadcast::Sender<Notice>,
    /// New episodes the user was not notified of.
    news: Mutex<Vec<String>>,
    chapters_asked: Mutex<HashSet<EpisodeId>>,
    downloads: Mutex<HashMap<EpisodeId, AbortHandle>>,
    slots: Arc<Semaphore>,
}

impl PartialEq for Engine {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Engine {
    pub fn start(dir: &Path) -> Result<Self> {
        Self::with(dir, Net::new(http_client()?))
    }

    fn with(dir: &Path, net: Net) -> Result<Self> {
        let covers = dir.join("covers");
        std::fs::create_dir_all(&covers)?;
        let previews = dir.join("previews");
        let _ = std::fs::remove_dir_all(&previews);
        std::fs::create_dir_all(&previews)?;
        let library = Arc::new(Library::open(dir)?);
        let changes = watch::Sender::new(0);
        let rt: &Runtime = Box::leak(Box::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?,
        ));
        let player = Player::start(Surroundings {
            library: library.clone(),
            cover: Box::new({
                let covers = covers.clone();
                move |url| existing_cover(&covers, url)
            }),
            changed: Box::new({
                let changes = changes.clone();
                move || changes.send_modify(|n| *n += 1)
            }),
            played: Box::new({
                let library = library.clone();
                move |id| drop_played(&library, id)
            }),
            look_up: Box::new({
                let (net, library, changes) = (net.clone(), library.clone(), changes.clone());
                move |id, page, tell| {
                    let (net, library, changes) = (net.clone(), library.clone(), changes.clone());
                    rt.spawn(async move {
                        let found = look_up(&net, &library, id, &page).await;
                        changes.send_modify(|n| *n += 1);
                        tell(found.map_err(|e| format!("{e:#}")));
                    });
                }
            }),
        });
        let engine = Self(Arc::new(Inner {
            rt,
            library,
            net,
            covers,
            previews,
            player,
            changes,
            progress: watch::Sender::default(),
            refreshing: watch::Sender::new(false),
            notices: broadcast::Sender::new(16),
            news: Mutex::default(),
            chapters_asked: Mutex::default(),
            downloads: Mutex::default(),
            slots: Arc::new(Semaphore::new(DOWNLOADS_AT_ONCE)),
        }));
        for id in engine.library().pending_downloads() {
            engine.spawn_download(id);
        }
        Ok(engine)
    }

    /// Checks the podcasts now and then, for as long as the app runs.
    pub fn keep_fresh(&self) {
        let engine = self.clone();
        self.0.rt.spawn(async move {
            loop {
                engine
                    .refresh_where(|age, rest| age >= rest.max(STALE_SECS))
                    .await;
                engine.fetch_covers().await;
                tokio::time::sleep(CHECK_EVERY).await;
            }
        });
    }

    pub fn shutdown(&self) {
        self.0.player.shutdown();
    }

    pub fn library(&self) -> &Library {
        &self.0.library
    }

    pub fn player(&self) -> &Player {
        &self.0.player
    }

    pub fn changes(&self) -> watch::Receiver<u64> {
        self.0.changes.subscribe()
    }

    pub fn progress(&self) -> watch::Receiver<Progress> {
        self.0.progress.subscribe()
    }

    pub fn refreshing(&self) -> watch::Receiver<bool> {
        self.0.refreshing.subscribe()
    }

    pub fn notices(&self) -> broadcast::Receiver<Notice> {
        self.0.notices.subscribe()
    }

    fn changed(&self) {
        self.0.changes.send_modify(|n| *n += 1);
    }

    pub fn notice(&self, text: impl Into<String>, is_error: bool) {
        let text = text.into();
        let _ = self.0.notices.send(Notice { text, is_error });
    }

    /// Changes the library, telling the user if it fails.
    pub fn change(&self, change: impl FnOnce(&Library) -> Result<()>) {
        if let Err(e) = change(self.library()) {
            log::error!("{e:#}");
            self.notice(format!("{e:#}"), true);
        }
        self.0.player.send(Command::Reload);
        self.changed();
    }

    fn log(&self, kind: LogKind, title: String, detail: String, ok: bool) {
        if let Err(e) = self.library().add_log(kind, title, detail, ok) {
            log::error!("could not write to the log: {e:#}");
        }
    }

    pub fn set_played(&self, id: EpisodeId, played: bool) {
        self.change(|library| {
            library.set_played(id, played)?;
            drop_played(library, id);
            Ok(())
        });
    }

    pub async fn subscribe(&self, input: String) -> Result<PodcastId> {
        self.subscribe_to(Source::parse(&input)?).await
    }

    pub async fn subscribe_to(&self, source: Source) -> Result<PodcastId> {
        let engine = self.clone();
        let task = self.0.rt.spawn(async move {
            let (id, _) = engine.add(source).await?;
            let covers = engine.clone();
            tokio::spawn(async move { covers.fetch_covers().await });
            Ok(id)
        });
        task.await?
    }

    /// The podcast of a source if it is there, back from the archive, and whether it was archived.
    async fn known(&self, source: &Source) -> Result<Option<(PodcastId, bool)>> {
        let Some(podcast) = self.library().podcast_with_key(&source.key())? else {
            return Ok(None);
        };
        let (id, archived) = (podcast.id, podcast.archived);
        if archived {
            self.library().restore(id)?;
        }
        // Choosing a folder again is what gives access to it.
        if archived || source.is_folder() {
            self.check_again(id).await;
        }
        Ok(Some((id, archived)))
    }

    /// Gives the podcast of a source, and whether it was not there before.
    async fn add(&self, source: Source) -> Result<(PodcastId, bool)> {
        if let Some(known) = self.known(&source).await? {
            return Ok(known);
        }
        let fetched = source.fetch(&self.0.net, &Validators::default()).await?;
        let Fetched::Feed(feed, validators) = fetched else {
            bail!("The server sent no feed");
        };
        let source = feed.source.clone().unwrap_or(source);
        if let Some(known) = self.known(&source).await? {
            return Ok(known);
        }
        let id = self.library().add_podcast(source, &feed, validators)?;
        self.changed();
        Ok((id, true))
    }

    /// Subscribes to what an OPML file lists.
    pub fn import(&self, file: &str) {
        let feeds = match opml::read(file) {
            Ok(feeds) => feeds,
            Err(e) => return self.notice(format!("{e:#}"), true),
        };
        if feeds.is_empty() {
            return self.notice("There are no podcasts in that file", true);
        }
        self.notice(format!("Importing {}…", podcasts(feeds.len())), false);
        let engine = self.clone();
        self.0.rt.spawn(async move {
            let slots = Arc::new(Semaphore::new(REFRESHES_AT_ONCE));
            let mut tasks = JoinSet::new();
            for url in feeds {
                let (engine, slots) = (engine.clone(), slots.clone());
                tasks.spawn(async move {
                    let _slot = slots.acquire_owned().await;
                    let result = match Source::parse(&url) {
                        Ok(source) => engine.add(source).await,
                        Err(e) => Err(e),
                    };
                    if let Err(e) = &result {
                        engine.log(LogKind::Feed, url, format!("{e:#}"), false);
                    }
                    result.map(|(_, new)| new).ok()
                });
            }
            let (mut added, mut failed) = (0, 0);
            while let Some(result) = tasks.join_next().await {
                match result.ok().flatten() {
                    Some(true) => added += 1,
                    Some(false) => {}
                    None => failed += 1,
                }
            }
            let mut text = format!("Imported {}", podcasts(added));
            if failed > 0 {
                text += &format!(", {failed} failed: see the log in Downloads");
            }
            engine.notice(text, failed > 0);
            engine.changed();
            engine.fetch_covers().await;
        });
    }

    /// Takes in a database that AntennaPod exported, and deletes it if it is only a copy.
    pub fn import_antennapod(&self, backup: PathBuf, is_copy: bool) {
        self.notice("Importing from AntennaPod…", false);
        let engine = self.clone();
        self.0.rt.spawn(async move {
            let (importer, file) = (engine.clone(), backup.clone());
            let import = move || antennapod::import(&file, importer.library());
            let result = tokio::task::spawn_blocking(import).await;
            if is_copy {
                let _ = fs::remove_file(&backup).await;
            }
            engine.changed();
            match result.map_err(Into::into).flatten() {
                Ok(report) => {
                    for (title, reason) in &report.left_out {
                        engine.log(LogKind::Feed, title.clone(), reason.clone(), false);
                    }
                    let mut text = format!("Imported {report}");
                    if !report.left_out.is_empty() {
                        text += ". Some was left out: see the log in Downloads";
                    }
                    engine.notice(text, false);
                    engine.fetch_covers().await;
                }
                Err(e) => engine.notice(format!("{e:#}"), true),
            }
        });
    }

    /// The subscriptions as an OPML file.
    pub fn export(&self) -> Result<String> {
        let podcasts = self.library().podcasts()?;
        let feeds: Vec<_> = (podcasts.iter())
            .filter(|view| !view.podcast.archived && !view.podcast.source.is_folder())
            .map(|view| (view.podcast.title.as_str(), view.podcast.source.address()))
            .collect();
        Ok(opml::write(
            feeds.iter().map(|(title, url)| (*title, url.as_str())),
        ))
    }

    /// Looks for podcasts in public directories.
    pub async fn search(&self, words: String) -> Result<Vec<Found>> {
        let engine = self.clone();
        let task = self.0.rt.spawn(async move {
            let found = search::search(&engine.0.net, &words).await?;
            let images: Vec<_> = found.iter().filter_map(|f| f.image.clone()).collect();
            let previews = engine.clone();
            tokio::spawn(async move { previews.fetch_previews(images).await });
            Ok(found)
        });
        task.await?
    }

    async fn fetch_previews(&self, urls: Vec<String>) {
        let slots = Arc::new(Semaphore::new(REFRESHES_AT_ONCE));
        let mut tasks = JoinSet::new();
        for url in urls {
            if self.cover(Some(&url)).is_some() {
                continue;
            }
            let (engine, slots) = (self.clone(), slots.clone());
            tasks.spawn(async move {
                let _slot = slots.acquire_owned().await;
                match engine.fetch_cover(&engine.0.previews, &url).await {
                    Ok(()) => engine.changed(),
                    Err(e) => log::warn!("no picture from {url}: {e:#}"),
                }
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    /// Gets the chapters of an episode if the feed only says where they are.
    pub fn load_chapters(&self, id: EpisodeId) {
        let Ok(Some(view)) = self.library().episode(id) else {
            return;
        };
        let episode = view.episode;
        let Some(url) = (episode.chapters_url).filter(|_| episode.chapters.is_empty()) else {
            return;
        };
        if !self.0.chapters_asked.lock().unwrap().insert(id) {
            return;
        }
        let engine = self.clone();
        self.0.rt.spawn(async move {
            let fetch = async {
                let response = engine
                    .0
                    .net
                    .http
                    .get(&url)
                    .send()
                    .await?
                    .error_for_status()?;
                let chapters = parse_chapters(&response.bytes().await?)?;
                engine.library().set_chapters(id, chapters)
            };
            match fetch.await {
                Ok(()) => engine.changed(),
                Err(e) => {
                    log::warn!("no chapters from {url}: {e:#}");
                    engine.0.chapters_asked.lock().unwrap().remove(&id);
                }
            }
        });
    }

    pub fn archive(&self, id: PodcastId) {
        self.change(|library| library.archive(id));
    }

    pub fn restore(&self, id: PodcastId) {
        self.change(|library| library.restore(id));
        let engine = self.clone();
        self.0.rt.spawn(async move { engine.check_again(id).await });
    }

    pub fn set_updates(&self, id: PodcastId, updates: bool) {
        self.change(|library| library.set_updates(id, updates));
        if updates {
            let engine = self.clone();
            self.0.rt.spawn(async move { engine.check_again(id).await });
        }
    }

    async fn check_again(&self, id: PodcastId) {
        if let Ok(Some(podcast)) = self.library().podcast(id) {
            self.refresh_one(podcast).await;
        }
    }

    /// Deletes a podcast with all there is of its episodes.
    pub fn delete_podcast(&self, id: PodcastId) {
        self.change(|library| {
            for view in library.episodes_of(id)? {
                if view.download.is_some() {
                    self.drop_download(view.episode.id)?;
                }
            }
            let image = library.podcast(id)?.and_then(|p| p.image);
            library.remove_podcast(id)?;
            if let Some(image) = image {
                let mut others = library.podcasts()?.into_iter();
                if !others.any(|p| p.podcast.image.as_ref() == Some(&image)) {
                    let _ = std::fs::remove_file(cover_path(&self.0.covers, &image));
                }
            }
            Ok(())
        });
    }

    pub fn refresh(&self) {
        let engine = self.clone();
        self.0.rt.spawn(async move {
            engine.refresh_where(|_, _| true).await;
            engine.fetch_covers().await;
        });
    }

    /// Refreshes while the app is not open. Gives what is new since the user last looked.
    #[cfg(any(test, target_os = "android"))]
    pub fn refresh_in_background(&self) -> Vec<String> {
        self.0
            .rt
            .block_on(self.refresh_where(|age, rest| age >= rest));
        let news = self.take_news();
        if self.library().settings().notify {
            news
        } else {
            vec![]
        }
    }

    #[cfg(any(test, target_os = "android"))]
    pub fn take_news(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.news.lock().unwrap())
    }

    /// Refreshes those `is_due` says so of, given how long ago it was and how long they should rest.
    async fn refresh_where(&self, is_due: impl Fn(u64, u64) -> bool) {
        if self.0.refreshing.send_replace(true) {
            return;
        }
        match self.library().podcasts() {
            Ok(podcasts) => {
                let slots = Arc::new(Semaphore::new(REFRESHES_AT_ONCE));
                let mut tasks = JoinSet::new();
                for view in podcasts {
                    let age = now().saturating_sub(view.podcast.checked_at);
                    let is_off = view.podcast.archived || !view.podcast.updates;
                    if is_off || !is_due(age, view.podcast.source.rest_secs()) {
                        continue;
                    }
                    let (engine, slots) = (self.clone(), slots.clone());
                    tasks.spawn(async move {
                        let _slot = slots.acquire_owned().await;
                        engine.refresh_one(view.podcast).await;
                    });
                }
                while tasks.join_next().await.is_some() {}
            }
            Err(e) => log::error!("could not list the podcasts: {e:#}"),
        }
        self.0.refreshing.send_replace(false);
    }

    async fn refresh_one(&self, podcast: Podcast) {
        let result = self.check(&podcast).await;
        match result {
            Ok(new) if new.is_empty() => {}
            Ok(new) => {
                let count = match new.len() {
                    1 => "1 new episode".into(),
                    n => format!("{n} new episodes"),
                };
                if podcast.arrivals != Arrivals::Nowhere {
                    let title = &podcast.title;
                    let lines = new.iter().map(|episode| format!("{title}: {episode}"));
                    self.0.news.lock().unwrap().extend(lines);
                }
                self.log(LogKind::Feed, podcast.title, count, true);
            }
            Err(e) => {
                let reason = format!("{e:#}");
                if let Err(e) = self.library().set_checked(podcast.id, Some(reason.clone())) {
                    log::error!("{e:#}");
                }
                self.log(LogKind::Feed, podcast.title, reason, false);
            }
        }
        self.changed();
    }

    async fn check(&self, podcast: &Podcast) -> Result<Vec<String>> {
        let known = Validators {
            etag: podcast.etag.clone(),
            last_modified: podcast.last_modified.clone(),
        };
        match podcast.source.fetch(&self.0.net, &known).await? {
            Fetched::NotModified => {
                self.library().set_checked(podcast.id, None)?;
                Ok(vec![])
            }
            Fetched::Feed(feed, validators) => {
                let new = self
                    .library()
                    .update_podcast(podcast.id, &feed, validators)?;
                if podcast.source.is_folder() {
                    // What plays can be of a file that is gone.
                    self.0.player.send(Command::Reload);
                }
                Ok(new)
            }
        }
    }

    pub fn cover(&self, url: Option<&str>) -> Option<PathBuf> {
        existing_cover(&self.0.covers, url?).or_else(|| existing_cover(&self.0.previews, url?))
    }

    async fn fetch_covers(&self) {
        let Ok(podcasts) = self.library().podcasts() else {
            return;
        };
        for podcast in podcasts.into_iter().map(|view| view.podcast) {
            let Some(url) = podcast.image else {
                continue;
            };
            if existing_cover(&self.0.covers, &url).is_some() {
                continue;
            }
            let fetched = if podcast.source.is_folder() {
                self.keep_picture(&url).await
            } else {
                self.fetch_cover(&self.0.covers, &url).await
            };
            match fetched {
                Ok(()) => self.changed(),
                Err(e) => log::warn!("no cover from {url}: {e:#}"),
            }
        }
    }

    async fn fetch_cover(&self, dir: &Path, url: &str) -> Result<()> {
        let mut response = self.0.net.http.get(url).send().await?.error_for_status()?;
        let mut bytes = vec![];
        while let Some(chunk) = response.chunk().await? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_COVER_BYTES {
                bail!("the image is too large");
            }
        }
        let path = cover_path(dir, url);
        tokio::task::spawn_blocking(move || save_cover(&bytes, &path)).await?
    }

    /// Keeps a cover found in a folder of the user's.
    async fn keep_picture(&self, place: &str) -> Result<()> {
        let (place, path) = (place.to_owned(), cover_path(&self.0.covers, place));
        tokio::task::spawn_blocking(move || {
            save_cover(&folder::picture(&place, MAX_COVER_BYTES)?, &path)
        })
        .await?
    }

    pub fn download(&self, id: EpisodeId) {
        self.change(|library| library.start_download(id));
        self.spawn_download(id);
    }

    /// Cancels a download or deletes what it left.
    pub fn remove_download(&self, id: EpisodeId) {
        self.change(|_| self.drop_download(id));
    }

    fn drop_download(&self, id: EpisodeId) -> Result<()> {
        if let Some(task) = self.0.downloads.lock().unwrap().remove(&id) {
            task.abort();
        }
        self.0.progress.send_modify(|p| {
            p.remove(&id);
        });
        self.library().remove_download(id)
    }

    fn spawn_download(&self, id: EpisodeId) {
        let engine = self.clone();
        let mut downloads = self.0.downloads.lock().unwrap();
        let task = self
            .0
            .rt
            .spawn(async move { engine.run_download(id).await });
        if let Some(old) = downloads.insert(id, task.abort_handle()) {
            old.abort();
        }
    }

    async fn run_download(&self, id: EpisodeId) {
        let _slot = self.0.slots.acquire().await;
        let Ok(Some(view)) = self.library().episode(id) else {
            return;
        };
        let Some(part) = self.library().download(id).map(|d| d.file) else {
            return;
        };
        let mut outcome = Err("The episode has no audio".to_owned());
        for audio in &view.episode.audio {
            outcome = self
                .fetch_audio(id, &part, audio)
                .await
                .map_err(|e| format!("{e:#}"));
            if outcome.is_ok() {
                break;
            }
        }
        let outcome = outcome.and_then(|extension| {
            let kept = self.library().finish_download(id, extension);
            kept.map_err(|e| format!("{e:#}"))
        });
        let (detail, ok) = match outcome {
            Ok(size) => (crate::fmt::bytes(size), true),
            Err(reason) => {
                self.library().fail_download(id, reason.clone());
                (reason, false)
            }
        };
        if self.library().download(id).is_some() {
            self.log(LogKind::Audio, view.episode.title, detail, ok);
            if ok {
                self.load_chapters(id);
            }
        }
        self.0.downloads.lock().unwrap().remove(&id);
        self.0.progress.send_modify(|p| {
            p.remove(&id);
        });
        self.changed();
    }

    /// Gives the extension the file should have.
    async fn fetch_audio(&self, id: EpisodeId, part: &Path, audio: &Audio) -> Result<&'static str> {
        let mut tries = 0;
        let mime = loop {
            let before = size_of(part).await;
            let (url, piece) = if audio.is_page {
                let net = &self.0.net;
                (
                    look_up(net, self.library(), id, &audio.url).await?.into(),
                    Some(PIECE),
                )
            } else {
                (Cow::Borrowed(audio.url.as_str()), None)
            };
            let error = match self.fetch_part(id, part, &audio.url, &url, piece).await {
                Ok(mime) => break mime,
                Err(e) => e,
            };
            tries = if size_of(part).await > before {
                1
            } else {
                tries + 1
            };
            if tries >= TRIES || resumable(part, &audio.url).await.is_none() {
                return Err(error);
            }
            log::info!("resuming a download: {error:#}");
            tokio::time::sleep(RETRY_AFTER * tries).await;
        };
        if size_of(part).await == 0 {
            bail!("The server sent an empty file");
        }
        let mime = audio.mime.as_deref().or(mime.as_deref());
        Ok(extension(&audio.url, mime))
    }

    /// Fetches what is missing of the file at `url` and gives its type. `name` stays the same between tries.
    /// Some servers are only fast with those who ask for a `piece` at a time.
    async fn fetch_part(
        &self,
        id: EpisodeId,
        part: &Path,
        name: &str,
        url: &str,
        piece: Option<u64>,
    ) -> Result<Option<String>> {
        let tag = tag_of(part);
        let ask = |from: u64, validator: Option<String>| {
            let mut request =
                (self.0.net.http.get(url)).header(header::ACCEPT_ENCODING, "identity");
            if from > 0 || piece.is_some() {
                let end = piece.map_or(String::new(), |piece| (from + piece - 1).to_string());
                request = request.header(header::RANGE, format!("bytes={from}-{end}"));
            }
            if let Some(validator) = validator {
                request = request.header(header::IF_RANGE, validator);
            }
            request.send()
        };
        let (mut size, mut validator) = match resumable(part, name).await {
            Some((had, validator)) => (had, Some(validator)),
            None => (0, None),
        };
        let mut begun = false;
        let mut told = Instant::now();
        loop {
            let mut response = ask(size, validator.take()).await?;
            if response.status() == StatusCode::RANGE_NOT_SATISFIABLE && !begun {
                size = 0;
                response = ask(0, None).await?;
            }
            let mut response = response.error_for_status()?;
            let read = |name| {
                let value = response.headers().get(name)?;
                Some(value.to_str().ok()?.to_owned())
            };
            let mime = read(header::CONTENT_TYPE);
            if mime.as_ref().is_some_and(|m| m.starts_with("text/")) {
                bail!("The server sent a page instead of audio");
            }
            let is_piece = response.status() == StatusCode::PARTIAL_CONTENT;
            let range = read(header::CONTENT_RANGE).filter(|_| is_piece);
            if is_piece
                && !(range.as_ref()).is_some_and(|r| r.starts_with(&format!("bytes {size}-")))
            {
                let _ = fs::remove_file(&tag).await;
                bail!("The server sent the wrong part of the file");
            }
            if !is_piece {
                size = 0;
            }
            let mut file = if size > 0 {
                fs::OpenOptions::new().append(true).open(part).await?
            } else {
                let strong = read(header::ETAG).filter(|etag| !etag.starts_with("W/"));
                let _ = fs::remove_file(&tag).await;
                let mut fresh = fs::OpenOptions::new();
                let file = fresh.write(true).truncate(true).open(part).await?;
                if let Some(validator) = strong.or_else(|| read(header::LAST_MODIFIED)) {
                    fs::write(&tag, format!("{name}\n{validator}")).await?;
                }
                file
            };
            begun = true;
            let whole = range.and_then(|range| range.rsplit('/').next()?.parse().ok());
            let total = whole.or_else(|| Some(size + response.content_length()?));
            let before = size;
            self.tell_progress(id, size, total);
            loop {
                let chunk = match response.chunk().await {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => break,
                    Err(e) => {
                        file.flush().await?;
                        return Err(e.into());
                    }
                };
                file.write_all(&chunk).await?;
                size += chunk.len() as u64;
                if told.elapsed() >= PROGRESS_EVERY {
                    told = Instant::now();
                    self.tell_progress(id, size, total);
                }
            }
            file.sync_all().await?;
            let is_whole = piece.is_none() || !is_piece || whole.is_none_or(|whole| size >= whole);
            if is_whole || size == before {
                return Ok(mime);
            }
        }
    }

    fn tell_progress(&self, id: EpisodeId, size: u64, total: Option<u64>) {
        self.0.progress.send_modify(|p| {
            p.insert(id, (size, total));
        });
    }
}

/// Finds the audio in a page, and keeps what else that tells of the episode.
async fn look_up(net: &Net, library: &Library, id: EpisodeId, page: &str) -> Result<String> {
    let found = net.youtube.look_up(page).await?;
    if let Err(e) = library.set_found(id, &found) {
        log::error!("could not keep what was found of an episode: {e:#}");
    }
    Ok(found.url)
}

async fn size_of(path: &Path) -> u64 {
    fs::metadata(path).await.map_or(0, |meta| meta.len())
}

/// How much of `url` a partial download has, and what tells that the file is still the same.
async fn resumable(part: &Path, url: &str) -> Option<(u64, String)> {
    let tag = fs::read_to_string(tag_of(part)).await.ok()?;
    let (from, validator) = tag.split_once('\n')?;
    let had = size_of(part).await;
    (from == url && had > 0).then(|| (had, validator.to_owned()))
}

/// Deletes the download of an episode that was played, if the settings say so.
fn drop_played(library: &Library, id: EpisodeId) {
    let drop = || {
        if library.is_disposable(id)? {
            library.remove_download(id)?;
        }
        anyhow::Ok(())
    };
    if let Err(e) = drop() {
        log::error!("could not delete a played download: {e:#}");
    }
}

fn podcasts(count: usize) -> String {
    match count {
        1 => "1 podcast".into(),
        n => format!("{n} podcasts"),
    }
}

fn cover_path(covers: &Path, url: &str) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    covers.join(format!("{:016x}.jpg", hasher.finish()))
}

fn save_cover(bytes: &[u8], path: &Path) -> Result<()> {
    let image = image::load_from_memory(bytes)?
        .thumbnail(COVER_SIZE, COVER_SIZE)
        .into_rgb8();
    let part = path.with_extension("part");
    image.save_with_format(&part, image::ImageFormat::Jpeg)?;
    std::fs::rename(part, path)?;
    Ok(())
}

fn existing_cover(covers: &Path, url: &str) -> Option<PathBuf> {
    Some(cover_path(covers, url)).filter(|path| path.is_file())
}

fn extension(url: &str, mime: Option<&str>) -> &'static str {
    const KNOWN: [&str; 7] = ["mp3", "m4a", "ogg", "opus", "aac", "flac", "mp4"];
    let path = url.split(['?', '#']).next().unwrap_or(url).to_lowercase();
    let from_url = KNOWN
        .into_iter()
        .find(|ext| path.strip_suffix(ext).is_some_and(|p| p.ends_with('.')));
    from_url.unwrap_or(match mime {
        Some("audio/mp4" | "audio/x-m4a" | "audio/m4a") => "m4a",
        Some("audio/ogg" | "audio/opus") => "ogg",
        Some("audio/webm" | "video/webm") => "webm",
        Some("audio/aac") => "aac",
        Some("video/mp4") => "mp4",
        _ => "mp3",
    })
}

// Its successor needs a C toolchain with CMake for every Android target.
#[allow(deprecated)]
fn http_client() -> Result<reqwest::Client> {
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    })
    .with_no_client_auth();
    Ok(reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .tls_backend_preconfigured(tls)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .build()?)
}

#[cfg(test)]
mod tests;
