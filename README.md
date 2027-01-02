<p align="center"><img src="assets/logo.svg" alt="" width="120"></p>

# Audiphony

A podcast player for Linux, Windows, macOS and Android, made with [Freya](https://freyaui.dev).

<p align="center">
  <img src="assets/desktop.png" alt="A podcast on the desktop" height="380">
  <img src="assets/phone.png" alt="The player on a phone" height="380">
</p>

## Features

- RSS and [nostr](https://nips.nostr.com/f4.md) podcasts, and YouTube channels and playlists
- Folders of audio files as podcasts, played in place
- Search by name on Apple Podcasts, fyyd and nostr, or add by address
- Look at a podcast and play its episodes without subscribing
- Open single episodes: YouTube videos, `nevent` codes and [nostr web addresses](https://github.com/nostr-protocol/nips/pull/2406)
- Streaming, except for YouTube, and downloads that resume
- On Android, downloads asked for without Wi-Fi can wait for it, and streaming without it asks first
- Inbox, queue that you reorder by dragging, and every episode in tabs: downloads, history, started, played
- Hold a skip button to choose how far it skips
- Six colors to choose from, for the app and its icon on Android
- Pull the inbox or a podcast down to check for new episodes
- Favorite podcasts come first, and episodes can be favorites too if you turn that on
- Import everything from AntennaPod
- Archive podcasts to hide them and stop checking them, without losing their history or downloads
- Chapters, times in the notes that play from there, and a sleep timer
- Swipe an episode to the left or to the right to queue it, mark it as played and more, as you choose for each list
- Hold an episode to pick several, to queue, download, hide or mark them as played together
- Filter episodes by whether they are played, started, downloaded or hidden
- Mark the ads in downloaded episodes of RSS and nostr podcasts, and send them over nostr to help detect ads
- Speed and volume boost, for all podcasts or each one, and speed presets to switch between
- OPML import and export
- On Android, background playback, notifications of new episodes, Android Auto, and opening links shared by other apps
- No account: everything stays on your device

## Install

Get the file for your system from the [latest release](https://github.com/andunieee/audiphony/releases/latest).

| System | File | Notes |
| --- | --- | --- |
| Debian 12+, Ubuntu 24.04+ | `.deb` | `sudo apt install ./audiphony-*.deb` |
| Fedora | `.rpm` | `sudo dnf install ./audiphony-*.rpm`; libmpv comes from [RPM Fusion](https://rpmfusion.org) if Fedora lacks it |
| Arch | `.pkg.tar.zst` | `sudo pacman -U audiphony-*.pkg.tar.zst` |
| Other Linux | `.AppImage`, `.tar.gz` | needs libmpv, usually in the package `mpv` or `libmpv2` |
| Windows | `setup` `.exe`, or `.zip` to run without installing | unsigned: More info → Run anyway |
| macOS (Apple Silicon) | `.dmg` | needs `brew install mpv`; unsigned: `xattr -dr com.apple.quarantine /Applications/Audiphony.app` |
| Android 8+ (arm64) | `.apk` | |

On the desktop, YouTube podcasts also need [yt-dlp](https://github.com/yt-dlp/yt-dlp) in the `PATH`. The Android app
carries it.

Data lives in `~/.local/share/audiphony` (`%LOCALAPPDATA%\audiphony-data` on Windows), or wherever `AUDIPHONY_HOME` says.

## Coming from AntennaPod

Export its database (Settings → Import/Export → Database export), then import that file in Audiphony's settings. It
brings the podcasts, archived ones too, with their speeds, episodes, progress, history, queue and favorites. Downloads
have to be downloaded again, and folders on the phone chosen again.

`audiphony-antennapod` does the same from the command line, and the other way around:

```sh
cargo run --bin audiphony-antennapod import AntennaPodBackup.db ~/.local/share/audiphony
cargo run --bin audiphony-antennapod export ~/.local/share/audiphony backup.db
```

## Build

With Rust and [just](https://just.systems):

```sh
just desktop   # run it
just android   # build it and install it on the connected devices
just apk       # release .apk
just test
just shots     # draw every screen to target/shots
```

Android needs a JDK 21, `cargo-ndk`, the SDK platform 36.1 and the NDK 28.2.

`.github/workflows/release.yml` builds every package, with the scripts in `packaging/`, and releases them when a `v*` tag
is pushed; the tag is the version. The `.apk` is signed with the secrets `ANDROID_KEYSTORE_BASE64`,
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`. With those and `ZAPSTORE_OWNER_NSEC`, releases also go to
[Zapstore](https://zapstore.dev), listed as `zapstore.yaml` says.

The logo is `assets/logo.svg`; `packaging/icons.sh` makes the desktop icons from it, and those of the other colors the app
can have. Android shows the one of the chosen color, each being a launcher entry in the manifest.

## Code

- `src/store.rs`: the schema. `src/library.rs`: everything that reads or changes it.
- `src/feed/`: where podcasts come from. A `Source` fetches into a `Feed`; what differs between them stays here.
  - `rss.rs`: RSS, over HTTP.
  - `nostr.rs`: [NIP-F4](https://nips.nostr.com/f4.md), over [ritualistic](https://crates.io/crates/ritualistic).
    It looks up the podcast's relay list (`kind:10002`) and reads from the relays it writes to, or from the
    indexers if it has none.
  - `youtube.rs`: channels and playlists, with [yt-dlp](https://github.com/yt-dlp/yt-dlp). On the desktop it has to
    be installed; the Android app carries it and updates it daily. Audio addresses expire, so an episode keeps that
    of its page (`Audio.is_page`), looked up when it is played or downloaded.
  - `folder.rs`: a folder of audio files, with their tags read by [lofty](https://crates.io/crates/lofty). Episodes
    whose files are gone go too, unless no file is left, as when a drive is not mounted.
  - A new kind of source needs a `Source` variant, its module, and arms in `feed/mod.rs`.
- `src/engine.rs`: subscribing, refreshing, covers and downloads.
- `src/car.rs`: what Android Auto shows.
- `src/system.rs`: links, sharing and file dialogs.
- `src/player/`: the queue-driven player, over libmpv on the desktop and `PlaybackService` on Android.
- `src/app.rs`, `src/ui.rs`, `src/screens/`: the interface.

## License

[AGPL-3.0-or-later](LICENSE)

The icons in `assets/icons` are from [Solar](https://www.figma.com/community/file/1166831539721848736) by 480 Design, under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/); the one for skipping back is mirrored, and the one for
streaming is made from the one for playing.
