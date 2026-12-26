# OV DJ's architecture

OV DJ in C4, written in [LikeC4](https://likec4.dev) (#429), drawn from the code on `main` at d0df450 and not from the
documents. Each component names its files under `paths`. The purpose is the loops: what comes back to where it began, and
what stops it.

| File | What it holds |
|---|---|
| `specification.c4` | The kinds of element, the kind of use `shares` (only types and helpers), the tags |
| `landscape.c4` | The people and the systems around OV DJ |
| `engine.c4` | OV DJ Engine and its components, the service, the kit, the tray program, the files |
| `screens.c4` | OV DJ Desktop and OV DJ Web |
| `views.c4` | The landscape, the containers, the components |
| `loops.c4` | A view for each loop |
| `layers.c4` | The code in layers: each source file in one, and which layers each may use |
| `uses.c4` | Who uses whom. Written from the code by the test, not by hand |
| `layer-views.c4` | The layers, and a view for each cause of a cycle or a break |
| `img/` | The views as pictures |

## The loops

Amber in the pictures: the loop can feed itself, and nothing in the code stops it in every case.

| | What goes round | What stops it |
|---|---|---|
| 1 | [A press, and what the screens show of it](img/loopPress.png) | No screen sends a command because of an event |
| 2 | [A key, and its light](img/loopSurfaces.png) | A light is no press |
| 3 | [The web screen reads the lanes again](img/loopWebReads.png) | INFO changes nothing. It makes the others dearer: a read of the state for each event and phone |
| 4 | [A song ends, and the next one starts](img/loopSongs.png) | On purpose. A lane whose songs all fail gives up after one round |
| 5 | [A script hears what a script did](img/loopScripts.png) | Scripts that answer each other are off after 20 rounds in a minute, and one that sends 200 commands in 10 s |
| 6 | [The game, its clock, the alerts and the operator](img/loopGame.png) | OVR is only read; a person closes the loop |
| 7 | [The music folder, its index and the measuring](img/loopMedia.png) | The index is written only when something is new, and the watcher does not look at the data folder |
| 8 | [Spotify's player stops, and is started again](img/loopSpotify.png) | Five times in a row, then Setup says so. A page that was there for a minute begins the count anew |
| 9 | [An output is lost, and comes back](img/loopOutput.png) | 2 s between tries. A loose cable starts the songs again each time |
| 10 | [**The announcer's voice, and the arena in the microphone**](img/loopVoice.png) | **The gate and the lowered music, no more** |
| 11 | [A connection is lost, and made again](img/loopReconnect.png) | Longer between tries, up to 5 s; a REQ is done once |
| 12 | [**The engine fails, and is started again**](img/loopRestart.png) | A mistake in `default.toml` is not tried again on Linux. **Other faults that stay, such as a taken port, are,** so that a crash in a game always ends well. On Windows five short runs |
| 13 | [A lane is moved, and moved back](img/loopUndo.png) | The Set list knows its own moves |
| 14 | [The parts of the engine that use each other](img/loopModules.png) | In the code, not in time: the hub and the play log. File by file: [the layers](#the-layers) |

## The layers

A file may use its own layer and those below it that its layer names, and nothing goes round. From the top down:

- **[OV DJ Engine](img/layersEngine.png):** Start · Edges (network, sound, media, Spotify, OVR, MCP) · Hub · Rules and state ·
  Automation · Lines · Shared · Crates. The plain types, limits and checks that several layers need are in Shared (`words.rs`),
  and what the sound is told to do is beside the lines (`audio.rs`). An edge talks to the hub and never to the rules, and a script never sees the core.
  From the hub down to Shared nothing reaches the disk, the network, a thread or the time of day: the time is handed in. (The
  automation reads a stopwatch, to end a script that takes too long.) The session files of the tests stand beside the edges.
- **[OV DJ Desktop](img/layersDesktop.png):** Start · Pages (QML) · Controllers and own sound · Views · Connection · Devices ·
  Shared. The Stream Deck, the DJ controller and the jog wheel are screens of the same views as the pages. The drivers under
  them know keys and bytes only. Only the hidden terminal sends a line from QML.

`ovcp/tests/architecture.rs` reads the uses from the code (`use` and paths in Rust, `#include` in C++, the names that
`main.cpp` gives to QML) and fails on a new use against the layers, on a new cycle, and on a source file without a place.
The breaks there are today are in its list `KNOWN`, each with its issue; one that is fixed has to leave the list.

| | What goes round or crosses | Breaks | Issue |
|---|---|---|---|
| 1 | [The network edge and the OVR reader, and every edge through it](img/breakHandle.png) | 4 | #461 |
| 2 | [The state and the play log decide, and write to the disk](img/breakDisk.png) | 4 | #462 |
| 3 | [Edges at the game, the pairing and the core, through the hub](img/breakThroughHub.png) | 3 | #463 |
| 4 | [The settings, the connection and the game types, upward](img/breakBottom.png) | 5 | #464 |
| 5 | [The list of controllers and its drivers](img/breakDevices.png) | 6 | #465 |
| 6 | Stop music, Stop now, Announce and Hand over, worked out in both clients | not seen by the test | #466 |

What the test does not see: a method called on a value that another module handed over, signals joined in `main.cpp`, and a
rule written twice in two languages.

## The other views

[The landscape](img/index.png) · [the containers](img/containers.png) · [the engine](img/engineEdges.png) ·
[OV DJ Desktop](img/desktopComponents.png) · [OV DJ Web](img/webComponents.png)

## How to check and render it

With LikeC4 1.61.1, from the root of the repository. The first may not print `ERROR` or `Invalid`; the second opens the
views in a browser; the third needs Playwright's Chromium.

```
npx --yes likec4@1.61.1 validate docs/architecture
npx --yes likec4@1.61.1 start docs/architecture
npx --yes likec4@1.61.1 export png --flat --description -o <folder> docs/architecture
```

A change that adds a part, or a way for one part to reach another, changes the model too. For the layers the test says so. A new
file gets its place in `layers.c4`, and `uses.c4` is written again with

```
OVDJ_WRITE_USES=1 cargo test -p ovdj-engine --test architecture
```
