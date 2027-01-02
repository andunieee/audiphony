use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Mutex,
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result};

use crate::{ads::Ads, library::now, store::EpisodeId};

const PART: &str = "part";
const TAG: &str = "tag";
/// Marks a part to be fetched only on Wi-Fi.
const WIFI: &str = "wifi";
/// The ads marked in a file, kept beside it as other copies can have others.
const ADS: &str = "ads";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadState {
    /// For Wi-Fi.
    Waiting,
    Pending,
    Done,
    Failed {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub state: DownloadState,
    /// Ends in `.part` until it is done.
    pub file: PathBuf,
    pub size: u64,
    pub at: u64,
}

/// The files of episodes. They are the only record of what was downloaded.
pub struct Downloads {
    dir: PathBuf,
    known: Mutex<HashMap<EpisodeId, Download>>,
}

/// The name of the files of an episode, without an extension.
pub fn name_of(podcast_key: &str, guid: &str) -> String {
    let bytes = podcast_key.bytes().chain([0]).chain(guid.bytes());
    let hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

pub fn tag_of(part: &Path) -> PathBuf {
    part.with_extension(TAG)
}

fn wifi_mark_of(part: &Path) -> PathBuf {
    part.with_extension(WIFI)
}

fn ads_of(file: &Path) -> PathBuf {
    file.with_extension(ADS)
}

impl Downloads {
    #[cfg(test)]
    pub fn nowhere() -> Self {
        Self {
            dir: "/nowhere".into(),
            known: Mutex::default(),
        }
    }

    /// `episodes` gives those there are by the names of their files.
    pub fn open(
        dir: PathBuf,
        episodes: impl FnOnce() -> Result<HashMap<String, EpisodeId>>,
    ) -> Result<Self> {
        fs::create_dir_all(&dir)?;
        let files = fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
        let mut known = HashMap::<_, Download>::new();
        let episodes = if files.is_empty() {
            HashMap::new()
        } else {
            episodes()?
        };
        for file in files {
            let path = file.path();
            let text = |part: Option<&std::ffi::OsStr>| Some(part?.to_str()?.to_owned());
            let (Some(name), Some(extension)) = (text(path.file_stem()), text(path.extension()))
            else {
                continue;
            };
            if [TAG, WIFI, ADS].contains(&extension.as_str()) {
                continue;
            }
            let Some(id) = episodes.get(&name) else {
                log::warn!("{} is of no episode", path.display());
                continue;
            };
            let state = if extension != PART {
                DownloadState::Done
            } else if wifi_mark_of(&path).exists() {
                DownloadState::Waiting
            } else {
                DownloadState::Pending
            };
            if known.get(id).is_none_or(|k| k.state != DownloadState::Done) {
                known.insert(*id, found(path, state)?);
            }
        }
        let known = Mutex::new(known);
        Ok(Self { dir, known })
    }

    pub fn get(&self, id: EpisodeId) -> Option<Download> {
        self.known.lock().unwrap().get(&id).cloned()
    }

    /// The latest first.
    pub fn ids(&self) -> Vec<EpisodeId> {
        let known = self.known.lock().unwrap();
        let mut ids: Vec<_> = known.iter().map(|(id, d)| (d.at, *id)).collect();
        ids.sort();
        ids.into_iter().rev().map(|(_, id)| id).collect()
    }

    pub fn pending(&self) -> Vec<EpisodeId> {
        let known = self.known.lock().unwrap();
        let pending = known
            .iter()
            .filter(|(_, d)| d.state == DownloadState::Pending);
        pending.map(|(id, _)| *id).collect()
    }

    /// Makes those that wait for Wi-Fi pending, and gives them, the oldest first.
    pub fn resume_waiting(&self) -> Vec<EpisodeId> {
        let mut known = self.known.lock().unwrap();
        let mut waiting = vec![];
        for (id, download) in known.iter_mut() {
            if download.state == DownloadState::Waiting {
                download.state = DownloadState::Pending;
                waiting.push((download.at, *id));
            }
        }
        waiting.sort();
        waiting.into_iter().map(|(_, id)| id).collect()
    }

    /// Makes a pending download wait for Wi-Fi again, if it is only for that.
    pub fn hold(&self, id: EpisodeId) -> bool {
        let mut known = self.known.lock().unwrap();
        let held = known
            .get_mut(&id)
            .filter(|d| d.state == DownloadState::Pending && wifi_mark_of(&d.file).exists());
        held.map(|d| d.state = DownloadState::Waiting).is_some()
    }

    /// Leaves an empty file for it, so that it goes on after a restart.
    pub fn start(&self, id: EpisodeId, name: &str, on_wifi_only: bool) -> Result<()> {
        let file = self.dir.join(name).with_extension(PART);
        let mut known = self.known.lock().unwrap();
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .context("Could not keep the download")?;
        let mark = wifi_mark_of(&file);
        let state = if on_wifi_only {
            fs::write(mark, "").context("Could not keep the download")?;
            DownloadState::Waiting
        } else {
            remove_if_there(&mark).context("Could not start the download")?;
            DownloadState::Pending
        };
        let download = Download {
            state,
            file,
            size: 0,
            at: now(),
        };
        known.insert(id, download);
        Ok(())
    }

    /// Makes a file that is complete the download, and gives its size.
    pub fn finish(
        &self,
        id: EpisodeId,
        name: &str,
        extension: &str,
        from: Option<String>,
    ) -> Result<u64> {
        let mut known = self.known.lock().unwrap();
        let download = known.get_mut(&id).context("The download was cancelled")?;
        let file = self.dir.join(name).with_extension(extension);
        fs::rename(&download.file, &file).context("Could not keep the file")?;
        let _ = fs::remove_file(tag_of(&download.file));
        let _ = fs::remove_file(wifi_mark_of(&download.file));
        remove_if_there(&ads_of(&file))?;
        if from.is_some() {
            let ads = Ads {
                url: from,
                ..Ads::default()
            };
            write_ads(&file, &ads)?;
        }
        *download = found(file, DownloadState::Done)?;
        Ok(download.size)
    }

    pub fn fail(&self, id: EpisodeId, reason: String) {
        if let Some(download) = self.known.lock().unwrap().get_mut(&id)
            && download.state == DownloadState::Pending
        {
            download.state = DownloadState::Failed { reason };
        }
    }

    pub fn ads(&self, id: EpisodeId) -> Result<Ads> {
        let known = self.known.lock().unwrap();
        let done = known.get(&id).filter(|d| d.state == DownloadState::Done);
        done.map_or_else(|| Ok(Ads::default()), |d| read_ads(&d.file))
    }

    pub fn change_ads(&self, id: EpisodeId, change: impl FnOnce(&mut Ads)) -> Result<()> {
        let known = self.known.lock().unwrap();
        let done = known.get(&id).filter(|d| d.state == DownloadState::Done);
        let file = &done.context("The episode is not downloaded")?.file;
        let mut ads = read_ads(file)?;
        change(&mut ads);
        write_ads(file, &ads)
    }

    /// Follows an episode whose guid changed. One still on its way gets its name at the end.
    pub fn rename(&self, id: EpisodeId, name: &str) -> Result<()> {
        let mut known = self.known.lock().unwrap();
        let Some(download) = known.get_mut(&id) else {
            return Ok(());
        };
        if download.state == DownloadState::Pending {
            return Ok(());
        }
        let extension = download.file.extension().unwrap_or_default();
        let file = self.dir.join(name).with_extension(extension);
        fs::rename(&download.file, &file)?;
        let _ = fs::rename(tag_of(&download.file), tag_of(&file));
        let _ = fs::rename(wifi_mark_of(&download.file), wifi_mark_of(&file));
        let _ = fs::rename(ads_of(&download.file), ads_of(&file));
        download.file = file;
        Ok(())
    }

    pub fn remove(&self, id: EpisodeId) -> Result<()> {
        let mut known = self.known.lock().unwrap();
        if let Some(download) = known.get(&id) {
            let _ = fs::remove_file(tag_of(&download.file));
            let _ = fs::remove_file(wifi_mark_of(&download.file));
            let _ = fs::remove_file(ads_of(&download.file));
            remove_if_there(&download.file).context("Could not delete the download")?;
            known.remove(&id);
        }
        Ok(())
    }
}

fn read_ads(file: &Path) -> Result<Ads> {
    match fs::read(ads_of(file)) {
        Ok(json) => Ok(serde_json::from_slice(&json).unwrap_or_else(|e| {
            log::error!("the ads of {} are broken: {e}", file.display());
            Ads::default()
        })),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Ads::default()),
        Err(e) => Err(e).context("Could not read the ads"),
    }
}

fn write_ads(file: &Path, ads: &Ads) -> Result<()> {
    fs::write(ads_of(file), serde_json::to_vec(ads)?).context("Could not keep the ads")
}

fn remove_if_there(file: &Path) -> std::io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn found(file: PathBuf, state: DownloadState) -> Result<Download> {
    let meta = fs::metadata(&file)?;
    let at = meta.modified()?.duration_since(UNIX_EPOCH);
    Ok(Download {
        state,
        file,
        size: meta.len(),
        at: at.map_or(0, |at| at.as_secs()),
    })
}
