# BitChord for Windows

The iPhone app's look and features, written wholly in Rust. No browser runs
inside it: the interface is drawn by [Slint](https://slint.dev) and the sound
comes from the same `native-core` engine the iPhone uses.

## Building

On Windows, with Rust and CMake installed:

```sh
cd windows
cargo build --release
```

The program is `target/release/BitChord.exe`. Pushing to a `claude/windows-*`
branch also builds it on GitHub; the download is on the run's page.

## Where things are

| File | What it does |
|---|---|
| `src/innertube.rs`, `src/parser.rs` | asks YouTube Music and reads its pages |
| `src/stream.rs` | finds a song's audio and brings it to a file |
| `src/player.rs`, `src/queue.rs` | one thread that plays the queue and arms the next mix |
| `src/lyrics/` | the lyric formats, nine providers, and choosing between them |
| `src/pages.rs` | what every page holds |
| `src/app/` | the interface thread: pages, menus, the player, settings |
| `src/system/` | everything that asks Windows for something |
| `ui/*.slint` | the screens |

## Staying light

- The window is dropped when it is closed; the music goes on without it.
- One timer follows the song. It runs with every frame only while words light
  up on screen, twice a second for the time alone, and not at all when nothing
  shows.
- Automix studies each new song once, on one thread of the lowest priority, and
  remembers it. With a full-screen game in front it studies nothing: songs it
  knows still mix on the beat, others overlap plainly. The mixer itself runs
  above everything, in short bursts, so a busy processor makes no gaps.
- `cargo run --release --example measure` (Linux) prints what each state costs.

## Trying it without Windows

```sh
cargo test                                   # everything that needs no network
SHOTS=/tmp cargo run --example shots         # a picture of every screen
TONES=<folder> cargo test --test playing -- --ignored   # needs a sound output
```

`BITCHORD_HOME` moves the app's files, and `BITCHORD_API` the address it asks.
