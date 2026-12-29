//! AntennaPod's database exports.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::Url;
use rusqlite::{Connection, OpenFlags, Row, params, types::ValueRef};

use crate::{
    library::{Library, blank_episode, blank_podcast, now},
    store::*,
};

const SCHEMA: &str = include_str!("schema.sql");
const FOLDER: &str = "antennapod_local:";
const YOUTUBE_FEED: &str = "https://www.youtube.com/feeds/videos.xml?channel_id=";

const SUBSCRIBED: i64 = 0;
const ARCHIVED: i64 = 2;
const NEW: i64 = -1;
const UNPLAYED: i64 = 0;
const PLAYED: i64 = 1;

/// What was converted.
#[derive(Debug, Default)]
pub struct Report {
    pub podcasts: usize,
    pub episodes: usize,
    pub queued: usize,
    /// Titles, and why.
    pub left_out: Vec<(String, String)>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            podcasts,
            episodes,
            queued,
            ..
        } = self;
        write!(
            f,
            "{podcasts} podcast{}, {episodes} episodes and a queue of {queued}",
            if *podcasts == 1 { "" } else { "s" }
        )
    }
}

impl Report {
    fn leave_out(&mut self, title: &str, reason: impl Into<String>) {
        self.left_out.push((title.to_owned(), reason.into()));
    }
}

pub fn import_to(backup: &Path, folder: &Path) -> Result<Report> {
    let backup = open(backup)?;
    std::fs::create_dir_all(folder)?;
    read(&backup, &Library::open(folder)?)
}

pub fn export_from(folder: &Path, backup: &Path) -> Result<Report> {
    ensure!(
        folder.join("podmaster.redb").is_file(),
        "There is no Podmaster library in {}",
        folder.display()
    );
    export(&Library::open(folder)?, backup)
}

pub(crate) fn import(backup: &Path, library: &Library) -> Result<Report> {
    read(&open(backup)?, library)
}

