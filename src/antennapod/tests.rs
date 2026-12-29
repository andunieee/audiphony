use super::*;
use crate::library::tests::{library, subscribe};

fn temp(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("podmaster-{name}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
fn goes_there_and_back() {
    let ours = library();
    let (podcast, ids) = subscribe(&ours, &["a", "b", "c", "d"]);
    ours.change_podcast(podcast, |p| {
        p.speed = Some(210);
        p.boost_db = 8;
        p.arrivals = Arrivals::Queue;
        p.delete_played = Some(false);
        p.sort = Sort::Longest;
        p.checked_at = 1_000;
        p.added_at = 1_000;
    })
    .unwrap();
    ours.save_progress(ids[0], 5_000, Some(61_000)).unwrap();
    ours.finish(ids[1]).unwrap();
    ours.change_episode(ids[2], |e| {
        e.favorite = true;
        e.seen = false;
        e.chapters_url = Some("https://a.com/c.json".into());
        e.chapters = vec![Chapter {
            start_ms: 3_000,
            title: "It's \"one\"".into(),
        }];
    })
    .unwrap();
    ours.extend_queue(vec![ids[3], ids[0]]).unwrap();
    let hidden = blank_podcast(Source::Rss {
        url: "https://me:pass%20word@b.com/feed".into(),
    });
    ours.take_in(
        Podcast {
            title: "Hidden".into(),
            archived: true,
            updates: false,
            checked_at: 7,
            added_at: 7,
            ..hidden
        },
        vec![],
    )
    .unwrap();
    let nostr = blank_podcast(Source::Nostr {
        pubkey: "ab".into(),
        relays: vec![],
    });
    ours.take_in(nostr, vec![]).unwrap();

    let file = temp("there");
    let report = export(&ours, &file).unwrap();
    assert_eq!((report.podcasts, report.episodes, report.queued), (2, 4, 2));
    assert_eq!(report.left_out.len(), 1);
    assert!(export(&ours, &file).is_err());

    let back = library();
    let report = import(&file, &back).unwrap();
    assert_eq!((report.podcasts, report.episodes), (2, 4));
    let known = |library: &Library| -> Vec<_> {
        let podcasts = library.podcasts().unwrap().into_iter();
        podcasts
            .filter(|p| !matches!(p.podcast.source, Source::Nostr { .. }))
            .map(|view| {
                let episodes = library.episodes_of(view.podcast.id).unwrap().into_iter();
                let episodes: Vec<_> = episodes
                    .map(|view| {
                        let note = library.note(view.episode.id).unwrap().unwrap();
                        let place = library.queue_ids();
                        let place = place.iter().position(|id| *id == view.episode.id);
                        let episode = Episode {
                            id: EpisodeId(0),
                            podcast: PodcastId(0),
                            duration_ms: view.duration_ms,
                            real_duration_ms: None,
                            audio: vec![Audio {
                                mime: None,
                                ..view.episode.audio[0].clone()
                            }],
                            ..view.episode
                        };
                        (episode, note.text, place)
                    })
                    .collect();
                let podcast = Podcast {
                    id: PodcastId(0),
                    synced: Synced::Never,
                    ..view.podcast
                };
                (podcast, episodes)
            })
            .collect()
    };
    assert_eq!(known(&ours), known(&back));

    back.save_progress(back.queue_ids()[0], 9_000, None)
        .unwrap();
    let before = known(&back);
    import(&file, &back).unwrap();
    assert_eq!(known(&back), before);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn reads_old_versions_and_refuses_others() {
    let file = temp("old");
    let db = Connection::open(&file).unwrap();
    db.execute_batch(
        "CREATE TABLE Feeds (id INTEGER PRIMARY KEY, title TEXT, download_url TEXT);
         CREATE TABLE FeedItems (id INTEGER PRIMARY KEY, title TEXT, pubDate INTEGER, read INTEGER, feed INTEGER);
         CREATE TABLE FeedMedia (id INTEGER PRIMARY KEY, download_url TEXT, position INTEGER, feeditem INTEGER);
         CREATE TABLE Queue (id INTEGER PRIMARY KEY, feeditem INTEGER, feed INTEGER);",
    )
    .unwrap();
    let library = library();
    assert!(import(&file, &library).is_err());
    db.execute_batch(
        "CREATE TABLE SimpleChapters (id INTEGER PRIMARY KEY, title TEXT, start INTEGER, feeditem INTEGER);
         INSERT INTO Feeds VALUES (3, 'Show', 'https://a.com/feed'), (4, 'Bad', 'nonsense');
         INSERT INTO FeedItems VALUES (8, 'One', 5000, 0, 3), (9, 'No audio', 5000, 0, 3);
         INSERT INTO FeedMedia VALUES (1, 'https://a.com/1.mp3', 700, 8);",
    )
    .unwrap();
    let report = import(&file, &library).unwrap();
    assert_eq!((report.podcasts, report.episodes), (1, 1));
    assert_eq!(report.left_out[0].0, "Bad");
    let podcast = library.podcasts().unwrap().remove(0).podcast;
    assert!(!podcast.is_partial());
    assert!(
        podcast.updates
            && !podcast.archived
            && podcast.arrivals == Arrivals::Inbox
            && podcast.speed.is_none()
    );
    let episode = library.episodes_of(podcast.id).unwrap().remove(0).episode;
    assert_eq!(
        (&*episode.guid, episode.published, episode.position_ms),
        ("https://a.com/1.mp3", 5, 700)
    );
    std::fs::remove_file(file).unwrap();
}
