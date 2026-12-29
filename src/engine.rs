use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use tokio::{
    fs,
    io::AsyncWriteExt,
    runtime::Runtime,
    sync::{Semaphore, broadcast, watch},
    task::{AbortHandle, JoinSet},
    time::Instant,
};

use crate::{
    USER_AGENT,
    feed::{Fetched, Validators},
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

/// Bytes had so far, and expected.
pub type Progress = HashMap<EpisodeId, (u64, Option<u64>)>;

/// The podcasts, their downloads and the player, behind the screens.
#[derive(Clone)]
pub struct Engine(Arc<Inner>);

struct Inner {
    rt: &'static Runtime,
    library: Arc<Library>,
    http: reqwest::Client,
    covers: PathBuf,
    audio: PathBuf,
    player: Player,
    changes: watch::Sender<u64>,
    progress: watch::Sender<Progress>,
    refreshing: watch::Sender<bool>,
    notices: broadcast::Sender<String>,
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
        let (covers, audio) = (dir.join("covers"), dir.join("audio"));
        std::fs::create_dir_all(&covers)?;
        std::fs::create_dir_all(&audio)?;
        let library = Arc::new(Library::open(&dir.join("podmaster.redb"))?);
        let changes = watch::Sender::new(0);
        let player = Player::start(Surroundings {
            library: library.clone(),
            audio_dir: audio.clone(),
            cover: Box::new({
                let covers = covers.clone();
                move |url| existing_cover(&covers, url)
            }),
            changed: Box::new({
                let changes = changes.clone();
                move || changes.send_modify(|n| *n += 1)
            }),
        });
        let rt = Box::leak(Box::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?,
        ));
        let engine = Self(Arc::new(Inner {
            rt,
            library,
            http: http_client()?,
            covers,
            audio,
            player,
            changes,
            progress: watch::Sender::default(),
            refreshing: watch::Sender::new(false),
            notices: broadcast::Sender::new(16),
            downloads: Mutex::default(),
            slots: Arc::new(Semaphore::new(DOWNLOADS_AT_ONCE)),
        }));
        for id in engine.library().pending_downloads()? {
            engine.spawn_download(id);
        }
        Ok(engine)
    }

    /// Checks the podcasts now and then, for as long as the app runs.
    pub fn keep_fresh(&self) {
        let engine = self.clone();
        self.0.rt.spawn(async move {
            loop {
                engine.refresh_older_than(STALE_SECS).await;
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

    pub fn notices(&self) -> broadcast::Receiver<String> {
        self.0.notices.subscribe()
    }

    fn changed(&self) {
        self.0.changes.send_modify(|n| *n += 1);
    }

    fn notice(&self, text: String) {
        let _ = self.0.notices.send(text);
    }

    /// Changes the library, telling the user if it fails.
    pub fn change(&self, change: impl FnOnce(&Library) -> Result<()>) {
        if let Err(e) = change(self.library()) {
            log::error!("{e:#}");
            self.notice(format!("{e:#}"));
        }
        self.0.player.send(Command::Reload);
        self.changed();
    }

    fn log(&self, kind: LogKind, title: String, detail: String, ok: bool) {
        if let Err(e) = self.library().add_log(kind, title, detail, ok) {
            log::error!("could not write to the log: {e:#}");
        }
    }

    pub async fn subscribe(&self, input: String) -> Result<PodcastId> {
        let engine = self.clone();
        let task = self.0.rt.spawn(async move {
            let source = Source::parse(&input)?;
            if let Some(podcast) = engine.library().podcast_with_key(&source.key())? {
                return Ok(podcast.id);
            }
            let fetched = source.fetch(&engine.0.http, &Validators::default()).await?;
            let Fetched::Feed(feed, validators) = fetched else {
                bail!("The server sent no feed");
            };
            let id = engine.library().add_podcast(source, &feed, validators)?;
            engine.changed();
            let covers = engine.clone();
            tokio::spawn(async move { covers.fetch_covers().await });
            Ok(id)
        });
        task.await?
    }

    pub fn unsubscribe(&self, id: PodcastId) {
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
            engine.refresh_older_than(0).await;
            engine.fetch_covers().await;
        });
    }

    async fn refresh_older_than(&self, secs: u64) {
        if self.0.refreshing.send_replace(true) {
            return;
        }
        match self.library().podcasts() {
            Ok(podcasts) => {
                let slots = Arc::new(Semaphore::new(REFRESHES_AT_ONCE));
                let mut tasks = JoinSet::new();
                for view in podcasts {
                    if now().saturating_sub(view.podcast.checked_at) < secs {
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
            Ok(0) => {}
            Ok(new) => self.log(
                LogKind::Feed,
                podcast.title,
                format!(
                    "{new} new {}",
                    if new == 1 { "episode" } else { "episodes" }
                ),
                true,
            ),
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

    async fn check(&self, podcast: &Podcast) -> Result<usize> {
        let known = Validators {
            etag: podcast.etag.clone(),
            last_modified: podcast.last_modified.clone(),
        };
        match podcast.source.fetch(&self.0.http, &known).await? {
            Fetched::NotModified => {
                self.library().set_checked(podcast.id, None)?;
                Ok(0)
            }
            Fetched::Feed(feed, validators) => {
                self.library().update_podcast(podcast.id, &feed, validators)
            }
        }
    }

    pub fn cover(&self, url: Option<&str>) -> Option<PathBuf> {
        existing_cover(&self.0.covers, url?)
    }

    async fn fetch_covers(&self) {
        let Ok(podcasts) = self.library().podcasts() else {
            return;
        };
        for url in podcasts.into_iter().filter_map(|p| p.podcast.image) {
            if existing_cover(&self.0.covers, &url).is_some() {
                continue;
            }
            match self.fetch_cover(&url).await {
                Ok(()) => self.changed(),
                Err(e) => log::warn!("no cover from {url}: {e:#}"),
            }
        }
    }

    async fn fetch_cover(&self, url: &str) -> Result<()> {
        let mut response = self.0.http.get(url).send().await?.error_for_status()?;
        let mut bytes = vec![];
        while let Some(chunk) = response.chunk().await? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_COVER_BYTES {
                bail!("the image is too large");
            }
        }
        let path = cover_path(&self.0.covers, url);
        tokio::task::spawn_blocking(move || {
            let image = image::load_from_memory(&bytes)?
                .thumbnail(COVER_SIZE, COVER_SIZE)
                .into_rgb8();
            let part = path.with_extension("part");
            image.save_with_format(&part, image::ImageFormat::Jpeg)?;
            std::fs::rename(part, path)?;
            Ok(())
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
        let file = self.library().download(id)?.and_then(|d| d.file);
        self.library().remove_download(id)?;
        let _ = std::fs::remove_file(self.part_path(id));
        if let Some(file) = file {
            let _ = std::fs::remove_file(self.0.audio.join(file));
        }
        Ok(())
    }

    fn part_path(&self, id: EpisodeId) -> PathBuf {
        self.0.audio.join(format!("{}.part", id.0))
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
        let mut outcome = Err("The episode has no audio".to_owned());
        for audio in &view.episode.audio {
            outcome = self
                .fetch_audio(id, audio)
                .await
                .map_err(|e| format!("{e:#}"));
            if outcome.is_ok() {
                break;
            }
        }
        let _ = fs::remove_file(self.part_path(id)).await;
        let (detail, ok) = match &outcome {
            Ok((_, size)) => (crate::fmt::bytes(*size), true),
            Err(reason) => (reason.clone(), false),
        };
        let file = outcome.as_ref().ok().map(|(file, _)| file.clone());
        match self.library().end_download(id, outcome) {
            Ok(true) => self.log(LogKind::Audio, view.episode.title, detail, ok),
            other => {
                if let Err(e) = other {
                    log::error!("could not record a download: {e:#}");
                }
                if let Some(file) = file {
                    let _ = fs::remove_file(self.0.audio.join(file)).await;
                }
            }
        }
        self.0.downloads.lock().unwrap().remove(&id);
        self.0.progress.send_modify(|p| {
            p.remove(&id);
        });
        self.changed();
    }

    /// Gives the name and size of the file.
    async fn fetch_audio(&self, id: EpisodeId, audio: &Audio) -> Result<(String, u64)> {
        let mut response = (self.0.http.get(&audio.url).send().await?).error_for_status()?;
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        if mime.as_ref().is_some_and(|m| m.starts_with("text/")) {
            bail!("The server sent a page instead of audio");
        }
        let total = response.content_length();
        let part = self.part_path(id);
        let mut file = fs::File::create(&part).await?;
        let mut size = 0;
        let mut told = Instant::now();
        self.tell_progress(id, 0, total);
        while let Some(chunk) = response.chunk().await? {
            file.write_all(&chunk).await?;
            size += chunk.len() as u64;
            if told.elapsed() >= PROGRESS_EVERY {
                told = Instant::now();
                self.tell_progress(id, size, total);
            }
        }
        if size == 0 {
            bail!("The server sent an empty file");
        }
        file.sync_all().await?;
        let mime = audio.mime.as_deref().or(mime.as_deref());
        let name = format!("{}.{}", id.0, extension(&audio.url, mime));
        fs::rename(part, self.0.audio.join(&name))
            .await
            .context("Could not keep the file")?;
        Ok((name, size))
    }

    fn tell_progress(&self, id: EpisodeId, size: u64, total: Option<u64>) {
        self.0.progress.send_modify(|p| {
            p.insert(id, (size, total));
        });
    }
}

fn cover_path(covers: &Path, url: &str) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    covers.join(format!("{:016x}.jpg", hasher.finish()))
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