fn open(backup: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(backup, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .context("Could not open that file")?;
    let tables = "SELECT count(*) FROM sqlite_master WHERE type = 'table'
        AND name IN ('Feeds', 'FeedItems', 'FeedMedia', 'Queue', 'SimpleChapters')";
    let tables = db.query_row(tables, [], |row| row.get::<_, i64>(0));
    ensure!(
        tables.is_ok_and(|count| count == 5),
        "That is not an AntennaPod database"
    );
    Ok(db)
}

/// Lists columns to select, with nothing for those older versions do not have.
fn columns(db: &Connection, table: &str, wanted: &[&str]) -> Result<String> {
    let mut there = db.prepare("SELECT name FROM pragma_table_info(?)")?;
    let there = there.query_map([table], |row| row.get::<_, String>(0))?;
    let there = there.collect::<rusqlite::Result<Vec<_>>>()?;
    let columns = wanted.iter().map(|name| {
        if there.iter().any(|column| column == name) {
            format!("{table}.{name} AS {table}_{name}")
        } else {
            format!("NULL AS {table}_{name}")
        }
    });
    Ok(columns.collect::<Vec<_>>().join(", "))
}

fn int(row: &Row, column: &str) -> i64 {
    match row.get_ref(column) {
        Ok(ValueRef::Integer(n)) => n,
        Ok(ValueRef::Text(text)) => {
            let text = str::from_utf8(text).ok();
            text.and_then(|text| text.parse().ok()).unwrap_or(0)
        }
        _ => 0,
    }
}

fn positive(row: &Row, column: &str) -> Option<u64> {
    u64::try_from(int(row, column)).ok().filter(|n| *n > 0)
}

fn text(row: &Row, column: &str) -> Option<String> {
    let bytes = row.get_ref(column).ok()?.as_bytes_or_null().ok()??;
    let text = String::from_utf8_lossy(bytes).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn read(db: &Connection, library: &Library) -> Result<Report> {
    let mut report = Report::default();
    let mut places = HashMap::new();
    let wanted = [
        "id",
        "title",
        "custom_title",
        "download_url",
        "downloaded",
        "link",
        "description",
        "author",
        "image_url",
        "username",
        "password",
        "keep_updated",
        "sort_order",
        "auto_delete_action",
        "feed_playback_speed",
        "feed_volume_adaption",
        "new_episodes_action",
        "state",
    ];
    let select = format!(
        "SELECT {} FROM Feeds ORDER BY id",
        columns(db, "Feeds", &wanted)?
    );
    let mut feeds = db.prepare(&select)?;
    let mut feeds = feeds.query([])?;
    let mut items = Items::new(db)?;
    while let Some(feed) = feeds.next()? {
        let title = text(feed, "Feeds_title").or_else(|| text(feed, "Feeds_custom_title"));
        let title = title.unwrap_or_else(|| "Untitled podcast".into());
        let podcast = match podcast(feed, title.clone()) {
            Ok(podcast) => podcast,
            Err(e) => {
                report.leave_out(&title, format!("{e:#}"));
                continue;
            }
        };
        let (olds, episodes) = items.of(int(feed, "Feeds_id"))?;
        let is_subscribed = matches!(int(feed, "Feeds_state"), SUBSCRIBED | ARCHIVED);
        let is_wanted = |(old, (episode, _)): (&i64, &(Episode, String))| {
            episode.played
                || episode.favorite
                || episode.listened_at > 0
                || items.queue.contains(old)
        };
        if !is_subscribed && !olds.iter().zip(&episodes).any(is_wanted) {
            continue;
        }
        report.podcasts += 1;
        let ids = library.take_in(podcast, episodes)?;
        report.episodes += ids.iter().collect::<HashSet<_>>().len();
        places.extend(olds.into_iter().zip(ids));
    }
    let queue: Vec<_> = (items.queue.iter())
        .filter_map(|old| places.get(old).copied())
        .collect();
    report.queued = queue.len();
    library.extend_queue(queue)?;
    if items.downloaded > 0 {
        let reason = format!(
            "{} files stay in AntennaPod, where no other app can read them",
            items.downloaded
        );
        report.leave_out("Downloads", reason);
    }
    Ok(report)
}

fn podcast(feed: &Row, title: String) -> Result<Podcast> {
    let url = text(feed, "Feeds_download_url").context("It has no address")?;
    let source = match url.strip_prefix(FOLDER) {
        Some(place) => Source::Folder {
            place: place.into(),
        },
        None => {
            let mut url = Url::parse(&url).context("Its address is not valid")?;
            ensure!(
                matches!(url.scheme(), "http" | "https"),
                "Its address is not valid"
            );
            if let Some(name) = text(feed, "Feeds_username") {
                let password = text(feed, "Feeds_password");
                let _ = url.set_username(&name);
                let _ = url.set_password(password.as_deref());
            }
            Source::Rss { url: url.into() }
        }
    };
    let is_folder = source.is_folder();
    let speed = feed
        .get::<_, Option<f64>>("Feeds_feed_playback_speed")
        .ok()
        .flatten();
    let checked_at = positive(feed, "Feeds_downloaded").map_or(0, |ms| ms / 1000);
    Ok(Podcast {
        title,
        author: text(feed, "Feeds_author"),
        description: text(feed, "Feeds_description").unwrap_or_default(),
        website: text(feed, "Feeds_link"),
        image: text(feed, "Feeds_image_url")
            .filter(|url| url.starts_with("http") || (is_folder && url.starts_with("content:"))),
        speed: speed
            .filter(|speed| *speed > 0.)
            .map(|speed| (speed * 100.).round() as u16),
        boost_db: match int(feed, "Feeds_feed_volume_adaption") {
            3 => 4,
            4 => 8,
            5 => 12,
            _ => 0,
        },
        arrivals: match int(feed, "Feeds_new_episodes_action") {
            2 => Arrivals::Nowhere,
            3 => Arrivals::Queue,
            _ => Arrivals::Inbox,
        },
        delete_played: match int(feed, "Feeds_auto_delete_action") {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        },
        sort: match int(feed, "Feeds_sort_order") {
            // By name too: that is what the files of audiobooks are sorted by.
            1 | 3 | 7 => Sort::Oldest,
            5 => Sort::Shortest,
            6 => Sort::Longest,
            _ => Sort::Newest,
        },
        archived: int(feed, "Feeds_state") != SUBSCRIBED,
        updates: feed.get("Feeds_keep_updated").unwrap_or(Some(1)) != Some(0),
        // What came out since AntennaPod last looked is news.
        added_at: if checked_at > 0 { checked_at } else { now() },
        checked_at,
        // It had read all of the feed.
        synced: Synced::Rss {
            etag: None,
            last_modified: None,
        },
        ..blank_podcast(source)
    })
}

/// Reads the episodes, a feed at a time.
struct Items<'a> {
    select: rusqlite::Statement<'a>,
    chapters: rusqlite::Statement<'a>,
    favorites: Vec<i64>,
    queue: Vec<i64>,
    downloaded: usize,
}

impl<'a> Items<'a> {
    fn new(db: &'a Connection) -> Result<Self> {
        let item = [
            "id",
            "title",
            "pubDate",
            "read",
            "link",
            "description",
            "item_identifier",
            "image_url",
            "podcastindex_chapter_url",
        ];
        let media = [
            "duration",
            "download_url",
            "downloaded",
            "position",
            "mime_type",
            "playback_completion_date",
            "last_played_time",
        ];
        let select = format!(
            "SELECT {}, {} FROM FeedItems JOIN FeedMedia ON FeedMedia.feeditem = FeedItems.id
             WHERE FeedItems.feed = ? ORDER BY FeedItems.pubDate DESC, FeedItems.title DESC",
            columns(db, "FeedItems", &item)?,
            columns(db, "FeedMedia", &media)?
        );
        let list = |sql| -> Result<Vec<i64>> {
            let mut select = db.prepare(sql)?;
            let ids = select.query_map([], |row| row.get(0))?;
            Ok(ids.collect::<rusqlite::Result<_>>()?)
        };
        Ok(Self {
            select: db.prepare(&select)?,
            chapters: db.prepare(
                "SELECT SimpleChapters.feeditem, start, SimpleChapters.title AS title
                 FROM SimpleChapters JOIN FeedItems ON FeedItems.id = SimpleChapters.feeditem
                 WHERE FeedItems.feed = ? ORDER BY start",
            )?,
            // There were none at first.
            favorites: list("SELECT feeditem FROM Favorites").unwrap_or_default(),
            queue: list("SELECT feeditem FROM Queue ORDER BY id")?,
            downloaded: 0,
        })
    }

    /// The episodes of a feed with their notes, and their ids there.
    fn of(&mut self, feed: i64) -> Result<(Vec<i64>, Vec<(Episode, String)>)> {
        let mut chapters = HashMap::<i64, Vec<Chapter>>::new();
        let mut rows = self.chapters.query([feed])?;
        while let Some(row) = rows.next()? {
            chapters.entry(row.get(0)?).or_default().push(Chapter {
                start_ms: positive(row, "start").unwrap_or(0),
                title: text(row, "title").unwrap_or_default(),
            });
        }
        let (mut ids, mut episodes) = (vec![], vec![]);
        let mut rows = self.select.query([feed])?;
        while let Some(row) = rows.next()? {
            let Some(url) = text(row, "FeedMedia_download_url") else {
                continue;
            };
            let id = int(row, "FeedItems_id");
            let read = int(row, "FeedItems_read");
            let duration = positive(row, "FeedMedia_duration");
            // At first only episodes that were heard to the end got the one date.
            let listened = positive(row, "FeedMedia_last_played_time")
                .max(positive(row, "FeedMedia_playback_completion_date"));
            if int(row, "FeedMedia_downloaded") > 0 && !url.starts_with("content:") {
                self.downloaded += 1;
            }
            let episode = Episode {
                guid: text(row, "FeedItems_item_identifier").unwrap_or_else(|| url.clone()),
                title: text(row, "FeedItems_title").unwrap_or_else(|| "Untitled episode".into()),
                audio: vec![Audio {
                    url,
                    mime: text(row, "FeedMedia_mime_type"),
                    is_page: false,
                }],
                image: text(row, "FeedItems_image_url").filter(|url| url.starts_with("http")),
                link: text(row, "FeedItems_link"),
                duration_ms: duration,
                published: positive(row, "FeedItems_pubDate").map_or(0, |ms| ms / 1000),
                chapters_url: text(row, "FeedItems_podcastindex_chapter_url"),
                chapters: chapters.remove(&id).unwrap_or_default(),
                seen: read != NEW,
                favorite: self.favorites.contains(&id),
                played: read == PLAYED,
                position_ms: positive(row, "FeedMedia_position").unwrap_or(0),
                real_duration_ms: duration.filter(|_| listened.is_some()),
                listened_at: listened.map_or(0, |ms| ms / 1000),
                ..blank_episode(EpisodeId(0), PodcastId(0))
            };
            let notes = text(row, "FeedItems_description").unwrap_or_default();
            ids.push(id);
            episodes.push((episode, notes));
        }
        Ok((ids, episodes))
    }
}

/// Writes a database AntennaPod can import.
fn export(library: &Library, backup: &Path) -> Result<Report> {
    if backup.exists() {
        bail!("There is a file at {} already", backup.display());
    }
    let mut report = Report::default();
    let mut db = Connection::open(backup).context("Could not write there")?;
    let tx = db.transaction()?;
    tx.execute_batch(SCHEMA)?;
    let mut feeds_of = HashMap::new();
    for view in library.podcasts()? {
        let podcast = view.podcast;
        let (url, username, password) = match address(&podcast.source) {
            Ok(address) => address,
            Err(e) => {
                report.leave_out(&podcast.title, format!("{e:#}"));
                continue;
            }
        };
        tx.execute(
            "INSERT INTO Feeds (title, download_url, downloaded, link, description, author,
                image_url, type, username, password, keep_updated, hide, sort_order,
                auto_delete_action, feed_playback_speed, feed_volume_adaption, tags,
                new_episodes_action, state)
             VALUES (?, ?, ?, ?, ?, ?, ?, 'rss', ?, ?, ?, '', ?, ?, ?, ?, '#root', ?, ?)",
            params![
                podcast.title,
                url,
                to_ms(podcast.checked_at),
                podcast.website,
                podcast.description,
                podcast.author,
                podcast.image,
                username,
                password,
                podcast.updates,
                match podcast.sort {
                    Sort::Newest => None,
                    Sort::Oldest => Some("1"),
                    Sort::Shortest => Some("5"),
                    Sort::Longest => Some("6"),
                },
                match podcast.delete_played {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                },
                podcast.speed.map_or(-1., |speed| f64::from(speed) / 100.),
                match podcast.boost_db {
                    0 => 0,
                    1..=4 => 3,
                    5..=8 => 4,
                    _ => 5,
                },
                match podcast.arrivals {
                    Arrivals::Inbox => 0,
                    Arrivals::Nowhere => 2,
                    Arrivals::Queue => 3,
                },
                if podcast.archived {
                    ARCHIVED
                } else {
                    SUBSCRIBED
                },
            ],
        )?;
        let feed = tx.last_insert_rowid();
        report.podcasts += 1;
        for view in library.episodes_of(podcast.id)? {
            let episode = view.episode;
            let notes = library.note(episode.id)?.map(|note| note.text);
            write_episode(&tx, feed, &episode, notes)?;
            feeds_of.insert(episode.id, feed);
            report.episodes += 1;
        }
    }
    for id in library.queue_ids() {
        if let Some(feed) = feeds_of.get(&id) {
            tx.execute(
                "INSERT INTO Queue (id, feeditem, feed) VALUES (?, ?, ?)",
                params![report.queued as i64, id.0 as i64, feed],
            )?;
            report.queued += 1;
        }
    }
    tx.commit()?;
    db.close().map_err(|(_, e)| e)?;
    Ok(report)
}

