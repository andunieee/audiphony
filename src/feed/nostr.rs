//! NIP-F4 podcasts: `kind:10154` is the podcast, `kind:54` its episodes.
//!
//! They are read from the relays the podcast says it writes to, in its `kind:10002`.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use ritualistic::{
    Event, EventPointer, Filter, Kind, Network, Occurrence, Pointer, ProfilePointer, PubKey,
    SubscriptionOptions, Timestamp, codes, normalize_url,
};
use tokio::{
    task::JoinSet,
    time::{Instant, timeout, timeout_at},
};

use super::{Feed, FeedChapters, FeedEpisode, Fetched, Validators, rss, search::Found};
use crate::store::{Audio, NotesFormat, Source};

const PROFILE: Kind = Kind(0);
const DELETION: Kind = Kind(5);
const EPISODE: Kind = Kind(54);
const RELAY_LIST: Kind = Kind(10002);
const PODCAST: Kind = Kind(10154);
/// The NIP gives both numbers for the podcasts someone authors.
const AUTHORED: [Kind; 2] = [Kind(10164), Kind(10064)];

/// Where relay lists are looked for, and everything of those who have none.
const INDEXERS: [&str; 5] = [
    "wss://purplepag.es",
    "wss://indexer.coracle.social",
    "wss://relay.primal.net",
    "wss://nos.lol",
    "wss://relay.ditto.pub",
];
const OUTBOX_RELAYS: usize = 8;
const AUTHORS: usize = 8;
const PAGE_WAIT: Duration = Duration::from_secs(15);
/// How long the other relays get after one has something, or nothing.
type Grace = (Duration, Duration);
const LOOKUP: Grace = (Duration::from_millis(1500), Duration::from_secs(3));
const EXTRAS: Grace = (Duration::from_millis(1500), Duration::from_millis(1500));
const FIRST_READ: Grace = (Duration::from_secs(3), Duration::from_secs(4));
const NEXT_READ: Grace = (Duration::from_secs(10), Duration::from_secs(10));
const FIRST_PAGE: usize = 500;
const NEXT_PAGE: usize = 20;
const MAX_PAGES: usize = 50;
const MAX_FOUND: usize = 10;

/// Up to when each relay was read.
type Cursors = BTreeMap<String, u32>;

/// Reads an `npub`, `nprofile` or the `naddr` of a podcast, `None` if `input` is something else.
pub fn parse(input: &str) -> Result<Option<Source>> {
    let id = input.strip_prefix("nostr:").unwrap_or(input);
    let known = ["npub1", "nprofile1", "naddr1"];
    if id == input && !known.iter().any(|start| id.starts_with(start)) {
        return Ok(None);
    }
    let pointer = codes::to_pointer(id).context("That nostr identifier is mistyped")?;
    let (pubkey, relays) = match pointer {
        Pointer::Profile(profile) => (profile.pubkey, profile.relays),
        Pointer::Address(address) if address.kind == PODCAST => (address.pubkey, address.relays),
        _ => bail!("That nostr identifier is not of a podcast"),
    };
    Ok(Some(Source::Nostr {
        pubkey: pubkey.to_hex(),
        relays,
    }))
}

pub fn address(pubkey: &str, relays: &[String]) -> String {
    let Ok(pubkey) = pubkey.parse::<PubKey>() else {
        return format!("nostr:{pubkey}");
    };
    let relays = relays.to_vec();
    let pointer = Pointer::Profile(ProfilePointer { pubkey, relays });
    format!("nostr:{}", codes::encode_pointer(&pointer))
}

#[derive(Clone)]
pub struct Nostr {
    indexers: Vec<String>,
}

impl Default for Nostr {
    fn default() -> Self {
        Self::with(INDEXERS.map(String::from).to_vec())
    }
}

impl Nostr {
    pub fn with(indexers: Vec<String>) -> Self {
        Self { indexers }
    }

