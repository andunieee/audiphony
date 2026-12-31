pub use schema::*;

impl Podcast {
    /// Whether only some of its episodes were ever fetched, each by itself.
    pub fn is_partial(&self) -> bool {
        self.synced == Synced::Never
    }

    /// How far back it was read, if there can be more.
    pub fn depth(&self) -> Option<u32> {
        match self.synced {
            Synced::YouTube { depth, .. } => depth,
            _ => None,
        }
    }
}

#[orangedb::schema]
pub mod schema {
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
        /// What comes after `youtube.com/`.
        YouTube {
            path: String,
        },
        /// Audio files in a folder: its path, or its address on Android.
        Folder {
            place: String,
        },
    }

    /// Up to where a podcast was read as a whole, to ask only for what changed since.
    #[embed]
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub enum Synced {
        #[default]
        Never,
        /// What the server told of the feed.
        Rss {
            etag: Option<String>,
            last_modified: Option<String>,
        },
        /// The time of the last event of each relay.
        Nostr { relays: Vec<(String, u32)> },
        /// The ids of the newest videos.
        /// `depth` is how many of the newest were listed, `None` once that is all.
        YouTube {
            newest: Vec<String>,
            depth: Option<u32>,
        },
        /// Changes along with the files.
        Folder { fingerprint: String },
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
        pub favorite: bool,
        /// Hidden and no longer checked.
        pub archived: bool,
        /// Whether to check it for new episodes.
        pub updates: bool,
        pub added_at: u64,
        pub checked_at: u64,
        pub error: Option<String>,
        pub synced: Synced,
    }

    #[embed]
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Audio {
        pub url: String,
        pub mime: Option<String>,
        /// `url` is a page to look the audio up in, each time.
        pub is_page: bool,
    }

    #[embed]
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Chapter {
        pub start_ms: u64,
        pub title: String,
    }

    #[entity]
    #[derive(Clone, Debug, PartialEq)]
    #[index(podcast_guid: (PodcastId, String) = |r| (r.podcast, r.guid.clone()), unique)]
    pub struct Episode {
        #[id(auto)]
        pub id: EpisodeId,
        #[references(Podcast, on_delete = cascade)]
        pub podcast: PodcastId,
        /// RSS guid, nostr event id, YouTube video id or file name.
        pub guid: String,
        pub title: String,
        pub audio: Vec<Audio>,
        pub image: Option<String>,
        pub link: Option<String>,
        pub duration_ms: Option<u64>,
        pub published: u64,
        /// The nostr event it is from.
        pub event_id: Option<String>,
        /// Where to get the chapters, when the feed does not have them itself.
        pub chapters_url: Option<String>,
        pub chapters: Vec<Chapter>,
        #[index]
        pub seen: bool,
        pub favorite: bool,
        pub played: bool,
        pub position_ms: u64,
        /// As the player tells it.
        pub real_duration_ms: Option<u64>,
        /// 0 when it was never played here.
        #[index]
        pub listened_at: u64,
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

    /// An episode the user hid from its podcast.
    #[entity(accessor = hidden)]
    #[derive(Clone, Debug, PartialEq)]
    pub struct Hidden {
        #[id(auto)]
        pub id: HiddenId,
        #[references(Episode, on_delete = cascade)]
        pub episode: EpisodeId,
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
        pub at: u64,
        pub kind: LogKind,
        pub title: String,
        pub detail: String,
        pub ok: bool,
    }
}
