use std::sync::Mutex;

use super::*;
use crate::library::tests::{library, subscribe};

#[derive(Default)]
struct Fake {
    loads: Mutex<Vec<(u64, Track)>>,
    announced: Mutex<Vec<(u64, Track)>>,
    fetched: Mutex<Vec<EpisodeId>>,
    on_wifi: Mutex<bool>,
    position: Mutex<Option<u64>>,
    duration: Mutex<Option<u64>>,
    speed: Mutex<f64>,
    boost_db: Mutex<u8>,
}

impl Backend for Arc<Fake> {
    fn announce(&self, ticket: u64, track: Track) {
        self.announced.lock().unwrap().push((ticket, track));
    }
    fn load(&self, ticket: u64, track: Track) {
        *self.position.lock().unwrap() = Some(track.start_ms);
        self.loads.lock().unwrap().push((ticket, track));
    }
    fn pause(&self, _: bool) {}
    fn seek(&self, ms: u64) {
        *self.position.lock().unwrap() = Some(ms);
    }
    fn set_speed(&self, speed: f64) {
        *self.speed.lock().unwrap() = speed;
    }
    fn set_boost(&self, db: u8) {
        *self.boost_db.lock().unwrap() = db;
    }
    fn stop(&self) {}
    fn position(&self) -> Option<u64> {
        *self.position.lock().unwrap()
    }
    fn duration(&self) -> Option<u64> {
        *self.duration.lock().unwrap()
    }
}

struct Setup {
    library: Arc<Library>,
    podcast: PodcastId,
    ids: Vec<EpisodeId>,
    fake: Arc<Fake>,
    player: Player,
}

fn setup(prepare: impl FnOnce(&Library, &[EpisodeId])) -> Setup {
    setup_with(library(), prepare)
}

fn setup_with(library: Library, prepare: impl FnOnce(&Library, &[EpisodeId])) -> Setup {
    let library = Arc::new(library);
    let (podcast, ids) = subscribe(&library, &["a", "b", "c"]);
    prepare(&library, &ids);
    let fake = Arc::new(Fake::default());
    let (tx, rx) = mpsc::channel();
    let (backend, network) = (fake.clone(), fake.clone());
    let player = Player::with(
        Surroundings {
            library: library.clone(),
            cover: Box::new(|_| None),
            changed: Box::new(|| {}),
            played: Box::new(|_| {}),
            fetch: Box::new(move |id| {
                let on_wifi = *network.on_wifi.lock().unwrap();
                if on_wifi {
                    network.fetched.lock().unwrap().push(id);
                }
                on_wifi
            }),
        },
        Box::new(move || Ok(Box::new(backend.clone()))),
        tx,
        rx,
    );
    Setup {
        library,
        podcast,
        ids,
        fake,
        player,
    }
}

impl Setup {
    /// The state once everything sent so far is handled.
    fn state(&self) -> PlayerState {
        let (tx, rx) = mpsc::channel();
        self.player.send(Command::Sync(tx));
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        self.player.state().borrow().clone()
    }

    fn last_load(&self) -> (u64, Track) {
        self.fake.loads.lock().unwrap().last().unwrap().clone()
    }

    fn tell(&self, update: Update) {
        let (ticket, _) = self.last_load();
        self.player.send(Command::Update(ticket, update));
    }

    fn playing(&self) -> Option<EpisodeId> {
        self.state().now.map(|now| now.episode)
    }

    fn position(&self, id: EpisodeId) -> u64 {
        self.library
            .episode(id)
            .unwrap()
            .unwrap()
            .episode
            .position_ms
    }
}

#[test]
fn goes_on_with_the_queue() {
    let s = setup(|library, ids| library.enqueue(ids[1], false).unwrap());
    s.player.send(Command::Play(s.ids[0]));
    assert_eq!(s.state().status, Status::Loading);
    s.tell(Update::Loaded);
    assert_eq!(s.state().status, Status::Playing);
    s.tell(Update::Ended);
    assert_eq!(s.playing(), Some(s.ids[1]));
    assert!(s.library.episode(s.ids[0]).unwrap().unwrap().episode.played);
    assert_eq!(s.library.queue_ids(), [s.ids[1]]);
    s.tell(Update::Loaded);
    s.tell(Update::Ended);
    assert_eq!(s.state().status, Status::Idle);
    assert_eq!(s.library.current(), None);
    assert!(s.library.queue_ids().is_empty());
}