    pub async fn fetch(
        &self,
        pubkey: &str,
        hints: &[String],
        known: &Validators,
    ) -> Result<Fetched> {
        let podcast: PubKey = pubkey
            .parse()
            .context("That nostr identifier is mistyped")?;
        let cursors = known.etag.as_deref().map(serde_json::from_str);
        let cursors: Cursors = cursors.and_then(Result::ok).unwrap_or_default();
        let fallback = normalized(hints.iter().chain(&self.indexers));
        let indexers = self.indexers.clone();
        connected(move |network| async move {
            let reader = Reader {
                network,
                indexers,
                fallback,
            };
            reader.fetch(podcast, cursors).await
        })
        .await?
    }

    /// The podcasts with all of `words` in their titles.
    pub async fn search(&self, words: &str) -> Result<Vec<Found>> {
        let indexers = normalized(&self.indexers);
        let filter = Filter {
            kinds: Some(vec![PODCAST]),
            limit: Some(FIRST_PAGE),
            ..Filter::default()
        };
        let podcasts =
            connected(
                move |network| async move { lookup(&network, &indexers, filter, LOOKUP).await },
            )
            .await?;
        let words: Vec<_> = words.split_whitespace().map(str::to_lowercase).collect();
        let mut podcasts: Vec<_> = newest(podcasts).into_values().collect();
        podcasts.sort_by_key(|podcast| std::cmp::Reverse(podcast.created_at));
        let found = podcasts.iter().filter_map(|podcast| {
            let title = tag(podcast, "title")?;
            let lower = title.to_lowercase();
            words
                .iter()
                .all(|word| lower.contains(word))
                .then(|| Found {
                    title,
                    author: "On nostr".into(),
                    url: address(&podcast.pubkey.to_hex(), &[]),
                    image: link(podcast, "image"),
                })
        });
        Ok(found.take(MAX_FOUND).collect())
    }
}

/// Runs `work` on a runtime of its own: relay connections only close along with it.
async fn connected<T: Send + 'static, F: Future<Output = T>>(
    work: impl FnOnce(Network) -> F + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let result = rt.block_on(work(Network::new()));
        rt.shutdown_background();
        Ok(result)
    })
    .await?
}

struct Reader {
    network: Network,
    indexers: Vec<String>,
    /// The relays for a podcast that is not where its relay list says, or has none.
    fallback: Vec<String>,
}

impl Reader {
    async fn fetch(&self, podcast: PubKey, cursors: Cursors) -> Result<Fetched> {
        let outbox = self.outboxes(&[podcast], LOOKUP).await;
        let mut read = self.read(podcast, &outbox, &cursors).await;
        if !read.is_complete() && outbox != self.fallback {
            read.add(self.read(podcast, &self.fallback, &cursors).await);
        }
        if !read.answered {
            bail!("None of its relays answered");
        }
        let Some(about) = &read.about else {
            bail!("There is no podcast with that nostr identifier");
        };
        if about.kind != PODCAST && read.episodes.is_empty() && cursors.is_empty() {
            bail!("That nostr profile has no podcast");
        }
        let author = self.author(podcast, about).await;
        let mut cursors = cursors;
        cursors.extend(read.cursors);
        let validators = Validators {
            etag: Some(serde_json::to_string(&cursors)?),
            last_modified: None,
        };
        let feed = feed(about, author, &read.episodes, &read.deleted);
        Ok(Fetched::Feed(feed, validators))
    }

    /// The relays these keys write to, or the fallback.
    async fn outboxes(&self, keys: &[PubKey], grace: Grace) -> Vec<String> {
        let filter = Filter {
            kinds: Some(vec![RELAY_LIST]),
            authors: Some(keys.to_vec()),
            ..Filter::default()
        };
        let places = normalized(self.fallback.iter().chain(&self.indexers));
        let lists = newest(lookup(&self.network, &places, filter, grace).await);
        let relays = normalized(lists.values().flat_map(write_relays));
        if relays.is_empty() {
            return self.fallback.clone();
        }
        relays
    }

