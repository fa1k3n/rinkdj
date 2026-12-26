# OV DJ Desktop desktop client (Qt)

The Qt 6 desktop app of OV DJ Desktop, a screen of the OVCP server `ovdj-engine` ([ovcp/README.md](../../ovcp/README.md)): In-game, Set list, Media, Mixer, Automation, Sessions, Game type and Setup, in a Dark and a Light look. It talks OVCP over TCP. Requirements: [requirements/02-dc-desktop-client.md](../../requirements/02-dc-desktop-client.md).

## Build and run (Fedora)

```sh
sudo dnf install cmake ninja-build gcc-c++ qt6-qtbase-devel qt6-qtdeclarative-devel hidapi-devel cargo alsa-lib-devel
cmake -S clients/qt -B clients/qt/build -G Ninja
cmake --build clients/qt/build
clients/qt/build/ovdj-desktop                       # the OVCP server at 127.0.0.1:5270, or as set in Setup › Server
clients/qt/build/ovdj-desktop --ovcp nuc.local:5270  # another OVCP server, for this run only
```

The first time it opens, a tour of seven steps goes over the app and sets it up for basic use (#295, `qml/Tour.qml`; the mark is the key `tour-seen`). Setup › Look › Show the tour again starts it later.

Settings (skin, cover art, the server's address, the controllers) are kept in `~/.config/ovdj-desktop/desktop.ini`. The OVCP server's address is the key `ovcp` there (default `127.0.0.1:5270`), set in Setup › Server, and `ovcp-name` the name the client says HELLO with (default `desktop-<hostname>`). A server on another computer asks for its PIN once (#208); the token it gives is kept in `~/.config/ovdj-desktop/paired.json`.

### Controllers (#435)

Setup › Controllers has a list of the controllers used on this computer, any number of each kind. It is kept in the key `controllers`, as JSON: `[{"id": 1, "kind": "deck", "serial": "CL12…", "device": "Stream Deck XL", "model": "xl", "name": "", "on": true, …}]`, each with its own settings beside. `kind` is `deck`, `midi` or `shuttle`.

- `src/control.*`: one of them and its settings; `src/controls.*`: the list, what drives each (`StreamDeck`, `Controller`, `Shuttle`), and what the pages hear of them all; `src/devices.*`: what is plugged in, by serial number. A MIDI one's is `NAME/SERIAL`. Units without a serial number are `#1`, `#2`, in the order of where they are plugged in, and keep their number while they are open. Windows tells no serial number of a MIDI one.
- One that is off, or not known yet which one it is, is not opened.
- The keys from before (`deck`, `deck-keys`, `controller`, `shuttle` and theirs) are carried over at the first start (`Settings::controllersFromBefore`). Such a controller has no serial number until one of its kind is found.
- With `OVDJ_DECK_DEVICE`, `OVDJ_MIDI_DEVICE` and `OVDJ_SHUTTLE_DEVICE` set to `fake` they are in memory (`FakeBus`), one of each from the start; the automation port's `controllers` op plugs in more and pulls them out.

### A DJ controller (#273)

A class-compliant USB MIDI controller, added in Setup › Controllers, plays the shortcuts. Its layout is taught: press Set, then the control. It is kept as `layout` and can be saved as a file:

    {"ovdj-controller": 1, "decks": {"a": "Break music", "b": "Home goal"},
     "controls": {"a.play": "note:0:11", "a.level": "cc:0:19", "pad:Goal horn": "note:7:0"}}

A control is `note:CHANNEL:NUMBER`, `cc:CHANNEL:NUMBER` or `bend:CHANNEL`, with channels from 0. The functions are `a.` and `b.` with `play`, `pfl`, `level`, `then` (hand over) and `load` (adds the song chosen in Media), `browse` (a knob without ends: goes through the songs in Media), `ear.blend`, `ear.level`, `stop`, `stopnow`, `announce` and `pad:NAME`. A light is told by the same message as its button sends, 127 for on and 0 for off. Linux: the ALSA sequencer (`/dev/snd/seq`, open to whoever sits at the computer). Windows: winmm. `OVDJ_MIDI_DEVICE=fake` gives a controller in memory, for the tests.

### The ShuttlePRO (#384)

The app uses a Contour ShuttlePRO v2 (USB 0b33:0030) that is added in Setup › Controllers through hidapi, as it does the Stream Deck; the udev rule `packaging/60-ovdj-shuttlepro.rules` lets the user open it, and keeps the desktop from taking it for a mouse. A report is five bytes: the ring (−7 to 7, signed), the jog (a counter that goes round at 256), one unused, and the 15 buttons, a bit each, the lowest first.

- `src/shuttledevice.*`: the device, one in memory, and what the reports say (`ShuttleState`); `src/shuttle.*`: its buttons, and what is heard; `src/hid.*`: hidapi for two threads. The page with the song moves its line (`wind()` in `OvcpMediaView.qml` and `LanePlayer.qml`).
- What is heard is `PLAY PFL clip SEEK ms LENGTH 140`, one piece at a time, every 80 to 100 ms: the engine plays them as any song in the headphones, and knows nothing of the wheel. At the song's own speed it plays on by itself, until the ring is let go (`STOP PFL`).
- The buttons are kept as `{"FUNCTION": BUTTON}` as `buttons`: `play`, `in`, `out`, `prev`, `next`, `announce`, `then` (hand over), `stop` and `pad:NAME`.
- `OVDJ_SHUTTLE_DEVICE=fake` gives one in memory; the automation port's `shuttle` op says its reports.

### The Stream Deck (#81)

The app drives each Stream Deck that is added in Setup › Controllers itself: there is no separate program. Its keys are worked out from the In-game view's state of the server (`OvcpGame`), and its presses go out on the app's own OVCP connection, as the In-game screen's do. The deck is looked for every 2 s (plugged in later, or unplugged and plugged back, it is found again) on a thread of its own, through hidapi (hidraw; the udev rule `packaging/60-ovdj-streamdeck.rules` lets the user open it). Switched off, or when the app quits, its keys go blank and the deck is let go, so another program (Bitfocus Companion) can use it. Settings shows whether a deck is plugged in, and sets its skin and brightness (`skin`, `brightness`). Announce on the deck takes the music to the In-game screen's level.

The keys are one grid of columns × rows (#139), up to 8 × 4 and as large as the deck plugged in until another size is chosen (`size`); the XL (32 keys), the 15-key deck (MK.2, Original v2), the Neo, the Mini and the Pedal (keys without pictures) show its upper left part. The deck's settings have the deck editor: click a key and choose what it does, or drag it onto another key to trade places; Standard layout puts it back. The keys are kept as `keys`, by column and row; a layout from before there was one grid (`deck-layout-xl`, …) is taken over for that size. A Commands key sends OVCP lines of your own, in order, with a name and an icon; an error shows on it for 3 s. Only the XL has been tried on hardware: the others follow Elgato's protocol as python-elgato-streamdeck documents it (`src/deckdevice.cpp`). Requirements: [requirements/04-sd-stream-deck.md](../../requirements/04-sd-stream-deck.md).

- `src/deckkeys.*`: what each key shows and sends; `src/deckrender.*`: the key pictures (QPainter, the skins of `skins.json`, the pictograms of `qml/Icon.qml` and OVCP's lane icons; a lane's own icon is SVG path data, parsed and drawn as one path clipped to its box, never as markup); `src/deckdevice.*`: the deck on USB, and a fake one; `src/streamdeck.*`: the deck in the app.
- `OVDJ_DECK_DEVICE=fake` uses a deck in memory (the Robot tests); the automation port's `deck` op presses its keys and writes their pictures.

#### The keys

The standard layout of 8 × 4 keys:

    0  1  2  3  4  5  6  7    lane pads: by channel (group), the highest layer first
    8  9 10 11 12 13 14 15    Stop music, Pause/Resume, Announce | now playing: lane, title, time left | – | Stop now
    16 … 23, 27 … 31          more lane pads
    24 25 26                  the transitions: Cut, Crossfade, On the beat (#419)

With the standard game type the top row is Home goal, Away goal, Penalty, Power play, Break music and
Intermission, and Crowd SFX starts the third row. A lane key shows the lane's own colour
(`COLOR`) and icon (`ICON`: a built-in name, drawn with the deck's pictures, or SVG path data, drawn as one path
clipped to the icon's box) when the server has them; without them the key picks both by the lane's name, as
before. The keys are worked out from the server's state only, never from the deck's own presses, by the same rules as the web screen (`clients/ovcp-web/app.js`):

| Key | Sends |
|---|---|
| A lane pad | `PLAY ch-layer`; when it plays, `STOP ch-layer MIX 800`. Shows the lane's name, and Cued (with the song), the time left (lit), Covered, Paused or Nothing cued (gray) |
| Stop music | `STOP ch-layer MIX 800` for every sounding or covered lane, the lowest layer first on each channel |
| Stop now | The same with `MIX 0`; set apart at the end of the row |
| Pause / Resume | `PAUSE` or `RESUME` of the top lane that plays (never a toggle) |
| Announce | `MIXER c DUCK 0.20 300` on every channel; lit while ducked, and then `MIXER c DUCK 1.0 800` |
| Cut, Crossfade, On the beat | `TRANSITION ARM CUT`, `CROSSFADE 4000`, `BEAT 8`; the armed one is lit. "The next in turn" goes through the three |
| Commands | Its own OVCP lines, in order |

Without the
server every key is gray and does nothing, and the now-playing key says "Not connected".


### In-game (#14) and the other views (#23)

**Game types.** The Game type view has the pads of a game and the songs loaded on them, saved as presets such as
"F14 - Brinken": files in `Documents/OV DJ`, to copy to another computer or share. A preset is a game type as the server
reads it (`ovcp/README.md`), plus `client`, which is this app's alone and never sent to the server:
`{"pads": [{"lane": "1-60"}, {"lane": "1-25", "show": false}], "buses": [1, 2]}`, the pads' order on the screen, those not
shown in In-game and on the Stream Deck, and the buses shown (all without `buses`).

In-game is the OVCP screen in the reference look of the approved mockups (`design/ux/14-*.png`), with the behaviour of the web screen (`clients/ovcp-web`, requirements/05-rw-ovcp-web.md). It has the score bar, now playing, the shortcuts, Announce, the transitions, and the Game sheet dock with events and line-ups from OVR. Requirements DC-21 to DC-36. The Set list, Media, Sessions and Settings (`OvcpViews`, `src/ovcpviews.*`, and `Ovcp*View.qml`) keep the app's own look and talk OVCP too (DC-37 to DC-49); Settings › Game type is `OvcpGameTypes`. Under every page, while something is heard, is the bar with Pause, Stop music and Stop now (`NowBar.qml`, #419). There is no Deck view: the Stream Deck shows its keys on the deck itself.

- `OvcpGame` (`src/ovcpgame.*`) is the screen's model on `OvcpClient`: what it shows, from the server's state and events only, and what its presses send. A press with no reply in 3 s is marked "Not delivered"; pressed again, it goes with the same REQ id. The rules are in `src/ovcprules.*`, the same as the web screen's.
- Its lists are `KeyedModel`s (`src/keyedmodel.*`). Rows are kept across updates, so a tap is never lost to a redraw (#12).
- Covers, team crests and the arena picture are drawn in C++ (`src/ovcpart.*`), so they show with every scene graph backend. The Barlow font and the arena picture come from `clients/ovcp-web`.
- The QML is `qml/OvcpInGame.qml` and the `Ovcp*.qml` parts. The look's tokens are in `OvcpLook.qml`: Dark and Light. Shortcut text (Small, Medium, Large) is set in Settings › Look.
- To try it with a game from OVR without a server: `node clients/ovcp-web/dev/fake.mjs --tcp 5280`, then `ovdj-desktop --ovcp 127.0.0.1:5280`.

### The OVCP terminal

`OvcpClient` is the client's one OVCP connection: TCP to the OVCP server, `HELLO 0.1`, `SUBSCRIBE`, and a cache of the lanes, match events, session, clips and sessions. It reconnects by itself, and every line it sends carries a `REQ` id. It sends a keepalive `PING` every 5 s, because the server closes a connection that is silent for 15 s. A PING with no reply within 10 s counts as a lost connection: the client connects again and says HELLO and SUBSCRIBE again. A hidden debug console shows that connection's traffic and lets you type OVCP commands. Open it with **Ctrl+Shift+T**, or with `--ovcp-terminal` at start. No screen shows or mentions it. In the console:
- → is a line sent, ← a reply, ⇐ an event.
- Tab completes commands, keywords, lanes (by address or name), clips, streaming tracks (by title or artist, shown as "title – artist", put in as their `spotify:track:…` id), match event ids and session names.
- Up and Down go through the history.
- "No TIME" hides the TIME events, and Pause stops the scrolling.
- The keepalive PINGs are hidden unless "Keepalive" is on.

## Layout

- `src/`: C++. `OvcpClient` is the OVCP connection: `ovcpline` (splitting and quoting) and `OvcpFramer` (replies, lists, events) are its parts, and `OvcpLog` and `OvcpCompleter` belong to the OVCP terminal. `Settings`, `Util`, the image providers (`OvcpArtProvider` and the others in `ovcpart`) and `Automation` (the test port) are beside them.
- `sound/`: this computer's own sound (#90), a Rust library that CMake builds with cargo: the headphones' mix from OV DJ's `/sound` (`lib.rs`), the speaker's microphone to the arena (`voice.rs`, #158), and from the crate `link/`, which the server uses too, a buffer between the two clocks (`buffer.rs`), and the output (`card.rs`). `DeskSound` is its Qt side. `cargo run --release -p ovdj-desktop-sound --example listen` tries it from a terminal. With `OVDJ_SOUND=null` in the environment no output is used (the tests).
- `qml/`: the views. `Rink` is the skin singleton; its tokens are in `skins.json`.
- `fonts/`: Antonio, the LCARS font (SIL Open Font License, `fonts/OFL.txt`).

## Tests

```sh
cd clients/qt/build
ctest -L unit --output-on-failure    # Qt Test: tests/tst_*.cpp
ctest -L robot --output-on-failure   # Robot Framework: tests/robot (needs
                                     # cargo build --release -p ovdj-engine --features server,spotify
                                     # and node first)
```

The unit tests check the OVCP connection, In-game and the other views against a fake OVCP server, the OVCP terminal's completion and log, the helpers, the pictures, the settings, the skins' contrast, the automation port, and the Stream Deck: its keys and what they send, their pictures in every skin, and the deck in the app against a fake OVCP server with a fake deck. `OVDJ_DECK_PNG=DIR build/tests/tst_deckkeys` writes every key in every skin to DIR, to look at.

The Robot tests start the client without a screen (`QT_QPA_PLATFORM=offscreen`) and drive it through its automation port, which only exists when the client is started with `--automation PORT` and only answers on 127.0.0.1. Each suite has its own server on free ports: a real `ovdj-engine` (demo clips, fake audio; `target/release/ovdj-engine`, or `$OVDJ`), or for suite 13 the web screen's fake server (`node clients/ovcp-web/dev/fake.mjs --tcp`, a game from OVR with invented names), so a test never reaches a real server on this computer. The Stream Deck is a fake one in memory (`OVDJ_DECK_DEVICE=fake`). The suites:

- `10_ovcp_terminal`: the OVCP connection and the hidden terminal.
- `45_controllers`: the list of controllers: added once each, two of a kind, off, renamed, removed, carried over.
- `31_controller`: a DJ controller: its controls are taught, play and set levels, and its lights follow the server.
- `11_stream_deck`: the Stream Deck in the app: on and off, its keys from a real server, presses, the grid and the deck editor, a key with commands.
- `12_ovcp_ingame`, `13_ovcp_game_sheet`: In-game, its pads, the Game sheet, the sound banners.
- `14_ovcp_views`: Set list, Media, Sessions, Settings and Game type.
- `35_undo`: the Set list's undo, and a cut that is healed.
- `33_mixer` and `34_mixer_meters`: the mixer, and its meters on real sound sent over the network.
- `38_automation`: the page Automation & Alerts: an alert in In-game, the clock by hand, a hand-over added there and done at the end of a song, a script of the venue's own, and that no script is changed from there.
- `15_ovcp_desktop`: the server's address, the automation port, keys while typing, skins, cover art, text shown as text, a change from another OVCP client.
- `16_ovcp_spotify`: the Spotify login and links, against `ovdj-engine --spotify-sim`.
- `17_ovcp_waveform`: Media with a real music folder: the waveform.

Each test is tagged with the requirement IDs it checks, so `tests/robot/run.sh --include DC-41` runs those of one requirement. The first run makes a venv in `tests/robot/.venv` with what `tests/robot/requirements.txt` lists. Results, with screenshots, end up in `build/tests/robot-results` (via ctest) or `tests/robot/results`.