#[test]
fn goes_on_from_any_place_of_the_queue() {
    let s = setup(|library, ids| library.enqueue_all(ids).unwrap());
    let [a, b, c] = s.ids[..] else {
        panic!("not three");
    };
    s.player.send(Command::Play(b));
    assert_eq!(s.playing(), Some(b));
    assert_eq!(s.library.queue_ids(), [a, b, c]);
    s.library.enqueue(a, true).unwrap();
    s.library.enqueue(b, true).unwrap();
    assert_eq!(s.library.queue_ids(), [b, a, c]);
    s.library.move_in_queue(a, 0).unwrap();
    s.tell(Update::Loaded);
    s.tell(Update::Ended);
    assert_eq!(s.playing(), Some(c));
    assert_eq!(s.library.queue_ids(), [a, c]);
    s.player.send(Command::Next);
    assert_eq!(s.playing(), Some(c));
    s.tell(Update::Loaded);
    s.tell(Update::Ended);
    assert_eq!(s.playing(), None);
    assert_eq!(s.library.queue_ids(), [a]);

    s.library.enqueue_all(&[b, c]).unwrap();
    s.player.send(Command::Play(a));
    s.player.send(Command::Next);
    assert_eq!(s.playing(), Some(b));
    assert_eq!(s.library.queue_ids(), [a, b, c]);
    s.player.send(Command::Sleep(Some(Sleep::EpisodeEnd)));
    s.tell(Update::Loaded);
    s.tell(Update::Ended);
    let state = s.state();
    assert_eq!((state.status, s.playing()), (Status::Paused, Some(c)));
    assert_eq!(s.library.queue_ids(), [a, c]);
}

#[test]
fn played_episodes_can_stay_in_the_queue() {
    let s = setup(|library, ids| {
        library.enqueue_all(ids).unwrap();
        library
            .change_settings(|s| s.unqueue_played = false)
            .unwrap();
    });
    let [a, b, c] = s.ids[..] else {
        panic!("not three");
    };
    let end = || {
        s.state();
        s.tell(Update::Loaded);
        s.tell(Update::Ended);
    };
    s.player.send(Command::Play(b));
    end();
    assert_eq!(s.playing(), Some(c));
    assert_eq!(s.library.queue_ids(), [a, b, c]);
    assert!(s.library.episode(b).unwrap().unwrap().episode.played);
    s.player.send(Command::Play(a));
    end();
    assert_eq!(s.playing(), Some(c));
    end();
    assert_eq!(s.playing(), None);
    s.player.send(Command::Toggle);
    assert_eq!(s.playing(), None);
    assert_eq!(s.library.queue_ids(), [a, b, c]);
}