    async fn read(&self, podcast: PubKey, relays: &[String], cursors: &Cursors) -> Read {
        let by_podcast = |kinds: &[Kind]| Filter {
            kinds: Some(kinds.to_vec()),
            authors: Some(vec![podcast]),
            ..Filter::default()
        };
        let grace = if cursors.is_empty() {
            FIRST_READ
        } else {
            NEXT_READ
        };
        let (about, deletions, episodes) = tokio::join!(
            lookup(
                &self.network,
                relays,
                by_podcast(&[PODCAST, PROFILE]),
                LOOKUP
            ),
            lookup(&self.network, relays, by_podcast(&[DELETION]), EXTRAS),
            ask(
                &self.network,
                relays,
                by_podcast(&[EPISODE]),
                cursors,
                grace
            ),
        );
        let mut read = Read {
            answered: !episodes.is_empty(),
            about: about.into_iter().max_by_key(relevance),
            deleted: (deletions.iter())
                .filter(|event| event.pubkey == podcast)
                .flat_map(|event| event.tags.find_all("e").map(|tag| tag[1].clone()))
                .collect(),
            ..Read::default()
        };
        for (relay, events) in episodes {
            if let Some(last) = events.iter().map(|event| event.created_at).max() {
                read.cursors.insert(relay, last.min(Timestamp::now()).0);
            }
            read.episodes.extend(events);
        }
        read
    }

    /// The names of those the podcast says are its authors and who say so too.
    async fn author(&self, podcast: PubKey, about: &Event) -> Option<String> {
        let mut authors: Vec<PubKey> = vec![];
        for tag in about.tags.find_all("p") {
            let edits = tag.get(2).is_some_and(|role| role == "editor");
            if let Ok(author) = tag[1].parse()
                && !edits
                && !authors.contains(&author)
            {
                authors.push(author);
            }
        }
        authors.truncate(AUTHORS);
        if about.kind != PODCAST || authors.is_empty() {
            return None;
        }
        let relays = self.outboxes(&authors, EXTRAS).await;
        let filter = Filter {
            kinds: Some([&AUTHORED[..], &[PROFILE]].concat()),
            authors: Some(authors.clone()),
            ..Filter::default()
        };
        let events = newest(lookup(&self.network, &relays, filter, EXTRAS).await);
        let hex = podcast.to_hex();
        let names: Vec<_> = (authors.iter())
            .filter(|author| {
                let claims = |kind: Kind| {
                    let list = events.get(&(**author, kind.0));
                    list.is_some_and(|list| list.tags.find_with_value("p", &hex).is_some())
                };
                **author == podcast || AUTHORED.into_iter().any(claims)
            })
            .filter_map(|author| profile(events.get(&(*author, PROFILE.0))?).name)
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    }
}

#[derive(Default)]
struct Read {
    about: Option<Event>,
    episodes: Vec<Event>,
    /// Hex ids.
    deleted: HashSet<String>,
    cursors: Cursors,
    answered: bool,
}

impl Read {
    fn is_complete(&self) -> bool {
        (self.about.as_ref()).is_some_and(|about| about.kind == PODCAST)
            && !self.episodes.is_empty()
    }

    fn add(&mut self, other: Read) {
        let about = self.about.take().into_iter().chain(other.about);
        self.about = about.max_by_key(relevance);
        self.episodes.extend(other.episodes);
        self.deleted.extend(other.deleted);
        self.cursors.extend(other.cursors);
        self.answered |= other.answered;
    }
}

/// `kind:0` is only for those without a `kind:10154`.
fn relevance(about: &Event) -> (bool, Timestamp) {
    (about.kind == PODCAST, about.created_at)
}

