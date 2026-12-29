# Podmaster

A podcast player for desktop and Android, made with [Freya](https://freyaui.dev). It keeps everything in an
[orangedb](https://crates.io/crates/orangedb) file.

```sh
just desktop   # run it; playing needs libmpv
just android   # build it and install it on the connected devices
just test
just shots     # draw every screen to target/shots
```

It plays RSS and nostr podcasts, finds them by name or address, reads and writes OPML, and has a queue, chapters, a
sleep timer, downloads that resume, per-podcast speed and loudness, and on Android a check for new episodes in the
background.

Data lives in `~/.local/share/podmaster`, or wherever `PODMASTER_HOME` says.

## Code

- `src/store.rs`: the schema, with a frozen copy of each older one in `src/store/` to migrate from.
  `src/library.rs`: everything that reads or changes it.
- `src/feed/`: where podcasts come from. A `Source` fetches into a `Feed`; what differs between them stays here.
  - `rss.rs`: RSS, over HTTP.
  - `nostr.rs`: [NIP-F4](https://nips.nostr.com/f4.md), over [ritualistic](https://crates.io/crates/ritualistic).
    It looks up the podcast's relay list (`kind:10002`) and reads from the relays it writes to, or from the
    indexers if it has none.
  - A new kind of source needs a `Source` variant (with a migration), its module, and arms in `feed/mod.rs`. If its
    audio addresses expire, `Audio.url` should keep a lasting one, resolved where `Player` and `Engine` open it.
- `src/engine.rs`: subscribing, refreshing, covers and downloads.
- `src/system.rs`: links, sharing and file dialogs.
- `src/player/`: the queue-driven player, over libmpv on the desktop and `PlaybackService` on Android.
- `src/app.rs`, `src/ui.rs`, `src/screens/`: the interface.