#[test]
fn downloads_before_playing() {
    let dir = std::env::temp_dir().join(format!("audiphony-player-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let s = setup_with(Library::open(&dir).unwrap(), |library, ids| {
        library.enqueue(ids[1], false).unwrap();
    });
    let [a, b, c] = s.ids[..] else { panic!() };
    *s.fake.on_wifi.lock().unwrap() = true;
    s.library.start_download(a).unwrap();
    s.player.send(Command::Play(a));
    let state = s.state();
    assert!(state.downloading && state.status == Status::Loading);
    assert_eq!(*s.fake.fetched.lock().unwrap(), [a, b]);
    assert_eq!(s.fake.announced.lock().unwrap().len(), 1);
    s.player.send(Command::SeekTo(20_000));
    s.player.send(Command::Reload);
    assert!(s.state().downloading);
    assert_eq!(s.fake.fetched.lock().unwrap().len(), 2);

    s.library.finish_download(a, "mp3").unwrap();
    s.player.send(Command::Reload);
    let state = s.state();
    assert!(!state.downloading && !state.streaming);
    let (_, track) = s.last_load();
    assert!(!track.source.starts_with("http"));
    assert_eq!(track.start_ms, 20_000);

    s.library.start_download(c).unwrap();
    s.player.send(Command::Play(c));
    s.player.send(Command::Toggle);
    let state = s.state();
    assert_eq!((state.status, state.downloading), (Status::Paused, false));
    s.library.finish_download(c, "mp3").unwrap();
    s.player.send(Command::Reload);
    assert_eq!(s.state().status, Status::Paused);
    assert_eq!(s.fake.loads.lock().unwrap().len(), 1);

    s.library.start_download(b).unwrap();
    s.player.send(Command::Play(b));
    s.library.fail_download(b, "refused".into());
    s.player.send(Command::Reload);
    let state = s.state();
    assert_eq!(
        (state.status, state.error.as_deref()),
        (Status::Paused, Some("refused"))
    );
    s.player.send(Command::Stream(b));
    assert!(s.state().streaming);
    assert!(s.last_load().1.source.starts_with("http"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn never_streams_videos() {
    let s = setup(|library, ids| {
        let as_page = |episode: &mut Episode| episode.audio[0].is_page = true;
        library.change_episode(ids[0], as_page).unwrap();
        library.change_settings(|s| s.stream = true).unwrap();
    });
    s.player.send(Command::Stream(s.ids[0]));
    let state = s.state();
    assert_eq!(state.status, Status::Paused);
    assert!(state.error.is_some());
    *s.fake.on_wifi.lock().unwrap() = true;
    s.player.send(Command::Toggle);
    assert!(s.state().downloading);
    assert!(s.fake.loads.lock().unwrap().is_empty());
}

#[test]
fn a_cut_stream_is_not_the_end() {
    let s = setup(|_, _| {});
    *s.fake.duration.lock().unwrap() = Some(3_600_000);
    s.player.send(Command::Play(s.ids[0]));
    s.state();
    s.tell(Update::Loaded);
    s.player.send(Command::SeekTo(100_000));
    s.state();
    s.tell(Update::Ended);
    let state = s.state();
    assert_eq!(state.status, Status::Paused);
    assert!(state.error.is_some());
    assert_eq!(s.position(s.ids[0]), 100_000);
    s.player.send(Command::Toggle);
    s.state();
    assert_eq!(s.last_load().1.start_ms, 100_000);
}

#[test]
fn restores_where_it_was_left() {
    let s = setup(|library, ids| {
        library.save_progress(ids[2], 42_000, None).unwrap();
        library.set_current(Some(ids[2])).unwrap();
    });
    let state = s.state();
    assert_eq!((state.status, state.position_ms), (Status::Paused, 42_000));
    assert!(s.fake.loads.lock().unwrap().is_empty());
    s.player.send(Command::Back);
    s.player.send(Command::Toggle);
    s.state();
    assert_eq!(s.last_load().1.start_ms, 27_000);
}

#[test]
fn speeds_follow_the_podcast_then_the_global_one() {
    let s = setup(|library, _| library.set_speed(150).unwrap());
    s.player.send(Command::Play(s.ids[0]));
    s.state();
    assert_eq!(s.last_load().1.speed, 1.5);
    s.library.set_podcast_speed(s.podcast, Some(200)).unwrap();
    s.player.send(Command::Reload);
    assert_eq!(s.state().speed, 200);
    assert_eq!(*s.fake.speed.lock().unwrap(), 2.);
}

#[test]
fn forgets_a_removed_episode() {
    let s = setup(|_, _| {});
    s.player.send(Command::Play(s.ids[0]));
    s.state();
    s.library.remove_podcast(s.podcast).unwrap();
    s.player.send(Command::Reload);
    assert_eq!(s.state().status, Status::Idle);
}

#[test]
fn sleeps_at_the_end_of_the_episode() {
    let s = setup(|library, ids| library.enqueue(ids[1], false).unwrap());
    s.player.send(Command::Sleep(Some(Sleep::EpisodeEnd)));
    s.player.send(Command::Play(s.ids[0]));
    s.state();
    s.tell(Update::Loaded);
    s.tell(Update::Ended);
    let state = s.state();
    assert_eq!((state.status, state.sleep), (Status::Paused, None));
    assert_eq!(s.fake.loads.lock().unwrap().len(), 1);
    assert_eq!(s.library.queue_ids(), [s.ids[1]]);
    s.player.send(Command::Toggle);
    assert_eq!(s.playing(), Some(s.ids[1]));
}

#[test]
fn sleeps_after_a_while_of_playing() {
    let s = setup(|_, _| {});
    s.player.send(Command::Sleep(Some(Sleep::After(700))));
    s.player.send(Command::Play(s.ids[0]));
    s.state();
    assert_eq!(s.state().sleep, Some(Sleep::After(700)));
    s.tell(Update::Loaded);
    assert_eq!(s.state().status, Status::Playing);
    std::thread::sleep(Duration::from_millis(1_300));
    let state = s.state();
    assert_eq!((state.status, state.sleep), (Status::Paused, None));
}

#[test]
fn leaving_near_the_end_counts_as_played() {
    let s = setup(|_, _| {});
    *s.fake.duration.lock().unwrap() = Some(600_000);
    let leave_at = |id, ms| {
        s.player.send(Command::Play(id));
        s.state();
        s.tell(Update::Loaded);
        s.player.send(Command::SeekTo(ms));
        s.state();
        s.player.send(Command::Stop);
        s.state();
        s.library.episode(id).unwrap().unwrap().episode.played
    };
    assert!(!leave_at(s.ids[0], 500_000));
    assert!(leave_at(s.ids[1], 580_000));
    s.library
        .change_settings(|settings| settings.played_left_secs = 0)
        .unwrap();
    assert!(!leave_at(s.ids[2], 599_000));
}

#[test]
fn goes_back_a_little_after_a_long_pause() {
    let s = setup(|library, ids| {
        library.save_progress(ids[0], 100_000, None).unwrap();
        library
            .change_episode(ids[0], |episode| episode.listened_at -= 7_200)
            .unwrap();
        library.save_progress(ids[1], 100_000, None).unwrap();
    });
    s.player.send(Command::Play(s.ids[0]));
    s.state();
    assert_eq!(s.last_load().1.start_ms, 90_000);
    s.player.send(Command::Play(s.ids[1]));
    s.state();
    assert_eq!(s.last_load().1.start_ms, 100_000);
}

#[test]
fn boosts_the_podcasts_that_ask_for_it() {
    let s = setup(|_, _| {});
    s.player.send(Command::Play(s.ids[0]));
    s.state();
    s.library
        .change_podcast(s.podcast, |p| p.boost_db = 6)
        .unwrap();
    s.player.send(Command::Reload);
    s.state();
    assert_eq!(*s.fake.boost_db.lock().unwrap(), 6);
}