async fn lookup(network: &Network, relays: &[String], filter: Filter, grace: Grace) -> Vec<Event> {
    let answers = ask(network, relays, filter, &Cursors::new(), grace).await;
    answers.into_iter().flat_map(|(_, events)| events).collect()
}

/// What each relay has, of those that answer in time.
async fn ask(
    network: &Network,
    relays: &[String],
    filter: Filter,
    cursors: &Cursors,
    grace: Grace,
) -> Vec<(String, Vec<Event>)> {
    let mut tasks = JoinSet::new();
    for relay in relays {
        let (network, relay, filter) = (network.clone(), relay.clone(), filter.clone());
        let since = cursors.get(&relay).copied();
        tasks.spawn(async move {
            let events = history(&network, &relay, filter, since).await?;
            Some((relay, events))
        });
    }
    let mut answers = vec![];
    let mut end = None::<Instant>;
    loop {
        let next = tasks.join_next();
        let next = match end {
            Some(end) => timeout_at(end, next).await.unwrap_or(None),
            None => next.await,
        };
        let Some(result) = next else {
            return answers;
        };
        if let Ok(Some(answer)) = result {
            let grace = if answer.1.is_empty() {
                grace.1
            } else {
                grace.0
            };
            let until = Instant::now() + grace;
            end = Some(end.map_or(until, |end| end.min(until)));
            answers.push(answer);
        }
    }
}

async fn collect(network: &Network, relays: &[String], filter: Filter) -> Vec<Event> {
    let options = SubscriptionOptions::default();
    let mut occurrences = network.subscribe(relays, filter, options).await;
    let mut events = vec![];
    while let Some(Occurrence::Event(event, _)) = occurrences.recv().await {
        events.push(*event);
    }
    events
}

/// The events of a relay back to `since`, or all, `None` if it does not answer.
async fn history(
    network: &Network,
    relay: &str,
    filter: Filter,
    since: Option<u32>,
) -> Option<Vec<Event>> {
    network.ensure_relay(relay).await.ok()?;
    let (mut events, mut seen) = (vec![], HashSet::new());
    let mut until = None;
    let paged = (filter.kinds.iter().flatten()).any(|kind| kind.is_regular());
    for _ in 0..MAX_PAGES {
        let limit = since.map_or(FIRST_PAGE, |_| NEXT_PAGE);
        let page = Filter {
            until,
            limit: Some(limit),
            ..filter.clone()
        };
        let relays = [relay.to_owned()];
        let found = timeout(PAGE_WAIT, collect(network, &relays, page))
            .await
            .ok()?;
        network.get_relay(relay).await?;
        let oldest = found.iter().map(|event| event.created_at).min();
        let before = events.len();
        events.extend(found.into_iter().filter(|event| seen.insert(event.id)));
        if !paged {
            break;
        }
        // Pages share the second they meet at, so the last one brings nothing new.
        if events.len() == before || oldest.is_some_and(|at| since.is_some_and(|s| at.0 < s)) {
            break;
        }
        until = oldest;
    }
    Some(events)
}

fn newest(events: Vec<Event>) -> HashMap<(PubKey, u16), Event> {
    let mut newest = HashMap::<_, Event>::new();
    for event in events {
        let key = (event.pubkey, event.kind.0);
        if (newest.get(&key)).is_none_or(|old| old.created_at < event.created_at) {
            newest.insert(key, event);
        }
    }
    newest
}

fn write_relays(list: &Event) -> Vec<String> {
    let written = (list.tags.find_all("r"))
        .filter(|tag| tag.get(2).is_none_or(|marker| marker != "read"))
        .map(|tag| &tag[1]);
    let mut relays = normalized(written);
    relays.truncate(OUTBOX_RELAYS);
    relays
}

