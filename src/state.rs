use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::PathBuf,
    sync::Mutex,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::store::EpisodeId;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Percent.
    pub speed: u16,
    /// To switch between while playing, from the slowest.
    pub speed_presets: Vec<u16>,
    pub back_secs: u16,
    pub forward_secs: u16,
    /// Go back a little when resuming after a while.
    pub rewind: bool,
    /// An episode left this close to its end counts as played.
    pub played_left_secs: u16,
    pub delete_played: bool,
    /// Or else they stay in it, marked as played.
    pub unqueue_played: bool,
    pub notify: bool,
    /// Whether episodes can be favorites.
    pub favorite_episodes: bool,
    pub swipes: Swipes,
    pub accent: Accent,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            speed: 100,
            speed_presets: vec![100, 125, 150, 200],
            back_secs: 15,
            forward_secs: 30,
            rewind: true,
            played_left_secs: 30,
            delete_played: false,
            unqueue_played: true,
            notify: true,
            favorite_episodes: false,
            swipes: Swipes::default(),
            accent: Accent::default(),
        }
    }
}

/// The color of the app. Android has an icon for each, by these names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Accent {
    Pink,
    Purple,
    Blue,
    Teal,
    Green,
    #[default]
    #[serde(other)]
    Orange,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub settings: Settings,
    pub queue: Vec<EpisodeId>,
    /// What the player was left at.
    pub current: Option<EpisodeId>,
    /// A random number that tells this device from others.
    pub device: Option<u64>,
    /// Signs the reports of ads, in hex.
    pub nostr_key: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum SwipeAction {
    /// Adds to the queue, or removes.
    Queue,
    PlayNext,
    PlayLast,
    Play,
    /// Downloads, or deletes the download.
    Download,
    Played,
    Seen,
    Favorite,
    Hide,
    Select,
    #[serde(other)]
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Swipe {
    pub left: SwipeAction,
    pub right: SwipeAction,
}

/// What swiping an episode does in each list.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Swipes {
    pub inbox: Swipe,
    pub podcast: Swipe,
    pub episodes: Swipe,
    pub queue: Swipe,
    pub downloads: Swipe,
    pub history: Swipe,
}

impl Default for Swipes {
    fn default() -> Self {
        let swipe = |right, left| Swipe { left, right };
        Self {
            inbox: swipe(SwipeAction::Queue, SwipeAction::Seen),
            podcast: swipe(SwipeAction::Queue, SwipeAction::Played),
            episodes: swipe(SwipeAction::Queue, SwipeAction::Played),
            queue: swipe(SwipeAction::PlayNext, SwipeAction::Queue),
            downloads: swipe(SwipeAction::Queue, SwipeAction::Download),
            history: swipe(SwipeAction::Queue, SwipeAction::Played),
        }
    }
}

/// The state, in memory and in a file.
#[derive(Default)]
pub struct StateFile {
    path: PathBuf,
    state: Mutex<State>,
}

impl StateFile {
    pub fn open(path: PathBuf) -> Result<Self> {
        let state = match fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).or_else(|e| {
                log::error!("the state is broken, starting with a new one: {e}");
                fs::rename(&path, path.with_extension("json.broken"))?;
                anyhow::Ok(State::default())
            })?,
            Err(e) if e.kind() == ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e).context("Could not read the state"),
        };
        let state = Mutex::new(state);
        Ok(Self { path, state })
    }

    pub fn read<T>(&self, read: impl FnOnce(&State) -> T) -> T {
        read(&self.state.lock().unwrap())
    }

    pub fn change(&self, change: impl FnOnce(&mut State)) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let mut new = state.clone();
        change(&mut new);
        if new != *state {
            self.save(&new).context("Could not save the state")?;
            *state = new;
        }
        Ok(())
    }

    fn save(&self, state: &State) -> Result<()> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        let new = self.path.with_extension("json.new");
        let mut file = File::create(&new)?;
        file.write_all(&serde_json::to_vec_pretty(state)?)?;
        file.sync_all()?;
        fs::rename(new, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_and_recovers() {
        let dir = std::env::temp_dir().join(format!("audiphony-state-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let open = || StateFile::open(path.clone()).unwrap();
        open()
            .change(|s| {
                s.queue = vec![EpisodeId(3), EpisodeId(1)];
                s.settings.speed = 150;
            })
            .unwrap();
        open().read(|s| assert_eq!((s.queue.len(), s.settings.speed), (2, 150)));

        fs::write(&path, r#"{"settings":{"speed":120},"other":1}"#).unwrap();
        open().read(|s| assert_eq!((s.settings.speed, s.settings.back_secs), (120, 15)));

        let swipes = r#"{"settings":{"swipes":{"inbox":{"left":"Later","right":"Play"}}}}"#;
        fs::write(&path, swipes).unwrap();
        open().read(|s| {
            let swipes = s.settings.swipes;
            assert_eq!(swipes.inbox.left, SwipeAction::Nothing);
            assert_eq!(swipes.inbox.right, SwipeAction::Play);
            assert_eq!(swipes.queue, Swipes::default().queue);
        });

        fs::write(&path, "{").unwrap();
        open().read(|s| assert_eq!(*s, State::default()));
        assert!(dir.join("state.json.broken").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
