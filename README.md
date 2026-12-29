# Podmaster

A podcast player for desktop and Android, made with [Freya](https://freyaui.dev). It keeps everything in an
[orangedb](https://crates.io/crates/orangedb) file.

```sh
just desktop   # run it; playing needs libmpv
just android   # build it and install it on the connected devices
just test
just shots     # draw every screen to target/shots
```

It finds podcasts by name or address, reads and writes OPML, and has a queue, chapters, a sleep timer, downloads
that resume, per-podcast speed and loudness, and on Android a check for new episodes in the background.

Data lives in `~/.local/share/podmaster`, or wherever `PODMASTER_HOME` says.

## Code

- `src/store.rs`: the schema, with a frozen copy of each older one in `src/store/` to migrate from.
  `src/library.rs`: everything that reads or changes it.
- `src/feed/`: where podcasts come from. A `Source` fetches into a `Feed`; `rss.rs` is done, `nostr.rs`
  ([NIP-F4](https://nips.nostr.com/f4.md)) reads `npub`/`nprofile` but cannot fetch yet.
- `src/engine.rs`: subscribing, refreshing, covers and downloads.
- `src/system.rs`: links, sharing and file dialogs.
- `src/player/`: the queue-driven player, over libmpv on the desktop and `PlaybackService` on Android.
- `src/app.rs`, `src/ui.rs`, `src/screens/`: the interface.