fn normalized(relays: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    let mut urls = vec![];
    for relay in relays {
        if let Ok(url) = normalize_url(relay.as_ref().trim()).map(String::from)
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    urls
}

#[derive(Default)]
struct Profile {
    name: Option<String>,
    about: Option<String>,
    picture: Option<String>,
    website: Option<String>,
}

fn profile(event: &Event) -> Profile {
    let content: serde_json::Value = serde_json::from_str(&event.content).unwrap_or_default();
    let read = |key: &str| {
        let text = content[key].as_str()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    Profile {
        name: read("display_name").or_else(|| read("name")),
        about: read("about"),
        picture: read("picture").filter(|url| is_web(url)),
        website: read("website").filter(|url| is_web(url)),
    }
}

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn tag(event: &Event, key: &str) -> Option<String> {
    let text = event.tags.find(key)?[1].trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn link(event: &Event, key: &str) -> Option<String> {
    let mut links = event.tags.find_all(key).map(|tag| tag[1].trim());
    links.find(|url| is_web(url)).map(str::to_owned)
}

fn feed(
    about: &Event,
    author: Option<String>,
    episodes: &[Event],
    deleted: &HashSet<String>,
) -> Feed {
    let profile = match about.kind {
        PROFILE => profile(about),
        _ => Profile::default(),
    };
    let description = tag(about, "description").or(profile.about);
    let mut kept: Vec<_> = (episodes.iter())
        .filter(|event| !deleted.contains(&event.id.to_hex()))
        .collect();
    // An episode published again takes the place of the older one.
    kept.sort_by_key(|event| (std::cmp::Reverse(event.created_at), event.id.to_hex()));
    let mut guids = HashSet::new();
    let episodes = (kept.into_iter().filter_map(episode))
        .filter(|episode| guids.insert(episode.guid.clone()))
        .collect();
    Feed {
        title: (tag(about, "title").or(profile.name)).unwrap_or_else(|| "Untitled podcast".into()),
        author,
        description: html_escape::encode_text(&description.unwrap_or_default()).into_owned(),
        website: link(about, "website").or(profile.website),
        image: link(about, "image").or(profile.picture),
        episodes,
        source: None,
        deleted: deleted.clone(),
    }
}

fn episode(event: &Event) -> Option<FeedEpisode> {
    let audio: Vec<_> = (event.tags.find_all("audio"))
        .filter(|tag| is_web(&tag[1]))
        .map(|tag| Audio {
            url: tag[1].clone(),
            mime: tag.get(2).filter(|mime| mime.contains('/')).cloned(),
            is_page: false,
        })
        .collect();
    if audio.is_empty() {
        return None;
    }
    let guid = event.tags.find_all("i").find_map(|tag| {
        let guid = tag[1].strip_prefix("podcast:item:guid:")?;
        (!guid.is_empty()).then(|| guid.to_owned())
    });
    let published = tag(event, "published_at").and_then(|at| at.parse().ok());
    let notes = event.content.trim();
    Some(FeedEpisode {
        guid: guid.unwrap_or_else(|| event.id.to_hex()),
        title: tag(event, "title").unwrap_or_else(|| "Untitled episode".into()),
        audio,
        image: link(event, "image"),
        link: Some(link(event, "r").unwrap_or_else(|| web_page(event))),
        duration_ms: tag(event, "duration").and_then(|d| rss::duration_ms(&d)),
        published: published.unwrap_or(event.created_at.0.into()),
        chapters: link(event, "chapters").map(FeedChapters::At),
        notes: if notes.is_empty() {
            tag(event, "description").unwrap_or_default()
        } else {
            notes.to_owned()
        },
        notes_format: NotesFormat::Markdown,
        is_outline: false,
        event_id: Some(event.id.to_hex()),
    })
}

/// For those without a nostr app.
fn web_page(event: &Event) -> String {
    let pointer = Pointer::Event(EventPointer {
        id: event.id,
        relays: vec![],
        author: Some(event.pubkey),
        kind: Some(event.kind),
    });
    format!("https://njump.me/{}", codes::encode_pointer(&pointer))
}

#[cfg(test)]
mod tests;