fn write_episode(
    tx: &rusqlite::Transaction,
    feed: i64,
    episode: &Episode,
    notes: Option<String>,
) -> Result<()> {
    let id = episode.id.0 as i64;
    let read = match episode {
        Episode { played: true, .. } => PLAYED,
        Episode { seen: false, .. } => NEW,
        _ => UNPLAYED,
    };
    let audio = episode.audio.first();
    tx.prepare_cached(
        "INSERT INTO FeedItems (id, title, pubDate, read, link, description, media, feed,
            has_simple_chapters, item_identifier, image_url, auto_download,
            podcastindex_chapter_url)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?1, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?
    .execute(params![
        id,
        episode.title,
        to_ms(episode.published),
        read,
        episode.link,
        notes,
        feed,
        !episode.chapters.is_empty(),
        episode.guid,
        episode.image,
        read == NEW,
        episode.chapters_url,
    ])?;
    tx.prepare_cached(
        "INSERT INTO FeedMedia (id, duration, download_url, downloaded, position, filesize,
            mime_type, playback_completion_date, feeditem, played_duration,
            has_embedded_picture, last_played_time)
         VALUES (?1, ?2, ?3, 0, ?4, 0, ?5, ?6, ?1, 0, 0, ?6)",
    )?
    .execute(params![
        id,
        episode
            .real_duration_ms
            .or(episode.duration_ms)
            .unwrap_or(0) as i64,
        audio.map(|audio| &audio.url),
        episode.position_ms as i64,
        audio.map(|audio| audio.mime.as_deref().unwrap_or("audio/mpeg")),
        to_ms(episode.listened_at),
    ])?;
    let mut chapters =
        tx.prepare_cached("INSERT INTO SimpleChapters (title, start, feeditem) VALUES (?, ?, ?)")?;
    for chapter in &episode.chapters {
        chapters.execute(params![chapter.title, chapter.start_ms as i64, id])?;
    }
    if episode.favorite {
        tx.execute(
            "INSERT INTO Favorites (feeditem, feed) VALUES (?, ?)",
            [id, feed],
        )?;
    }
    Ok(())
}

