//! Against relays on this machine.

use std::sync::{Arc, Mutex};

use ritualistic::{
    EventTemplate, SecretKey,
    server::{CustomRelay, RelayInternals, serve},
};

use super::*;

const PUBKEY: &str = "3bf0c63fcb93463407af97a5e5ee64fa883d107ef9e558472c4eb9aaaefa459d";

#[derive(Clone, Default)]
pub struct Relay {
    events: Arc<Mutex<Vec<Event>>>,
    asked: Arc<Mutex<Vec<Filter>>>,
}

impl CustomRelay for Relay {
    fn handle_event(&mut self, event: &Event) -> Result<(), String> {
        self.events.lock().unwrap().push(event.clone());
        Ok(())
    }

    fn handle_request(&mut self, filter: &Filter) -> Result<Vec<Event>, String> {
        self.asked.lock().unwrap().push(filter.clone());
        let mut events = self.events.lock().unwrap().clone();
        events.retain(|event| filter.matches(event));
        events.sort_by_key(|event| std::cmp::Reverse(event.created_at));
        events.truncate(filter.limit.unwrap_or(100).min(100));
        Ok(events)
    }
}

impl Relay {
    pub async fn start() -> (Self, String) {
        let relay = Self::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let internals = Arc::new(RelayInternals {
            info: Default::default(),
            custom_relay: Box::new(tokio::sync::Mutex::new(relay.clone())),
        });
        tokio::spawn(serve(internals, listener));
        (relay, url)
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    pub fn add(
        &self,
        key: &SecretKey,
        kind: Kind,
        at: u32,
        tags: &[&[&str]],
        content: &str,
    ) -> Event {
        let tags = tags
            .iter()
            .map(|tag| tag.iter().map(|s| s.to_string()).collect());
        let template = EventTemplate {
            created_at: Timestamp(at),
            kind,
            tags: tags.collect::<Vec<Vec<String>>>().into(),
            content: content.into(),
        };
        let event = template.finalize(key);
        self.events.lock().unwrap().push(event.clone());
        event
    }

    pub fn add_episode(&self, key: &SecretKey, at: u32) -> Event {
        let audio = format!("https://a.com/{at}.mp3");
        let tags: [&[&str]; 2] = [&["title", &at.to_string()], &["audio", &audio]];
        self.add(key, EPISODE, at, &tags, "")
    }
}

async fn fetch(nostr: &Nostr, key: &SecretKey, known: &Synced) -> Result<(Feed, Synced)> {
    match nostr.fetch(&key.pubkey().to_hex(), &[], known).await? {
        Fetched::Feed(feed, synced) => Ok((feed, synced)),
        Fetched::NotModified => bail!("nothing"),
    }
}

fn titles(feed: &Feed) -> Vec<&str> {
    feed.episodes.iter().map(|e| e.title.as_str()).collect()
}

#[tokio::test]
async fn reads_the_outbox_relays() {
    let (indexer, indexer_url) = Relay::start().await;
    let (outbox, outbox_url) = Relay::start().await;
    let (inbox, inbox_url) = Relay::start().await;
    let nostr = Nostr::with(vec![indexer_url]);
    let (key, host, stranger) = (
        SecretKey::generate(),
        SecretKey::generate(),
        SecretKey::generate(),
    );
    let hex = key.pubkey().to_hex();
    assert!(fetch(&nostr, &key, &Synced::default()).await.is_err());

    let relays: [&[&str]; 3] = [
        &["r", &outbox_url, "write"],
        &["r", &inbox_url, "read"],
        &["r", "ws://127.0.0.1:1"],
    ];
    indexer.add(&key, RELAY_LIST, 1, &relays, "");
    indexer.add(&host, RELAY_LIST, 1, &[&["r", &outbox_url]], "");
    for (person, name) in [(&host, "Ana"), (&stranger, "Famous")] {
        outbox.add(person, PROFILE, 1, &[], &format!(r#"{{"name":"{name}"}}"#));
    }
    outbox.add(&host, AUTHORED[1], 1, &[&["p", &hex]], "");
    let (host, stranger) = (host.pubkey().to_hex(), stranger.pubkey().to_hex());
    let about: [&[&str]; 5] = [
        &["title", "Show"],
        &["description", "a <b>\nc"],
        &["image", "https://a.com/a.png"],
        &["p", &host, "host"],
        &["p", &stranger, "cohost"],
    ];
    outbox.add(&key, PODCAST, 5, &about, "");
    inbox.add_episode(&key, 7);
    outbox.add_episode(&key, 10);
    let mistake = outbox.add_episode(&key, 11);
    outbox.add(&key, DELETION, 12, &[&["e", &mistake.id.to_hex()]], "");

    let (feed, known) = fetch(&nostr, &key, &Synced::default()).await.unwrap();
    assert_eq!(feed.title, "Show");
    assert_eq!(feed.author.as_deref(), Some("Ana"));
    assert_eq!(crate::fmt::html_to_text(&feed.description), "a <b>\nc");
    assert_eq!(feed.image.as_deref(), Some("https://a.com/a.png"));
    assert_eq!(titles(&feed), ["10"]);
    let relays = vec![(outbox_url.clone(), 11)];
    assert_eq!(known, Synced::Nostr { relays });

    for at in 20..60 {
        outbox.add_episode(&key, at);
    }
    outbox.asked.lock().unwrap().clear();
    let (feed, _) = fetch(&nostr, &key, &known).await.unwrap();
    assert_eq!(feed.episodes.len(), 41);
    let asked = outbox.asked.lock().unwrap().clone();
    let pages = asked.iter().filter(|f| f.kinds == Some(vec![EPISODE]));
    assert!(pages.clone().all(|f| f.limit == Some(NEXT_PAGE)));
    assert_eq!(pages.count(), 3);
}

#[tokio::test]
async fn reads_podcasts_without_a_relay_list() {
    let (indexer, url) = Relay::start().await;
    let nostr = Nostr::with(vec![url]);
    let key = SecretKey::generate();
    indexer.add(
        &key,
        PROFILE,
        1,
        &[],
        r#"{"name":"me","display_name":"Me"}"#,
    );
    let none = fetch(&nostr, &key, &Synced::default()).await;
    assert!(none.unwrap_err().to_string().contains("no podcast"));

    for at in 1..=250 {
        indexer.add_episode(&key, at);
    }
    let (feed, _) = fetch(&nostr, &key, &Synced::default()).await.unwrap();
    assert_eq!(feed.title, "Me");
    assert_eq!(feed.episodes.len(), 250);
    assert_eq!(feed.episodes[0].title, "250");

    indexer.add(&key, PODCAST, 1, &[&["title", "Big News"]], "");
    let found = nostr.search("news big").await.unwrap();
    assert_eq!(found[0].title, "Big News");
    let source = Source::parse(&found[0].url).unwrap();
    assert_eq!(source.key(), format!("nostr:{}", key.pubkey().to_hex()));
    assert!(nostr.search("small news").await.unwrap().is_empty());
}

#[tokio::test]
async fn fails_when_no_relay_answers() {
    let nostr = Nostr::with(vec!["ws://127.0.0.1:1".into()]);
    let result = fetch(&nostr, &SecretKey::generate(), &Synced::default()).await;
    assert!(result.unwrap_err().to_string().contains("answered"));
}

#[test]
fn reads_episodes() {
    let (relay, key) = (Relay::default(), SecretKey::generate());
    let guid = ["i", "podcast:item:guid:abc"];
    let old = relay.add(
        &key,
        EPISODE,
        5,
        &[&["title", "Typo"], &["audio", "https://a.com/1"], &guid],
        "",
    );
    let new = relay.add(
        &key,
        EPISODE,
        9,
        &[
            &["title", "One"],
            &["audio", "file:///etc/passwd"],
            &["audio", "https://a.com/1.mp3", "audio/mpeg", "1388990"],
            &["audio", "https://b.com/1.mp3"],
            &["duration", "116"],
            &["published_at", "7"],
            &["chapters", "https://a.com/1.json"],
            &["r", "https://a.com/1"],
            &guid,
        ],
        "## Notes",
    );
    let silent = relay.add(&key, EPISODE, 9, &[&["title", "No audio"]], "");
    let about = relay.add(&key, PODCAST, 1, &[], "");
    let feed = feed(&about, None, &[old.clone(), new, silent], &HashSet::new());
    let [one] = &feed.episodes[..] else {
        panic!("{:?}", feed.episodes)
    };
    assert_eq!((one.title.as_str(), one.guid.as_str()), ("One", "abc"));
    let audio: Vec<_> = (one.audio.iter())
        .map(|a| (a.url.as_str(), a.mime.as_deref()))
        .collect();
    assert_eq!(
        audio,
        [
            ("https://a.com/1.mp3", Some("audio/mpeg")),
            ("https://b.com/1.mp3", None)
        ]
    );
    assert_eq!((one.duration_ms, one.published), (Some(116_000), 7));
    assert_eq!(one.link.as_deref(), Some("https://a.com/1"));
    assert_eq!(one.notes, "## Notes");
    let page = episode(&old).unwrap().link.unwrap();
    assert!(page.starts_with("https://njump.me/nevent1"));
}

#[test]
fn parses_identifiers() {
    let npub = "npub180cvv07tjdrrgpa0j7j7tmnyl2yr6yr7l8j4s3evf6u64th6gkwsyjh6w6";
    let nprofile = "nprofile1qqsrhuxx8l9ex335q7he0f09aej04zpazpl0ne2cgukyawd24mayt8gpp4mhxue69uhhytnc9e3k7mgpz4mhxue69uhkg6nzv9ejuumpv34kytnrdaksjlyr9p";
    let source = |relays: &[&str]| Source::Nostr {
        pubkey: PUBKEY.into(),
        relays: relays.iter().map(|r| r.to_string()).collect(),
    };
    let relays = ["wss://r.x.com", "wss://djbas.sadkb.com"];
    for (id, source) in [(npub, source(&[])), (nprofile, source(&relays))] {
        let full = format!("nostr:{id}");
        assert_eq!(parse(id).unwrap(), Some(source.clone()));
        assert_eq!(parse(&full).unwrap(), Some(source.clone()));
        assert_eq!(parse(&source.address()).unwrap(), Some(source));
    }
    let pubkey = PUBKEY.parse().unwrap();
    let naddr = |kind| codes::encode_naddr(&pubkey, kind, "", &[]);
    assert_eq!(parse(&naddr(PODCAST)).unwrap(), Some(source(&[])));
    assert!(parse(&naddr(Kind(30023))).is_err());
    assert!(parse(&npub.replace("80c", "81c")).is_err());
    assert_eq!(parse("https://a.com").unwrap(), None);
}

#[tokio::test]
async fn reads_one_episode() {
    let (indexer, indexer_url) = Relay::start().await;
    let (outbox, outbox_url) = Relay::start().await;
    let nostr = Nostr::with(vec![indexer_url]);
    let key = SecretKey::generate();
    let hex = key.pubkey().to_hex();
    indexer.add(&key, RELAY_LIST, 1, &[&["r", &outbox_url]], "");
    let about = outbox.add(&key, PODCAST, 1, &[&["title", "Show"]], "");
    let one = outbox.add_episode(&key, 10);
    outbox.add_episode(&key, 11);
    let taken_back = outbox.add_episode(&key, 12);
    let gone = taken_back.id.to_hex();
    outbox.add(&key, DELETION, 13, &[&["e", &gone]], "");

    let single = async |event: &Event, author: Option<&str>, relays: &[String]| {
        nostr.single(&event.id.to_hex(), author, relays).await
    };
    let feed = single(&one, Some(&hex), &[]).await.unwrap();
    assert_eq!((feed.title.as_str(), titles(&feed)), ("Show", vec!["10"]));
    let source = feed.source.unwrap();
    assert_eq!(source.key(), format!("nostr:{hex}"));
    let relays = [outbox_url];
    assert!(single(&one, None, &relays).await.is_ok());
    assert!(single(&one, None, &[]).await.is_err());
    let error = single(&taken_back, None, &relays).await.unwrap_err();
    assert!(error.to_string().contains("taken back"), "{error}");
    let error = single(&about, None, &relays).await.unwrap_err();
    assert!(
        error.to_string().contains("not a podcast episode"),
        "{error}"
    );
}

#[test]
fn parses_events() {
    let event = Relay::default().add_episode(&SecretKey::generate(), 1);
    let page = web_page(&event);
    let code = page.rsplit('/').next().unwrap();
    let expected = Some(Single::Event {
        id: event.id.to_hex(),
        author: Some(event.pubkey.to_hex()),
        relays: vec![],
    });
    for input in [
        code,
        &format!("nostr:{code}"),
        &page,
        &format!("https://a.com/e/{code}?x=1"),
    ] {
        assert_eq!(parse_event(input).unwrap(), expected, "{input}");
    }
    assert!(parse_event(&code[..code.len() - 3]).is_err());
    for input in ["https://a.com/feed", "npub1", "nevent"] {
        assert_eq!(parse_event(input).unwrap(), None, "{input}");
    }
}

#[test]
fn tells_what_events_are_of() {
    let relay = Relay::default();
    let (key, other) = (SecretKey::generate(), SecretKey::generate());
    let (one, two) = (relay.add_episode(&key, 1), relay.add_episode(&key, 2));
    let foreign = relay.add_episode(&other, 3);
    let note = relay.add(&key, Kind(1), 4, &[], "hi");
    let read = |events: &[&Event]| {
        let events: Vec<_> = events.iter().map(|event| (*event).clone()).collect();
        target(&events, vec![])
    };
    let is_single = |target| matches!(target, Ok(Target::Episode(_)));
    let is_podcast = |target| matches!(target, Ok(Target::Podcast(_)));
    assert!(is_single(read(&[&one])));
    assert!(is_podcast(read(&[&one, &two])));
    assert!(read(&[&one, &foreign]).is_err());
    assert!(read(&[&note]).is_err() && read(&[]).is_err());
}
