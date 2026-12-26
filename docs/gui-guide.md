# GUI guide of OV DJ

How every screen of OV DJ Desktop and OV DJ Web is made, and the keys of the Stream Deck where they can follow. Mockups, UI pull
requests and reviews point here and say which **tier** their controls are.

It is written from what the app does today and what was decided in the acceptance test. Where the app does not follow it yet,
the issue that fixes it is named. Section 8 has them all.

**The person we design for** is a parent on music duty: untrained, looking at the ice, in a cold and loud hall, with a second to
find the button. Whoever prepares the venue has time. That difference decides most of what follows.

Sizes in px are the app's own, before the system's scaling. 44 px is 10 mm on a 14-inch laptop of 1366 × 768, 8 mm on a 15.6-inch
one of 1920 × 1080 without scaling, and 8.5 mm on an iPad.

## 1. Size by urgency

How fast and how surely a control must be hit decides its size and its place, not how often it is used or how much it does.

| Tier | Examples | Size (#351) | Where |
|---|---|---|---|
| **Live, seconds** | The goal shortcuts, Announce | M or L | In-game, first in view |
| **Live, regular** | Other shortcuts | S or M | In-game |
| **Fixed** | Pause, Stop music, Stop now | Small, 126 × 44 px | In one bar at the bottom of every page, always at the same place |
| **Deliberate** | Transitions (#419), a lane's switches, PFL in the Mixer | XS or S, symbol only | Beside what they change |
| **Planning** | Set list, Media, Automation & Alerts, Setup | Ordinary buttons and fields | Pages away from In-game |

The sizes are places on In-game's grid of 6 × 3 cells. On a screen of 1366 × 768, with the
room for the bar (#419):

| Size | Cells | px |
|---|---|---|
| L | 2 × 2 | 402 × 310 |
| M | 2 × 1 | 402 × 148 |
| S | 1 | 194 × 148 |
| XS (#419) | a quarter | 90 × 67, the button in it 67 × 67 |

- **What we ship follows the table.** A venue may make a goal shortcut an S; it is their hall.
- **Unsure which tier? Ask what a miss costs.** A second of the wrong song in the arena is live. A setting that can be made again
  is deliberate.
- **A small control is no fault.** Transitions are planned, not found on a second's notice. Making them large takes room from what is.
- **Pause, Stop music and Stop now are not the most critical controls** (the owner, 2026-12-26), so they are small. They are found by
  their place and their look instead: they never move, and nothing else looks like them. They are solid capsules with a symbol
  and a word, where a shortcut is a panel with a cover or an edge. No other control may have that shape.
- **Fixed means** that a venue cannot move, resize, edit or remove them. Whoever wants Stop music or Stop now larger adds a
  shortcut with that action.
- Between a fixed control and the next one there are at least 12 px.
- **The bar** (#419) says what plays and the time left, beside the three. It is 52 px high, over the bottom strip of the page.
- **It is shown only while something is heard in the arena:** a song, a sound effect or Spotify. A horn alone shows it. It stays while
  a song is paused, as Resume is there. When nothing plays it is hidden.
- In-game keeps its room free, so that no shortcut moves when it comes or goes.

## 2. Hit targets

| | Least size | Least gap |
|---|---|---|
| Finger: In-game, OV DJ Web, any screen used by touch | 44 × 44 px | 8 px |
| Mouse: the planning pages | 28 × 28 px | 6 px |
| On a phone, a shortcut | 84 px high | 8 px |

- **What counts is the area that takes the press,** not what is drawn. A small switch or symbol gets a larger area round it, and a
  switch's text is part of it.
- A press goes to the control itself, never to something inside it, and is not lost when the screen redraws.
- What is dragged moves after 8 px with the mouse, and by touch after a hold of 0.35 s, so that a swipe scrolls.
- A list keeps its place while it is looked at: nothing moves under the finger.

## 3. Symbols and words

| Tier | On the control |
|---|---|
| Live, fixed | **A word**, with or without a symbol. The name is the largest text on it |
| Deliberate | **A symbol alone** is enough, with a tooltip that names it |
| Planning | A word. A symbol alone only for what every program has: close, search, plus and minus |

- **If a newcomer must understand it at once, it has a word.**
- The tooltip says the name first, then the setting: "Crossfade, 4 s". It comes after 0.3 s.
- A symbol means one thing in the whole app, and a thing has one symbol. They all come from one set: lines of one width on 24 × 24.
  Desktop, Web and the deck draw the same ones.
- Words are short and plain: "Stop now", not "Terminate playback". The same thing has the same name on every page, on the deck and
  in the documents.
- A button says what it does ("Load", "Save as…"), not "OK" or "Yes". "…" means that something is asked first.
- Every text can be translated, and Swedish is often longer: leave a third more room.

## 4. States and colours

**A colour never says it alone.** There is always a word, a symbol or a shape too: colours differ between screens, and not everyone
sees them.

### What a shortcut or a lane shows

| State | Word | Mark | Colour |
|---|---|---|---|
| Playing | PLAYING | A whole edge, filled as far as the song has come | Orange |
| Paused | PAUSED | A dashed edge | Orange |
| Ready | CUED | None | Teal |
| Comes back or takes over after this one | NEXT | A dashed edge when it is covered | Violet |
| Covered by another, and not next | COVERED | A dashed edge | Orange |
| Nothing to play | Nothing cued | The name is dimmed | Gray |
| The file is gone | MISSING, or "SKIPS 1 MISSING" | In Set list also over the cover | Yellow |
| Armed (#419) | The tooltip | The whole button is lit | White; dark in the Light look |
| Heard in the headphones | HEADPHONES ONLY in the bar | Headphones on the shortcut, a tint over the screen | Blue |
| Not delivered | "Not delivered · press again" | A red edge that stays | Red |
| Refused | Why, in a notice | A red edge, once | Red |
| Locked (#351) | Edit | A closed lock | None |

### What the colours mean

| Colour | Dark | Light | Means |
|---|---|---|---|
| Teal | `#5fe0d4` | `#0f665f` | Ready, chosen, the main button |
| Orange | `#f0a050` | `#a33a0e` | Sounds in the arena now |
| Violet | `#a99cf0` | `#4b50a3` | Comes next |
| Green | `#4ad07a` | `#4f5f00` | In order: connected, online |
| Yellow | `#f0c94a` | `#735400` | Look at this, it can wait: missing, not saved |
| Red | `#e0605a` | `#ad1c17` | Wrong, or takes something away. Filled `#d32020`: Announce is on |
| Blue | `#4f9dff` | `#1d5fc4` | The headphones, and nothing else |
| White or dark, lit | `#eef3f4` | `#073642` | An armed transition, and nothing else |

- **A lane has a colour of its own**, for its icon and the bar at its end, and may have any. It says *which* lane, never *what state*:
  the state has its word and its edge. So Home goal may be orange also when it is silent.
- **On the Stream Deck** a key is too small for an edge: the one that plays is filled with its lane's colour and says the time left.
- Text has a contrast of at least 4.5 : 1 against what is behind it, in both looks. On a panel in the Dark look the red
  `#e0605a` is just under that: it is for edges and fills, and red words are `#f3a29c`.
- Every new screen is looked at in Dark and in Light before it is shown.
- Something that cannot be pressed is dimmed, and says why where there is room: "Nothing plays".

## 5. Safety

- **A live control acts at the first press.** No question, no dialog, no "are you sure".
- **Nothing covers a live control.** What comes by itself (a notice, a warning, an alert) stands where no control is, or lets
  presses through. What asks something during a game goes away by itself and has a sensible answer when nobody gives one.
- **Stop now always works** while something is heard, whatever is open and also while In-game is being edited, and it can never be
  removed. Stopping never depends on the bar: Esc is Stop music, and the Stream Deck keeps its Stop keys.
- **What takes something away asks once more,** on the same button: it turns red and says "Click again". It goes back after 4 s. For
  what can be undone with Ctrl+Z, do not ask.
- **While music plays, what would stop it is refused** or asks once more, and says so: "Stop the music first". It never stops the
  arena silently.
- **In-game is locked** (#351). Edit unlocks it, and it locks again when the page is left or music starts from it. No
  shortcut plays while it is unlocked, but the fixed controls work.
- **A press that did not reach the box is said,** on the button that was pressed. It is not sent again by itself: a goal song 20 s
  late is worse than none.
- What went wrong is told in plain words with what to do, not with a number.

## 6. Motion

Motion shows that something changed, or where it went. It is never there to look good at the cost of a second.

| | At most |
|---|---|
| The new page is there after a click in the menu | 100 ms |
| The change of page, and the bar that comes or goes | 150 ms |
| An answer to a press | At once, over 80 ms |
| Things that make room for a drag | 120 ms |
| A fader moved by someone else | 160 ms |
| The ring at a goal | 0.45 s, once |

- **A press never waits for motion.** What was pressed works from the first frame.
- **Nothing flashes.** Nothing goes on and off more than twice a second, and nothing large does so at all. The beat (#406) is a soft edge.
  The alert key on the deck, half a second on and half a second off, is the most there is.
- What moves for long, as the beat, can be turned off in Setup › Look. When the system asks for less motion, nothing moves.
- The splash and the deck's greeting end at a press.

## 7. Following the platform

Do what the person's other programs do. Where we differ, it is written here.

| | |
|---|---|
| **Esc** | Closes what is open, or lets go of what is dragged. **Ours:** with nothing open it is Stop music |
| **Space** | **Ours:** in In-game, a press of the shortcut that plays. In Media and Set list it plays and stops what is chosen |
| **F1 to F8** | **Ours:** the first eight shortcuts, on every page, but not while typing |
| **F11** | Full screen |
| **Tab, Enter** | Go to the next control, and press it. The control in focus has a ring |
| **Ctrl+Z, Ctrl+Shift+Z** | Undo and redo, in Set list |
| **Right-click** | A menu for what is under the mouse. Everything in it can be reached in another way too |
| **Double-click** | Opens, never the only way |
| **Tooltip** | For every symbol without a word |

**On a touch screen** there is no right button and no mouse over things:

- A long press opens what a right-click does.
- What a tooltip says is also in that menu or in the editor.
- Nothing is shown only while the mouse is over it.

## 8. Where the app does not follow it yet

Found by reading the code and in the acceptance test.

| What | Section | Issue |
|---|---|---|
| A lane's five switches under its name are 26 × 23 px to press; a low lane has no room for more | 2 | #422 |
| Songs, lanes and what is drawn on a wave are moved by the mouse or a finger only | 7 | #422 |

## 9. For a mockup or a UI pull request

Say these in the description:

1. **Which tier** is each new control, and what does a miss cost?
2. Its **size** in px, and the gap to the next one.
3. **Word or symbol**, and the tooltip.
4. Its **states**, with the words and colours of section 4. A new colour needs a reason.
5. What happens while **music plays**, and what is **refused**.
6. How it is reached **by touch** and **by keyboard**.
7. A picture in **Dark** and one in **Light**.
