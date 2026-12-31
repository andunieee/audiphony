#[cfg(target_os = "android")]
mod android;
#[cfg(not(target_os = "android"))]
mod mpv;

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use anyhow::Result;
use tokio::sync::watch;

use crate::{
    downloads::DownloadState,
    library::{Library, now},
    store::*,
};

const TICK: Duration = Duration::from_millis(500);
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// A stream can end because the connection did: only this close to the end it counts as heard.
const END_SLACK_MS: u64 = 30_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Loading,
    Playing,
    Paused,
}

/// When to stop by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sleep {
    /// Milliseconds of playing left.
    After(u64),
    EpisodeEnd,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Now {
    pub episode: EpisodeId,
    pub podcast: PodcastId,
    pub title: String,
    pub podcast_title: String,
    pub cover: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerState {
    pub now: Option<Now>,
    pub status: Status,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    /// Percent.
    pub speed: u16,
    pub sleep: Option<Sleep>,
    pub error: Option<String>,
    /// It plays once its download is done.
    pub downloading: bool,
    /// It comes from the network, not from a file.
    pub streaming: bool,
}

impl PlayerState {
    pub fn running(&self) -> bool {
        matches!(self.status, Status::Loading | Status::Playing)
    }

    /// The podcast, or that it is not playing yet.
    pub fn subtitle(&self) -> String {
        match (&self.now, self.status) {
            (Some(_), _) if self.downloading => "Downloading…".into(),
            (Some(_), Status::Loading) => "Loading…".into(),
            (Some(now), _) => now.podcast_title.clone(),
            (None, _) => String::new(),
        }
    }
}

#[derive(Debug)]
pub enum Update {
    Loaded,
    /// Paused or resumed by the system.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    Paused(bool),
    Ended,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub source: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<PathBuf>,
    pub start_ms: u64,
    pub speed: f64,
    pub boost_db: u8,
}

pub trait Backend: Send {
    /// Shows the track as loading while its address is looked up.
    fn announce(&self, ticket: u64, track: Track);
    fn load(&self, ticket: u64, track: Track);
    fn pause(&self, paused: bool);
    fn seek(&self, ms: u64);
    fn set_speed(&self, speed: f64);
    fn set_boost(&self, db: u8);
    fn stop(&self);
    fn position(&self) -> Option<u64>;
    fn duration(&self) -> Option<u64>;
}

pub enum Command {
    /// Downloads it first, if the network is for that.
    Play(EpisodeId),
    /// Plays without downloading.
    Stream(EpisodeId),
    Toggle,
    Next,
    Stop,
    SeekTo(u64),
    /// Skip by what the settings say.
    Back,
    Forward,
    Sleep(Option<Sleep>),
    /// The speed or whether the episode still exists may have changed.
    Reload,
    Update(u64, Update),
    Shutdown(mpsc::Sender<()>),
    /// Answers once everything sent before is handled.
    #[cfg(test)]
    Sync(mpsc::Sender<()>),
}

type StartBackend = Box<dyn Fn() -> Result<Box<dyn Backend>, String> + Send>;

#[derive(Clone)]
pub struct Player {
    tx: mpsc::Sender<Command>,
    state: watch::Receiver<PlayerState>,
}

/// Where the player finds files and whom it tells that the library changed.
pub struct Surroundings {
    pub library: Arc<Library>,
    pub cover: Box<dyn Fn(&str) -> Option<PathBuf> + Send>,
    pub changed: Box<dyn Fn() + Send>,
    pub played: Box<dyn Fn(EpisodeId) + Send>,
    /// Starts a download, unless the network is not for that. `Reload` follows once it ends.
    pub fetch: Box<dyn Fn(EpisodeId) -> bool + Send>,
}

impl Player {
    pub fn start(around: Surroundings) -> Self {
        let (tx, rx) = mpsc::channel();
        let told = tx.clone();
        #[cfg(not(target_os = "android"))]
        let start: StartBackend = Box::new(move || {
            let told = told.clone();
            let mpv = mpv::Mpv::start(Box::new(move |ticket, update| {
                let _ = told.send(Command::Update(ticket, update));
            }))?;
            Ok(Box::new(mpv))
        });
        #[cfg(target_os = "android")]
        let start: StartBackend = {
            android::listen(told);
            Box::new(|| Ok(Box::new(android::Service)))
        };
        Self::with(around, start, tx, rx)
    }

    fn with(
        around: Surroundings,
        start_backend: StartBackend,
        tx: mpsc::Sender<Command>,
        rx: mpsc::Receiver<Command>,
    ) -> Self {
        let (out, state) = watch::channel(PlayerState::default());
        let mut worker = Worker {
            around,
            start_backend,
            backend: None,
            state: PlayerState::default(),
            out,
            ticket: 0,
            loaded: false,
            ready: false,
            seek_when_ready: None,
            ahead: None,
            real_duration_ms: None,
            sources: VecDeque::new(),
            saved: Instant::now(),
            ticked: Instant::now(),
            paused_at: 0,
            boost_db: 0,
        };
        if let Err(e) = worker.restore() {
            log::warn!("could not restore the player: {e:#}");
        }
        worker.publish();
        std::thread::Builder::new()
            .name("player".into())
            .spawn(move || worker.run(rx))
            .expect("a thread for the player");
        Self { tx, state }
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }

    pub fn state(&self) -> watch::Receiver<PlayerState> {
        self.state.clone()
    }

    /// Stops, once the progress is saved.
    pub fn shutdown(&self) {
        let (tx, rx) = mpsc::channel();
        self.send(Command::Shutdown(tx));
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }
}

struct Worker {
    around: Surroundings,
    start_backend: StartBackend,
    backend: Option<Box<dyn Backend>>,
    state: PlayerState,
    out: watch::Sender<PlayerState>,
    ticket: u64,
    /// The backend was given the current episode.
    loaded: bool,
    /// The backend can seek in it.
    ready: bool,
    seek_when_ready: Option<u64>,
    /// The last one downloaded before its turn.
    ahead: Option<EpisodeId>,
    /// As the backend tells it: what feeds say is often off.
    real_duration_ms: Option<u64>,
    /// What else to try if the current source fails.
    sources: VecDeque<Audio>,
    saved: Instant,
    ticked: Instant,
    /// Unix seconds.
    paused_at: u64,
    boost_db: u8,
}

impl Worker {
    fn run(mut self, rx: mpsc::Receiver<Command>) {
        loop {
            let command = if self.state.status == Status::Playing {
                match rx.recv_timeout(TICK) {
                    Ok(command) => Some(command),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match rx.recv() {
                    Ok(command) => Some(command),
                    Err(_) => return,
                }
            };
            self.measure();
            let ran = std::mem::replace(&mut self.ticked, Instant::now()).elapsed();
            if self.state.status == Status::Playing {
                self.count_down(ran);
            }
            if let Some(Command::Shutdown(done)) = command {
                self.save();
                if let Some(backend) = &self.backend {
                    backend.stop();
                }
                let _ = done.send(());
                return;
            }
            let result = match command {
                Some(command) => self.handle(command),
                None => Ok(()),
            };
            if let Err(e) = result {
                self.state.error = Some(format!("{e:#}"));
            }
            if self.state.status == Status::Playing && self.saved.elapsed() >= SAVE_EVERY {
                self.save();
            }
            self.publish();
        }
    }

    fn handle(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Play(id) | Command::Stream(id) => {
                let stream = matches!(command, Command::Stream(_));
                if self.current() == Some(id) && self.state.downloading && !stream {
                    return Ok(());
                }
                if self.current() == Some(id) && self.loaded {
                    if !self.state.running() {
                        self.set_paused(false);
                    }
                    return Ok(());
                }
                self.play(id, stream)
            }
            Command::Toggle => {
                let Some(id) = self.current() else {
                    return self.next();
                };
                if self.state.downloading {
                    self.stop_waiting();
                    Ok(())
                } else if self.loaded {
                    self.set_paused(self.state.running());
                    Ok(())
                } else {
                    self.play(id, self.state.streaming)
                }
            }
            Command::Next => self.next(),
            Command::Stop => {
                self.leave()?;
                self.clear();
                self.state.sleep = None;
                self.around.library.set_current(None)?;
                (self.around.changed)();
                Ok(())
            }
            Command::SeekTo(ms) => {
                self.seek(ms);
                Ok(())
            }
            Command::Back | Command::Forward => {
                let settings = self.around.library.settings();
                let at = self.state.position_ms;
                self.seek(if matches!(command, Command::Back) {
                    at.saturating_sub(u64::from(settings.back_secs) * 1000)
                } else {
                    at + u64::from(settings.forward_secs) * 1000
                });
                Ok(())
            }
            Command::Sleep(sleep) => {
                self.state.sleep = sleep;
                Ok(())
            }
            Command::Reload => self.reload(),
            #[cfg(test)]
            Command::Sync(done) => {
                let _ = done.send(());
                Ok(())
            }
            Command::Update(ticket, update) if ticket == self.ticket && self.loaded => {
                self.update(update)
            }
            Command::Update(..) | Command::Shutdown(_) => Ok(()),
        }
    }

    fn current(&self) -> Option<EpisodeId> {
        self.state.now.as_ref().map(|now| now.episode)
    }

    fn restore(&mut self) -> Result<()> {
        self.state.speed = self.around.library.settings().speed;
        if let Some(id) = self.around.library.current() {
            self.set_now(id)?;
        }
        Ok(())
    }

    /// Makes `id` the current episode, paused where it was left.
    fn set_now(&mut self, id: EpisodeId) -> Result<bool> {
        let library = &self.around.library;
        let Some(view) = library.episode(id)? else {
            return Ok(false);
        };
        let playable = view.episode.audio.into_iter().filter(|a| !a.is_page);
        self.sources = playable.collect();
        if let Some(download) = view.download
            && download.state == DownloadState::Done
            && download.file.is_file()
        {
            self.sources.push_front(Audio {
                url: download.file.to_string_lossy().into_owned(),
                mime: None,
                is_page: false,
            });
        }
        let podcast = library.podcast(view.episode.podcast)?;
        self.boost_db = podcast.map_or(0, |p| p.boost_db);
        self.paused_at = view.episode.listened_at;
        self.state = PlayerState {
            speed: library.speed_of(view.episode.podcast)?,
            sleep: self.state.sleep,
            now: Some(Now {
                episode: id,
                podcast: view.episode.podcast,
                title: view.episode.title,
                podcast_title: view.podcast,
                cover: view.cover,
            }),
            status: Status::Paused,
            position_ms: view.episode.position_ms,
            duration_ms: view.duration_ms,
            error: None,
            downloading: false,
            streaming: false,
        };
        Ok(true)
    }

    fn play(&mut self, id: EpisodeId, stream: bool) -> Result<()> {
        if self.current() == Some(id) {
            self.save();
        } else {
            self.leave()?;
        }
        if !self.set_now(id)? {
            return Ok(());
        }
        self.state.position_ms = self.resume_from()?;
        let library = &self.around.library;
        library.see(id)?;
        library.set_current(Some(id))?;
        let stream = stream || library.settings().stream;
        let is_here = (self.sources.front()).is_some_and(|audio| !audio.url.starts_with("http"));
        let can_stream = !self.sources.is_empty();
        if is_here || (stream && can_stream) {
            self.load_next_source()?;
        } else if (self.around.fetch)(id) {
            self.wait_for_download()?;
        } else if can_stream {
            self.load_next_source()?;
        } else {
            self.unload();
            self.failed("It has to be downloaded, and there is no Wi-Fi".into())?;
        }
        self.save();
        self.fetch_ahead()?;
        (self.around.changed)();
        Ok(())
    }

    fn wait_for_download(&mut self) -> Result<()> {
        self.unload();
        self.start_backend()?;
        self.state.downloading = true;
        self.announce();
        Ok(())
    }

    /// Plays what was waited for, or stops waiting if it will not come.
    fn check_download(&mut self, id: EpisodeId) -> Result<()> {
        let download = self.around.library.download(id);
        let error = match download.map(|download| download.state) {
            Some(DownloadState::Pending) => return Ok(()),
            Some(DownloadState::Done) => return self.play(id, false),
            Some(DownloadState::Failed { reason }) => Some(reason),
            Some(DownloadState::Waiting) => Some("The download waits for Wi-Fi".into()),
            None => None,
        };
        self.stop_waiting();
        self.state.error = error;
        Ok(())
    }

    /// Downloads the next in the queue before its turn. Once only, as the user may cancel it.
    fn fetch_ahead(&mut self) -> Result<()> {
        let library = &self.around.library;
        if !self.state.running() {
            return Ok(());
        }
        let stream = library.settings().stream;
        let Some(next) = library
            .next_in_queue()?
            .filter(|id| self.ahead != Some(*id))
        else {
            return Ok(());
        };
        let is_missing = (library.episode(next)?).is_some_and(|view| {
            !view.is_local() && view.download.is_none() && !(stream && view.can_stream())
        });
        if is_missing && (self.around.fetch)(next) {
            self.ahead = Some(next);
        }
        Ok(())
    }

    /// Saves the progress, or counts the episode as played if it was about to end.
    fn leave(&mut self) -> Result<()> {
        self.save();
        let (Some(id), Some(duration)) = (self.current(), self.real_duration_ms) else {
            return Ok(());
        };
        let position = self.state.position_ms;
        let slack = u64::from(self.around.library.settings().played_left_secs) * 1000;
        if slack > 0 && position > duration / 2 && duration - position.min(duration) <= slack {
            self.around.library.finish(id)?;
            (self.around.played)(id);
        }
        Ok(())
    }

    /// The longer it was paused, the further back.
    fn resume_from(&self) -> Result<u64> {
        let back = match now().saturating_sub(self.paused_at) {
            _ if !self.around.library.settings().rewind => 0,
            0..=60 => 0,
            61..=3_600 => 3_000,
            3_601..=86_400 => 10_000,
            _ => 20_000,
        };
        Ok(self.state.position_ms.saturating_sub(back))
    }

    fn count_down(&mut self, ran: Duration) {
        if let Some(Sleep::After(left)) = &mut self.state.sleep {
            *left = left.saturating_sub(ran.as_millis() as u64);
            if *left == 0 {
                self.state.sleep = None;
                self.set_paused(true);
            }
        }
    }

    fn load_next_source(&mut self) -> Result<()> {
        self.unload();
        let Some(source) = self.sources.pop_front() else {
            self.state.status = Status::Paused;
            anyhow::bail!("This episode has no audio");
        };
        self.start_backend()?;
        self.load(source.url);
        Ok(())
    }

    fn unload(&mut self) {
        (self.loaded, self.ready, self.seek_when_ready) = (false, false, None);
        self.real_duration_ms = None;
        self.ticket += 1;
    }

    fn start_backend(&mut self) -> Result<()> {
        if self.backend.is_none() {
            match (self.start_backend)() {
                Ok(backend) => self.backend = Some(backend),
                Err(e) => {
                    self.state.status = Status::Paused;
                    anyhow::bail!(e);
                }
            }
        }
        Ok(())
    }

    fn announce(&mut self) {
        self.state.status = Status::Loading;
        if let (Some(track), Some(backend)) = (self.track(String::new()), &self.backend) {
            backend.announce(self.ticket, track);
        }
    }

    fn track(&self, source: String) -> Option<Track> {
        let now = self.state.now.as_ref()?;
        Some(Track {
            source,
            title: now.title.clone(),
            artist: now.podcast_title.clone(),
            cover: now.cover.as_deref().and_then(&self.around.cover),
            start_ms: self.state.position_ms,
            speed: f64::from(self.state.speed) / 100.,
            boost_db: self.boost_db,
        })
    }

    fn load(&mut self, url: String) {
        self.state.streaming = url.starts_with("http");
        if let (Some(track), Some(backend)) = (self.track(url), &self.backend) {
            backend.load(self.ticket, track);
            self.loaded = true;
            self.state.status = Status::Loading;
        }
    }

    fn stop_waiting(&mut self) {
        self.state.downloading = false;
        self.ticket += 1;
        self.state.status = Status::Paused;
        if let Some(backend) = &self.backend {
            backend.pause(true);
        }
    }

    fn failed(&mut self, reason: String) -> Result<()> {
        if !self.sources.is_empty() {
            log::warn!("trying another source: {reason}");
            return self.load_next_source();
        }
        self.save();
        (self.loaded, self.ready) = (false, false);
        self.state.status = Status::Paused;
        self.state.error = Some(reason);
        if let Some(backend) = &self.backend {
            backend.pause(true);
        }
        Ok(())
    }

    fn next(&mut self) -> Result<()> {
        match self.around.library.next_in_queue()? {
            Some(id) => self.play(id, false),
            None => Ok(()),
        }
    }

    fn clear(&mut self) {
        if let Some(backend) = &self.backend {
            backend.stop();
        }
        self.forget();
    }

    fn forget(&mut self) {
        self.ticket += 1;
        (self.loaded, self.ready) = (false, false);
        self.real_duration_ms = None;
        self.state = PlayerState {
            speed: self.state.speed,
            sleep: self.state.sleep,
            ..PlayerState::default()
        };
    }

    fn set_paused(&mut self, paused: bool) {
        if paused {
            self.paused_at = now();
        } else if self.ready {
            match self.resume_from() {
                Ok(from) if from < self.state.position_ms => self.seek(from),
                Ok(_) => {}
                Err(e) => log::error!("{e:#}"),
            }
        }
        if let Some(backend) = &self.backend {
            backend.pause(paused);
        }
        self.state.status = match (paused, self.ready) {
            (true, _) => Status::Paused,
            (false, true) => Status::Playing,
            (false, false) => Status::Loading,
        };
        self.state.error = None;
        if paused {
            self.save();
            (self.around.changed)();
        }
    }

    fn seek(&mut self, ms: u64) {
        if self.state.now.is_none() {
            return;
        }
        let ms = self
            .state
            .duration_ms
            .map_or(ms, |duration| ms.min(duration));
        self.state.position_ms = ms;
        self.paused_at = now();
        match &self.backend {
            Some(backend) if self.ready => backend.seek(ms),
            _ if self.loaded => self.seek_when_ready = Some(ms),
            _ => {}
        }
        self.save_position();
    }

    fn reload(&mut self) -> Result<()> {
        let library = &self.around.library;
        let Some(now) = &self.state.now else {
            self.state.speed = library.settings().speed;
            return Ok(());
        };
        let episode = now.episode;
        if library.episode(episode)?.is_none() {
            self.clear();
            self.state.speed = self.around.library.settings().speed;
            return Ok(());
        }
        let speed = library.speed_of(now.podcast)?;
        if speed != self.state.speed {
            self.state.speed = speed;
            if let Some(backend) = self.backend.as_ref().filter(|_| self.loaded) {
                backend.set_speed(f64::from(speed) / 100.);
            }
        }
        let boost_db = library.podcast(now.podcast)?.map_or(0, |p| p.boost_db);
        if boost_db != self.boost_db {
            self.boost_db = boost_db;
            if let Some(backend) = self.backend.as_ref().filter(|_| self.loaded) {
                backend.set_boost(boost_db);
            }
        }
        if self.state.downloading {
            self.check_download(episode)?;
        }
        self.fetch_ahead()
    }

    fn update(&mut self, update: Update) -> Result<()> {
        match update {
            Update::Loaded => {
                self.ready = true;
                if let (Some(ms), Some(backend)) = (self.seek_when_ready.take(), &self.backend) {
                    backend.seek(ms);
                }
                if self.state.status == Status::Loading {
                    self.state.status = Status::Playing;
                }
                Ok(())
            }
            Update::Paused(paused) => {
                self.paused_at = now();
                self.state.status = if paused {
                    Status::Paused
                } else {
                    Status::Playing
                };
                self.save();
                (self.around.changed)();
                Ok(())
            }
            Update::Ended => self.ended(),
            Update::Failed(reason) => self.failed(reason),
        }
    }

    fn ended(&mut self) -> Result<()> {
        let Some(id) = self.current() else {
            return Ok(());
        };
        let left = self
            .real_duration_ms
            .map_or(0, |d| d.saturating_sub(self.state.position_ms));
        if self.state.streaming && self.ready && left > END_SLACK_MS {
            self.save();
            (self.loaded, self.ready) = (false, false);
            self.state.status = Status::Paused;
            anyhow::bail!("The connection was lost");
        }
        let next = self.around.library.next_in_queue()?;
        self.around.library.finish(id)?;
        let goes_on = self.state.sleep != Some(Sleep::EpisodeEnd) && next.is_some();
        // Android may not let it start again once it stopped.
        if goes_on {
            self.forget();
        } else {
            self.clear();
        }
        self.around.library.set_current(None)?;
        (self.around.played)(id);
        (self.around.changed)();
        if self.state.sleep == Some(Sleep::EpisodeEnd) {
            self.state.sleep = None;
            if let Some(next) = next
                && self.set_now(next)?
            {
                self.around.library.set_current(Some(next))?;
            }
            return Ok(());
        }
        next.map_or(Ok(()), |next| self.play(next, false))
    }

    fn measure(&mut self) {
        let Some(backend) = self.backend.as_ref().filter(|_| self.ready) else {
            return;
        };
        if let Some(position) = backend.position() {
            self.state.position_ms = position;
        }
        if let Some(duration) = backend.duration() {
            self.real_duration_ms = Some(duration);
            self.state.duration_ms = Some(duration);
            self.state.position_ms = self.state.position_ms.min(duration);
        }
    }

    fn save(&mut self) {
        if self.loaded {
            self.save_position();
        }
    }

    fn save_position(&mut self) {
        let Some(id) = self.current() else {
            return;
        };
        self.saved = Instant::now();
        let saved =
            self.around
                .library
                .save_progress(id, self.state.position_ms, self.state.duration_ms);
        if let Err(e) = saved {
            log::error!("could not save the progress: {e:#}");
        }
    }

    fn publish(&self) {
        self.out.send_if_modified(|out| {
            let changed = *out != self.state;
            if changed {
                *out = self.state.clone();
            }
            changed
        });
    }
}

#[cfg(test)]
mod tests;
