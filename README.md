# Strong Hold: source code

The source of [Strong Hold](https://github.com/YannickAaron/Strong-Hold), the native Mac engine for Stronghold
Crusader: Definitive Edition, **except the simulation** (`sim/`). It's here so you can see what the app does on your
Mac before you trust the DMG: every line that uses the network, your Steam sign-in, your disk or other programs is in
this repository.

Snapshot v0.25.20 (one commit per release; tags match the [releases](https://github.com/YannickAaron/Strong-Hold/releases)).

## What's here

| Folder | What |
|---|---|
| `viewer/` | The app: window, Metal renderer, menus, HUD, first-start setup (`src/setup/`), Steam download (`src/setup/steam.rs`), update check and in-app update (`src/update.rs`), custom lords' import and download (`src/lord_share.rs`), LAN multiplayer (`src/lan.rs`), file locations (`src/paths.rs`), `bundle.sh` (builds the .app and DMG) |
| `mods/interiors/` | The mod Building Interiors: turns Lionbanner's release zip, downloaded from his GitHub page when you click Get on the Mods page (`viewer/src/rooms.rs`), into pictures the app can draw. None of his files are in here |
| `extract/` | Reads the game's Unity files, sounds and videos from your own copy and converts them once |
| `formats/` | Map and save file formats, PKWARE DCL decompressor |
| `audio/` | Sound playback |
| `recorder/` | Development tool: a proxy DLL that logs the original engine's calls (Windows, under CrossOver) |
| `re/data/`, `extract/data/`, `formats/data/` | Small tables the code above reads at build time: hotkeys, file name lists, UI ids, a 110 KB delta that rebuilds the engine's data from your own copy of the game. No graphics, sounds or code from the game, and no game text besides map names |
| `sim/` | **A placeholder** with the real `Cargo.toml` dependencies (only `formats`). See below |

## What's not here, and why

The simulation (`sim/`, the castle, economy, units and AI) is a port of the original engine's logic, reverse engineered
from the game. Its source isn't published for now. It has no dependencies besides `formats/`, and it
contains no network, file-writing or program-launching code: everything the app does on your Mac goes through the
code here.

Also not here: game files of any kind. The app gets those from your own copy of the game on first start.

## Where to look

- **Lord David:** `viewer/src/opponent.rs` and `viewer/src/opponent_weights.rs` implement the optional
  local approach predictor. `viewer/src/saves.rs` keeps its state beside native saves. `viewer/src/matches.rs`
  keeps your last 50 matches against him, solo and LAN, as replays and, on your click, makes a zip of the newest one and opens
  a draft post in the browser; it sends nothing. `viewer/src/david_chat.rs` is the talk with him,
  `viewer/src/lindschied.rs` his own remarks. Both use `viewer/david_dialogue.swift`, a helper around the Mac's
  on-device model: it gets your message to David, the last lines of the talk and what he knows about the match on the topic, or four labels about an event, and has no
  network access. `viewer/src/extras.rs` shows the three options under David in Custom lords. They default on.
- **Steam sign-in:** `viewer/src/setup/steam.rs`. The app starts Valve's open-source
  [DepotDownloader](https://github.com/SteamRE/DepotDownloader) 3.4.0 (bundled, pinned by SHA-256 in `viewer/bundle.sh`).
  Your password goes to it once through its input, never as a command-line argument, never to a file or the log.
- **Network:** `viewer/src/update.rs` (once a day: the latest release from GitHub's API; when you click Update, the
  release's `Strong-Hold-update.tar.gz`, installed only if its SHA-256 is the one GitHub lists, then `codesign
  --verify`), `viewer/src/lord_share.rs` (the published custom lords, from the release tagged `lords`; a lord's zip
  only when you click Get / Update, checked the same way), `viewer/src/map_share.rs` (the published maps, from the
  release tagged `maps`, the same way; in a LAN game the host sends a player its map), `viewer/src/setup/steam.rs`
  (Steam, only when you download), `viewer/src/lan.rs` (local network, only in LAN games: UDP 47777, TCP 47778),
  `viewer/src/online.rs` (internet games: only after you click Invite friends or use an invite code. It uses
  [iroh](https://github.com/n0-computer/iroh) 1.7, MIT / Apache-2.0: encrypted from end to end, directly between the
  players or through iroh's public relay servers. The players see each other's IP address, iroh's servers see yours).
- **Files:** `viewer/src/paths.rs`. The app writes to `~/Library/Application Support/Strong Hold` and
  `~/Library/Logs/Strong Hold.log`, and, when you click Update, replaces its own .app (`viewer/src/update.rs`: the
  new one goes next to it, Restart to update swaps them).

## Build it

The part here builds on its own (without the simulation, so it can't play a game):

```bash
brew install libvpx
cd viewer && cargo build --release --no-default-features
```

The DMG on the releases page is built from this code plus `sim/` with `viewer/bundle.sh --dmg`; the in-app update
archive is the same .app without DepotDownloader (`scripts/publish.sh` in the development repo:
`tar --exclude "Strong Hold.app/Contents/MacOS/DepotDownloader"`).

## Legal

Unofficial, free, non-commercial fan project, not affiliated with, endorsed or sponsored by Firefly Studios.
Stronghold and Stronghold Crusader are trademarks of Firefly Studios. No licence is granted yet: you may read and build
this code; please ask before redistributing it. Firefly Studios, or anyone with a concern:
[open an issue](https://github.com/YannickAaron/Strong-Hold/issues).
