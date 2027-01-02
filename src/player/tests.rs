use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use super::*;
use crate::library::tests::{library, subscribe};

#[derive(Default)]
struct Fake {
    loads: Mutex<Vec<(u64, Track)>>,
    position: Mutex<Option<u64>>,
    duration: Mutex<Option<u64>>,
    speed: Mutex<f64>,
    boost_db: Mutex<u8>,
    no_wifi: AtomicBool,
}

impl Backend for Arc<Fake> {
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
    let backend = fake.clone();
    let player = Player::with(
        Surroundings {
            library: library.clone(),
            cover: Box::new(|_| None),
            changed: Box::new(|| {}),
            played: Box::new(|_| {}),
            on_wifi: Box::new({
                let fake = fake.clone();
                move || !fake.no_wifi.load(Ordering::SeqCst)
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

fn with_streaming(name: &str, test: impl FnOnce(&Setup, EpisodeId)) {
    let dir = std::env::temp_dir().join(format!("audiphony-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let s = setup_with(Library::open(&dir).unwrap(), |_, _| {});
    let id = s.ids[0];
    s.player.send(Command::Play(id));
    s.state();
    assert!(s.last_load().1.source.starts_with("http"));
    s.tell(Update::Loaded);
    s.player.send(Command::SeekTo(20_000));
    s.state();
    test(&s, id);
    let _ = std::fs::remove_dir_all(dir);
}

impl Setup {
    fn download(&self, id: EpisodeId) {
        self.library.start_download(id).unwrap();
        self.library.finish_download(id, "mp3", None).unwrap();
        self.player.send(Command::Reload);
        self.state();
    }

    fn loads(&self) -> usize {
        self.fake.loads.lock().unwrap().len()
    }
}

#[test]
fn switches_to_the_file_once_downloaded() {
    with_streaming("switch", |s, id| {
        s.player.send(Command::Sleep(Some(Sleep::EpisodeEnd)));
        s.download(id);
        let (_, track) = s.last_load();
        assert!(!track.source.starts_with("http"));
        assert_eq!(track.start_ms, 20_000);
        s.tell(Update::Loaded);
        s.player.send(Command::Reload);
        let state = s.state();
        assert_eq!(state.status, Status::Playing);
        assert_eq!(state.sleep, Some(Sleep::EpisodeEnd));
        assert_eq!(s.loads(), 2);
    });
}

#[test]
fn switches_to_the_file_when_resumed() {
    with_streaming("resume", |s, id| {
        s.player.send(Command::Toggle);
        s.download(id);
        assert_eq!(s.state().status, Status::Paused);
        assert_eq!(s.loads(), 1);
        s.player.send(Command::Toggle);
        s.state();
        let (_, track) = s.last_load();
        assert!(!track.source.starts_with("http"));
        assert_eq!(track.start_ms, 20_000);
    });
}

#[test]
fn a_bad_file_is_tried_only_once() {
    with_streaming("bad", |s, id| {
        s.download(id);
        s.tell(Update::Failed("broken".into()));
        s.state();
        assert!(s.last_load().1.source.starts_with("http"));
        s.tell(Update::Loaded);
        s.player.send(Command::Reload);
        assert_eq!(s.state().status, Status::Playing);
        assert_eq!(s.loads(), 3);
    });
}

fn asked(s: &Setup) -> Option<(EpisodeId, bool)> {
    s.state().asking.map(|q| (q.episode, q.can_skip))
}

#[test]
fn asks_before_streaming_without_wifi() {
    let s = setup(|_, _| {});
    s.fake.no_wifi.store(true, Ordering::SeqCst);
    s.player.send(Command::PlayFrom(s.ids[0], 5_000));
    assert_eq!(asked(&s), Some((s.ids[0], false)));
    assert_eq!((s.playing(), s.loads()), (None, 0));
    s.player.send(Command::Answer(Answer::Cancel));
    assert_eq!(asked(&s), None);
    s.player.send(Command::PlayFrom(s.ids[0], 5_000));
    s.player.send(Command::Answer(Answer::Stream));
    assert_eq!(s.state().position_ms, 5_000);
    s.tell(Update::Loaded);
    s.player.send(Command::Toggle);
    s.player.send(Command::Toggle);
    let state = s.state();
    assert_eq!((state.status, state.asking), (Status::Playing, None));
    s.player.send(Command::Play(s.ids[1]));
    assert_eq!(asked(&s), Some((s.ids[1], false)));
    assert_eq!(s.playing(), Some(s.ids[0]));
    assert_eq!(s.loads(), 1);
}

#[test]
fn asks_to_go_on_once_wifi_is_gone() {
    let s = setup(|_, _| {});
    s.player.send(Command::Play(s.ids[0]));
    s.state();
    s.tell(Update::Loaded);
    s.player.send(Command::Toggle);
    s.state();
    s.fake.no_wifi.store(true, Ordering::SeqCst);
    s.player.send(Command::Toggle);
    assert_eq!(asked(&s), Some((s.ids[0], false)));
    assert_eq!(s.state().status, Status::Paused);
}

#[test]
fn skips_all_that_is_not_downloaded() {
    let queue = |s: &Setup| {
        s.library.enqueue_all(&s.ids).unwrap();
        s.download(s.ids[2]);
        s.fake.no_wifi.store(true, Ordering::SeqCst);
        s.tell(Update::Ended);
        assert_eq!(asked(s), Some((s.ids[1], true)));
        let state = s.state();
        assert_eq!(state.now.unwrap().episode, s.ids[1]);
        assert_eq!(state.status, Status::Paused);
        assert_eq!(s.loads(), 1);
    };
    for (name, skip) in [
        ("skip", Command::Answer(Answer::Skip)),
        ("next", Command::Next),
    ] {
        with_streaming(name, |s, _| {
            queue(s);
            s.player.send(skip);
            assert_eq!((s.playing(), asked(s)), (Some(s.ids[2]), None));
            assert!(!s.last_load().1.source.starts_with("http"));
            assert!(s.library.queue_ids().contains(&s.ids[1]));
        });
    }
}

#[test]
fn asks_before_streaming_instead_of_a_bad_file() {
    with_streaming("bad-ask", |s, id| {
        s.download(id);
        s.fake.no_wifi.store(true, Ordering::SeqCst);
        s.tell(Update::Failed("broken".into()));
        assert_eq!(asked(s), Some((id, false)));
        assert_eq!(s.loads(), 2);
        s.player.send(Command::Answer(Answer::Stream));
        s.state();
        s.tell(Update::Failed("broken".into()));
        s.state();
        assert!(s.last_load().1.source.starts_with("http"));
    });
}

#[test]
fn never_streams_youtube() {
    let s = setup(|library, ids| {
        let as_page = |episode: &mut Episode| episode.audio[0].is_page = true;
        library.change_episode(ids[1], as_page).unwrap();
        library.enqueue(ids[1], false).unwrap();
        library.enqueue(ids[2], false).unwrap();
    });
    s.player.send(Command::Play(s.ids[0]));
    s.state();
    s.tell(Update::Loaded);
    s.tell(Update::Ended);
    assert_eq!(s.playing(), Some(s.ids[2]));
    assert_eq!(s.library.queue_ids(), [s.ids[1], s.ids[2]]);
    s.player.send(Command::Play(s.ids[1]));
    let state = s.state();
    assert_eq!(state.status, Status::Paused);
    assert!(state.error.is_some());
    assert_eq!(s.fake.loads.lock().unwrap().len(), 2);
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

#[test]
fn marks_ads_only_in_files() {
    with_streaming("mark", |s, id| {
        s.player.send(Command::MarkAd(id));
        assert!(!s.state().from_file);
        s.download(id);
        assert_eq!(s.library.ads(id).unwrap().started_ms, None);
        s.tell(Update::Loaded);
        s.player.send(Command::MarkAd(id));
        s.player.send(Command::MarkAd(s.ids[1]));
        s.player.send(Command::SeekTo(35_000));
        s.player.send(Command::MarkAd(id));
        assert!(s.state().from_file);
        let segment = crate::ads::Segment {
            start_ms: 20_000,
            end_ms: 35_000,
        };
        assert_eq!(s.library.ads(id).unwrap().segments, [segment]);
        s.tell(Update::Failed("broken".into()));
        assert!(!s.state().from_file);
    });
}
