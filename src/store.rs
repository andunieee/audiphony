pub use schema::*;

pub mod v1;

#[orangedb::schema]
pub mod schema {
    use super::v1;

    #[migrate]
    fn podcast_from_v1(old: v1::Podcast) -> orangedb::Result<Podcast> {
        Ok(Podcast {
            id: PodcastId(old.id.0),
            key: old.key,
            source: match old.source {
                v1::Source::Rss { url } => Source::Rss { url },
                v1::Source::Nostr { pubkey, relays } => Source::Nostr { pubkey, relays },
            },
            title: old.title,
            author: old.author,
            description: old.description,
            website: old.website,
            image: old.image,
            speed: old.speed,
            boost_db: 0,
            arrivals: Arrivals::Inbox,
            delete_played: None,
            sort: Sort::Newest,
            added_at: old.added_at,
            checked_at: old.checked_at,
            error: old.error,
            // Fetched whole once more, for the chapters.
            etag: None,
            last_modified: None,
        })
    }

    #[migrate]
    fn setting_from_v1(old: v1::Setting) -> orangedb::Result<Setting> {
        Ok(Setting {
            id: SettingId(old.id.0),
            speed: old.speed,
            current: old.current.map(|id| EpisodeId(id.0)),
            ..Setting::default()
        })
    }

    #[embed]
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Source {
        Rss {
            url: String,
        },
        /// NIP-F4: hex pubkey of the podcast and relays to look for it.
        Nostr {
            pubkey: String,
            relays: Vec<String>,
        },
    }

    /// Where new episodes go.
    #[embed]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Arrivals {
        Inbox,
        Queue,
        Nowhere,
    }

    #[embed]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Sort {
        Newest,
        Oldest,
        Shortest,
        Longest,
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    pub struct Podcast {
        #[id(auto)]
        pub id: PodcastId,
        #[unique]
        pub key: String,
        pub source: Source,
        pub title: String,
        pub author: Option<String>,
        pub description: String,
        pub website: Option<String>,
        pub image: Option<String>,
        /// Percent, overrides the global speed.
        pub speed: Option<u16>,
        pub boost_db: u8,
        pub arrivals: Arrivals,
        /// Overrides the global choice.
        pub delete_played: Option<bool>,
        pub sort: Sort,
        pub added_at: u64,
        pub checked_at: u64,
        pub error: Option<String>,
        pub etag: Option<String>,
        pub last_modified: Option<String>,
    }

    #[embed]
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Audio {
        pub url: String,
        pub mime: Option<String>,
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    #[index(podcast_guid: (PodcastId, String) = |r| (r.podcast, r.guid.clone()), unique)]
    pub struct Episode {
        #[id(auto)]
        pub id: EpisodeId,
        #[references(Podcast, on_delete = cascade)]
        pub podcast: PodcastId,
        /// RSS guid or nostr event id.
        pub guid: String,
        pub title: String,
        pub audio: Vec<Audio>,
        pub image: Option<String>,
        pub link: Option<String>,
        pub duration_ms: Option<u64>,
        #[index]
        pub published: u64,
        #[index]
        pub seen: bool,
    }

    #[embed]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum NotesFormat {
        Html,
        Markdown,
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    pub struct Note {
        #[id(auto)]
        pub id: NoteId,
        #[references(Episode, on_delete = cascade)]
        pub episode: EpisodeId,
        pub format: NotesFormat,
        pub text: String,
    }

    #[embed]
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Chapter {
        pub start_ms: u64,
        pub title: String,
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    pub struct ChapterList {
        #[id(auto)]
        pub id: ChapterListId,
        #[references(Episode, on_delete = cascade)]
        pub episode: EpisodeId,
        /// Where to get them, when the feed does not have them itself.
        pub url: Option<String>,
        pub chapters: Vec<Chapter>,
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    pub struct Favorite {
        #[id(auto)]
        pub id: FavoriteId,
        #[references(Episode, on_delete = cascade)]
        pub episode: EpisodeId,
    }

    /// Progress of an episode.
    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    pub struct Listen {
        #[id(auto)]
        pub id: ListenId,
        #[references(Episode, on_delete = cascade)]
        pub episode: EpisodeId,
        pub position_ms: u64,
        pub duration_ms: Option<u64>,
        pub played: bool,
        /// 0 when it was marked as played without playing.
        #[index]
        pub last_at: u64,
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    pub struct QueueItem {
        #[id(auto)]
        pub id: QueueItemId,
        #[references(Episode, on_delete = cascade)]
        pub episode: EpisodeId,
        #[index]
        pub position: i64,
    }

    #[embed]
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum DownloadState {
        Pending,
        Done,
        Failed { reason: String },
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    pub struct Download {
        #[id(auto)]
        pub id: DownloadId,
        #[references(Episode, on_delete = cascade)]
        pub episode: EpisodeId,
        pub state: DownloadState,
        pub file: Option<String>,
        pub size: u64,
        #[index]
        pub at: u64,
    }

    #[embed]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum LogKind {
        Feed,
        Audio,
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    pub struct LogEntry {
        #[id(auto)]
        pub id: LogEntryId,
        #[index]
        pub at: u64,
        pub kind: LogKind,
        pub title: String,
        pub detail: String,
        pub ok: bool,
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    pub struct Setting {
        #[id(u8)]
        pub id: SettingId,
        /// Percent.
        pub speed: u16,
        /// What the player was left at.
        #[references(Episode, on_delete = set_null)]
        pub current: Option<EpisodeId>,
        pub back_secs: u16,
        pub forward_secs: u16,
        /// Go back a little when resuming after a while.
        pub rewind: bool,
        /// An episode left this close to its end counts as played.
        pub played_left_secs: u16,
        pub delete_played: bool,
        pub notify: bool,
    }

    impl Default for Setting {
        fn default() -> Self {
            Self {
                id: SettingId(0),
                speed: 100,
                current: None,
                back_secs: 15,
                forward_secs: 30,
                rewind: true,
                played_left_secs: 30,
                delete_played: false,
                notify: true,
            }
        }
    }
}
