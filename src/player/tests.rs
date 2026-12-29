use std::sync::Mutex;

use super::*;
use crate::library::tests::{library, subscribe};

#[derive(Default)]
struct Fake {
    loads: Mutex<Vec<(u64, Track)>>,
    position: Mutex<Option<u64>>,
    duration: Mutex<Option<u64>>,
    speed: Mutex<f64>,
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
    let library = Arc::new(library());
    let (podcast, ids) = subscribe(&library, &["a", "b", "c"]);
    prepare(&library, &ids);
    let fake = Arc::new(Fake::default());
    let (tx, rx) = mpsc::channel();
    let backend = fake.clone();
    let player = Player::with(
        Surroundings {
            library: library.clone(),
            audio_dir: "/nowhere".into(),
            cover: Box::new(|_| None),
            changed: Box::new(|| {}),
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
        let mut state = self.player.state();
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(5));
            if !state.has_changed().unwrap_or(false) {
                break;
            }
            state.mark_unchanged();
        }
        std::thread::sleep(Duration::from_millis(20));
        state.borrow_and_update().clone()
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
        self.library.episode(id).unwrap().unwrap().position_ms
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
    assert!(s.library.episode(s.ids[0]).unwrap().unwrap().played);
    assert!(s.library.queue_ids().unwrap().is_empty());
    s.tell(Update::Loaded);
    s.tell(Update::Ended);
    assert_eq!(s.state().status, Status::Idle);
    assert_eq!(s.library.current().unwrap(), None);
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
    s.player.send(Command::SeekBy(-2_000));
    s.player.send(Command::Toggle);
    s.state();
    assert_eq!(s.last_load().1.start_ms, 40_000);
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