fn to_ms(secs: u64) -> i64 {
    secs as i64 * 1000
}

/// The address for AntennaPod, with the name and password apart.
fn address(source: &Source) -> Result<(String, Option<String>, Option<String>)> {
    let url = match source {
        Source::Rss { url } => {
            let mut url = Url::parse(url)?;
            if !url.username().is_empty() {
                let name = percent_decoded(url.username());
                let password = url.password().map(percent_decoded);
                let _ = url.set_username("");
                let _ = url.set_password(None);
                return Ok((url.into(), Some(name), password));
            }
            url.into()
        }
        Source::Folder { place } if place.starts_with("content:") => format!("{FOLDER}{place}"),
        Source::YouTube { path } => {
            let channel = path.strip_prefix("channel/");
            let channel = channel.context("AntennaPod cannot follow YouTube playlists")?;
            format!("{YOUTUBE_FEED}{channel}")
        }
        Source::Folder { .. } => bail!("It is a folder on this computer"),
        Source::Nostr { .. } => bail!("AntennaPod cannot read podcasts from nostr"),
    };
    Ok((url, None, None))
}

fn percent_decoded(text: &str) -> String {
    let query = format!("a={}", text.replace('+', "%2B"));
    let url = Url::parse(&format!("http://a/?{query}"));
    url.ok()
        .and_then(|url| Some(url.query_pairs().next()?.1.into_owned()))
        .unwrap_or_else(|| text.to_owned())
}

#[cfg(test)]
mod tests;
