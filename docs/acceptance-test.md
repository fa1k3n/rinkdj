# User acceptance test of OV DJ

This is the test you do by hand, to accept everything built so far. OV DJ Engine is the box: the
server that plays the music. OV DJ Desktop is the desk: the app you press. OV DJ Web is the web screen: the box's own page for
a phone or a tablet.

**How to use it**

- Do the preparation once. Then take the parts in any order, but do part A first.
- In a step, the text after → is what should happen.
- Write the result in the table at the end, or tick the test in issue #212.
- If a step fails, write down the test number, the step and what you saw. That becomes an issue. Go on with the next test.
- **[HW]** marks a test that needs hardware. **[2 PC]** marks a test that needs a second computer.
- The words in bold are the words on the screen.
- "OVCP terminal" is the hidden window in OV DJ Desktop where you type commands: **Ctrl+Shift+T**.

The steps are for the version this file came with: every change to OV DJ changes its steps here too.

## 1. Prepare once

### 1.1 What you need

| Thing | For |
|---|---|
| The laptop with Fedora | parts A to F |
| A second computer with Fedora (the box) | parts D and F |
| A Stream Deck (the XL is the one tried so far) | part B |
| A phone, and a tablet if you have one | parts C and G |
| Wired headphones, and a USB sound card or a USB headset | A28 to A31, parts D and E |
| A microphone (the laptop's own will do) | part D and E3 |
| A USB stick, FAT or exFAT, with a name | part F |
| Loudspeakers and an amplifier in the arena | part E |
| A Raspberry Pi 4, its power supply and a **spare** SD card | part G |
| A computer with Windows 10 or 11 | part H |
| Spotify Premium and Firefox on the box | A32 to A35, F3 |

### 1.2 Install

Choose one way for each computer.

**The development build (your laptop).** On the build computer: `bash ~/rinkdj-tools/dep.sh LAPTOP-ADDRESS`. It installs the
services `ovdj-engine-dev` and `ovdj-desktop-dev`, and **OV DJ Desktop (dev)** in the app menu.

**The packages (a second computer, the Pi, Windows).** Take them from
<https://github.com/fa1k3n/ovdj/releases/tag/nightly>.

1. Check first that the release is new enough: its text or file names must show a commit from the merge of
   [#254](https://github.com/fa1k3n/ovdj/issues/254) or later, and the list
   must have a `…windows-x64.exe`, an `ovdj-engine-….aarch64.rpm` and an `ovdj-kit-….noarch.rpm`. If not, start the workflow
   **Nightly RPMs** on GitHub (Actions, on main) and wait for it.
2. Fedora: `sudo dnf install ./ovdj-desktop-*.x86_64.rpm ./ovdj-engine-*.x86_64.rpm` (take the files for your Fedora release).
3. Start the box: `systemctl --user enable --now ovdj-engine`. Start the desk: **OV DJ Desktop** in the app menu.

In the tests the services are called `ovdj-engine-dev` and `ovdj-desktop-dev`. With the packages, write `ovdj-engine`, and start and quit
OV DJ Desktop by hand.

### 1.3 Keep your own data safe

Do this before anything else. It moves your own set-up aside, and you put it back at the end (1.7).

```sh
systemctl --user stop ovdj-engine-dev ovdj-desktop-dev
B=~/uat-backup; mkdir "$B"
mv ~/.local/share/ovdj "$B/data"
mv ~/.config/ovdj "$B/config-ovdj"
mv ~/.config/ovdj-desktop "$B/config-ovdj-desktop"
mv "$(xdg-user-dir DOCUMENTS)/OV DJ" "$B/presets"
```

"No such file" for one of them is fine. If `mkdir` says that the folder exists, stop: you have a backup already.

To stay logged in to Spotify, copy the login back: `mkdir -p ~/.local/share/ovdj && cp -a ~/uat-backup/data/spotify ~/.local/share/ovdj/`

### 1.4 The music folder

Make `~/uat-music` and copy real songs into it. Do not move them.

```
~/uat-music/goals/    3 songs or more
~/uat-music/pause/    5 songs or more, some loud and new, some quiet and old
~/uat-music/sfx/      2 or 3 short sounds: a horn, a cheer (with `horn` and `applause` in their names)
```

At least one song should have a cover, and most should have an artist and a style in their tags.

### 1.5 default.toml

Write `~/.config/ovdj/default.toml` (make the folder first). Put your own user name in `media`.

```toml
[paths]
media = "/home/YOU/uat-music"

[ovcp]
address = "0.0.0.0"

[[channel]]
id = 1
name = "Music"
output = "default"

[[channel]]
id = 2
name = "Effects"
output = "default"

[ovr]
district = 15
```

Each channel is a bus, as the screens call it: channel 1 is the music, channel 2 the sound effects. The box reads the file only when it starts, so restart it after every
change: `systemctl --user restart ovdj-engine-dev`. Its log is `journalctl --user -u ovdj-engine-dev -f`.

`0.0.0.0` lets phones and other computers in. If they cannot reach the box, open its firewall:
`sudo firewall-cmd --add-port=5270-5271/tcp` (until the next restart of the computer).

### 1.6 Reset to a clean state

Do this at the start of a part, or when a test has left things in a mess. It removes only what the tests made. It keeps the
Spotify login and what is known about the songs.

```sh
systemctl --user stop ovdj-engine-dev ovdj-desktop-dev
test -d ~/uat-backup && find ~/.local/share/ovdj -mindepth 1 -maxdepth 1 ! -name spotify ! -name media-index.json -exec rm -r {} +
test -d ~/uat-backup && rm -rf ~/.config/ovdj-desktop "$(xdg-user-dir DOCUMENTS)/OV DJ"
systemctl --user start ovdj-engine-dev ovdj-desktop-dev
```

After a reset every phone and computer must be paired again. The first-time tour comes too: press **Skip** and **Close**, unless you
test it (A45).

**The tests name the buttons in English.** On a computer in Swedish the app starts in Swedish, also after a reset: the tour's buttons are then
**Hoppa över** and **Stäng**. Then choose **English** in **Ställ in › Utseende**. On a phone or a tablet, choose English in the menu in the
corner.

**The standard game** is what most tests start from:

1. Reset, and open the desk. → **In-game** has the seven shortcuts of **Hockey** by itself.
2. In **Media**, click the lane **Home goal** in the column **LANES**. Click a goal song and press **E**. Do it for three songs.
3. The same for **Break music** with four songs, and for **Penalty** with one.
4. In **Sessions**, write `UAT` under **Save as** and press **Save as**. Later you get it all back with **New game** on that
   session.

### 1.7 When all is done

Put your own data back.

```sh
systemctl --user stop ovdj-engine-dev ovdj-desktop-dev
mv ~/.local/share/ovdj ~/uat-data-old; mv ~/.config/ovdj ~/uat-config-old; mv ~/.config/ovdj-desktop ~/uat-desk-old
mv "$(xdg-user-dir DOCUMENTS)/OV DJ" ~/uat-presets-old
mv ~/uat-backup/data ~/.local/share/ovdj; mv ~/uat-backup/config-ovdj ~/.config/ovdj
mv ~/uat-backup/config-ovdj-desktop ~/.config/ovdj-desktop
mv ~/uat-backup/presets "$(xdg-user-dir DOCUMENTS)/OV DJ"
systemctl --user start ovdj-engine-dev ovdj-desktop-dev
```

Look that your own shortcuts and songs are there. Then you can delete the four `uat-…-old` folders and `~/uat-music`.

---

## Part A. The desk alone (the laptop)

Box and desk are both on the laptop. You hold the mouse and the keyboard, and hear the laptop's own speakers.

### A1. Start, splash and full screen

Covers: DC-16, DC-21, DC-37, DC-57, DC-70, DC-80, DC-104, RP-113
Needs: the laptop. Start from a reset (1.6).

1. Quit OV DJ Desktop and start **OV DJ Desktop (dev)** from the app menu. → With no window frame, a puck comes in from the left, a
   skate from the right and an orange bandy ball from above. Each goes round the record at once, and they sink into it as its grooves.
   Then the stick and the name **OV DJ** come. Under it stand the version, what it is doing, and who made it, from the first second.
2. Wait. → After 5 to 8 seconds, long enough to read it, the splash fades and the main window comes. The bar at the top says **Connected**. The
   first-time tour opens (A45): press **Skip** and **Close**.
3. Quit it, start it again and click on the splash. → It goes at once.
4. Look at the menu on the left. → In-game, Set list, Media, Mixer, Automation & Alerts, Sessions, Setup. Click each: the top bar and the menu stay
   the same, and the page fades in. In **In-game** the shortcuts come in one after the other. Go to In-game and press **F1** at once. →
   Home goal plays, though the shortcuts still move. Press **Esc**.
5. Press **F11**. → Full screen, no window frame. Press **Esc**. → It stays in full screen.
6. Quit with full screen on and start again. → It opens in full screen. Press **F11** to leave it.
7. Only if you have a big music folder (1000 songs): set `media` to it, stop the box, move
   `~/.local/share/ovdj/media-index.json` away and start. → The splash and the bottom line count: "Reading the music: 120 of
   2000". You can use the app meanwhile.

### A2. A new box gets the standard game type

Covers: DC-22, DC-42, DC-43, DC-152, RP-01, RP-62, RP-66, RP-70
Needs: a reset (1.6).

1. Open **In-game**. → You are asked nothing, and there is nothing to set up.
2. Look at it. → Seven shortcuts: Home goal (twice as wide), Away goal, Penalty, Power play, Break music,
   Intermission and, last, the sound effect Crowd SFX. Each has its own colour and icon and says **Nothing cued**.
3. Look for technical words. → No layer numbers, no channels, no commands anywhere.
4. Press **Home goal**. → A message says that nothing is cued. Nothing breaks.

### A3. Find songs and put them on shortcuts

Covers: DC-13, DC-52, DC-56, DC-64, DC-79, DC-103, RP-06, RP-39, RP-92, SE-16
Needs: A2.

1. Open **Media**. → Your songs with artist, name and length. A song with a cover shows it.
2. Type two words of a song in the search field, in the wrong order and in small letters. → The song is found. Accents do not
   matter: `e` finds `é`.
3. In the column **LANES**, click **Home goal**. → Its edge glows.
4. Click the song and press **E**. → "Added … to Home goal" stands in the middle of the window for a moment, and goes away by
   itself. The lane shows how many songs it has and how long they are, with the song's cover.
5. Right-click another song. → The lanes in the menu have their icons. Choose one. → The song is added there.
6. Copy a song into the folder with the name `goals/<b>Test<i> & Co.mp3` and find it (in a terminal, put the name in single
   quotes). → The name shows as it is written. It is not bold.
7. Now make the standard game (1.6, steps 2 to 4). The tests after this one need it.

### A4. Play and stop a shortcut

Covers: DC-23, DC-24, DC-69, RP-07, RP-11, RP-16
Needs: the standard game.

1. In **In-game**, press **Home goal**. → It plays at once and says **PLAYING**. At the top stand the song, "Home goal" and the
   time. The time is only there, not on the shortcut.
2. Press **Home goal** again. → It fades out in about a second. Its cover, its name and **PLAYING** stay until it is silent. Then the
   next goal song is shown, with
   **CUED**: the shortcut that **Space** plays. Play and stop **Penalty**. → **CUED** is on Penalty, and on no other. Play and stop
   **Home goal** again.
3. Press **F1**. → Home goal plays the next song. **F2** to **F7** are the other shortcuts in their order on the screen.
4. Press **Space**. → It stops. **Space** again → the next goal song plays.
5. Press **Pause** at the top. → The shortcut says **PAUSED**. Press **Resume**. → It goes on from the same place.
6. Press **Esc**. → The music fades out.
7. Press **Home goal** past its last song. → Its first song is next again: a shortcut does not run out of songs.

### A5. A goal covers the break music, which comes back

Covers: RP-02, RP-03, RP-05, RP-10, RP-19, RP-56, RP-57, RP-99, RP-171
Needs: the standard game.

1. Press **Break music**. Let it play for 10 seconds.
2. Press **Home goal**. → The break music fades under the goal song. Break music says **COVERED**.
3. Press **Home goal** to stop it. → The break music comes back where it was, not from the start.
4. Press **Home goal**, then **Stop music**. → All goes silent. The break music does not come back.
5. In **Media**, give two songs of Break music an end after about 15 seconds (A15, step 3), so that you need not wait.
6. In **In-game**, press **Break music**. Touch nothing in **Set list**. → At the end of each song the next one comes in over
   about two seconds, as loud halfway as before. That is also so after the songs that you gave an end.
7. Let it run past its last song. → It starts over with the first. Press **Stop music**.
8. Now start it the other way: in **Set list**, click one of the two songs with an end, and press the round Play button. → The
   next song follows here too. (It stopped there before: [#227](https://github.com/fa1k3n/ovdj/issues/227). If step 6 stops at
   such a song, write that in the issue.)
9. Stop the music. In **In-game**, press **Break music**. When about 3 seconds are left of a song that you gave an end, press **Home
   goal**. → The break music fades out, and then you hear only the goal song: no new break song starts under it. Try three times. Press
   **Home goal** to stop it. → The break music goes on.

### A6. Sound effects, and the buses

Covers: DC-25, DC-117, DC-124, RP-13, RP-150
Needs: the standard game, sounds in `sfx/`.

1. Open **Set list**. → The lanes stand under two headings, **Music** and **Effects**, and it says: "Lanes in the same bus take
   turns. Buses play together."
2. Press **+ Add a sound effect** at the heading Effects. → A dialog, **New lane**, with its name marked. Write `Horn`, choose a colour and
   the horn's icon, and press **Add lane**. → **Horn** stands under Effects. No other lane has got a new name. The
   songs are in the list at the left (the first button at the top opens and closes it). In its search field, **Search, or paste a
   link**, write `applause`, and drag the sound to **Crowd SFX**. Write `horn`, and drag one to **Horn**.
   → Both are ordinary shortcuts in **In-game**, after the music.
3. Play **Break music** and press **Horn**. → The horn sounds on top of the music. The music goes on.
4. Press **Crowd SFX**, and **Horn** while the cheer sounds. → The horn takes the cheer's turn: only the horn sounds, and the music goes
   on. Wait until it ends and press **Horn** again. → The same horn again.
5. Press **Crowd SFX** while it plays. → It fades out, as a song does.
6. Stop the music. In **Set list**, look at **Covers** and **Timeline**. → The same two headings and the same sentence. No channel
   numbers.
7. Drag the lane **Horn** by its name to the first place under the heading **Music**, and hold it. → You see where it will land. Let
   go. → It is there, with its sound. Play **Break music** and press **Horn**. → Now the horn covers the break music.
8. Play **Horn** and try to drag it back while it plays. → It does not move, and it says "Horn plays: stop it before you move
   it". Stop it and drag it onto the upper half of **Crowd SFX**. → It is first under **Effects**.
9. Press **×** at the heading **Effects**. → It stays, and it says how many lanes it has. Drag both lanes to **Music** and press **×**
   again. → The heading is gone, in **Timeline** too, and **Sessions** says "Changed since".
10. Press **+ Add a bus** at the top at the right. → It offers **Effects**, and no bus that is not in `default.toml`. Choose it, and drag
    the two lanes back. Press **+ Add a bus** again. → "Every bus of this server is shown."

### A7. Announce, Stop music and Stop now

Covers: DC-24, RP-05, RP-18, RP-148
Needs: the standard game. The microphone is off in **Setup › Sound**.

1. Play **Break music** and press **Announce**. → The music goes down. The button turns red and says **Announcing**, and how to get
   the music back.
2. Press it again. → The music comes back softly.
3. In **Setup › Sound**, drag **Music during announcements** to 40 %. Press **Announce** in **In-game**. → "Music at 40%", and it is
   louder than before. Put it back to 20 %.
4. Play a goal over the break music and press **Stop music**. → Both fade out. Nothing comes back.
5. The same again with **Stop now**. → Silence at once, with no fade.
6. In **Set list**, right-click **Home goal** and press **Edit lane…**, choose **Break music** and **8 s** under **Goes over to**, and press **Save**. Play **Home goal**, let
   it come to its end (A15 makes that short), and press **Stop now** while both sound. → Both are silent at once, and no shortcut says **PLAYING**.
7. Do it again with **Stop music**. → Both are silent within about a second. Choose **Nothing** under **Goes over to**, and save.

### A8. The landscape and the level meter

Covers: DC-59, DC-65, RP-97, RP-107
Needs: the standard game.

1. Play a song in **In-game**. → A landscape of lines moves from the song's name up behind the top bar and follows the sound.
2. Look at the round meter on the right. → A number in LUFS in the middle, and a ring that moves with the peaks: green, then
   yellow, then red.
3. Stop the music. → The meter shows "–" and the landscape goes flat.

### A9. Score, teams and game format by hand

Covers: DC-24, DC-46, DC-81, DC-118, RP-43, RP-86, RP-151
Needs: the standard game. **Setup › Game**: Game time **By hand**, Match data **Off**.

1. In **Sessions**, write two teams under **Teams**. Leave the second short name empty. Press **Use these teams**. → "Teams set".
   The short name is made for you.
2. Open **In-game**. → The strip at the bottom shows both short names, 0–0 and "By hand".
3. Click the strip. → A small box opens. Press **+** for home twice and **−** once. → 1–0.
4. Press **Next period**, then **Done**. → "Period 1".
5. Start a song and click the strip again. Press **Esc**. → The box closes, and the music goes on. Press **Esc** again. → The music
   stops.
6. In **Sessions**, under the teams, look at **Game format**. → **Seniors 3 × 20** is chosen, and a sentence says the same in words. Press
   **F14 2 × 20**. → The sentence says 2 periods of 20 minutes.
7. Click the strip in **In-game** and press **Next period**. → "Period 2", and the button now says **Overtime**. Press it. → The strip says
   overtime, and the button is gone. Press **Done**.
8. In **Sessions**, press **+ Own…**. Write `UAT cup`, 2 periods, 15 minutes each, an intermission of 10, overtime **None** and
   shootout **None**. Press **Save and use**. → It is in the list and chosen: "2 periods of 15 min. Intermission 10 min."
9. Restart the box, and press **New game** twice in **Set list**. → **UAT cup** is still chosen.
10. Press **Change it…** and **Remove**. → It is gone from the list. Press **Seniors 3 × 20** and **New game** twice.

### A10. The Set list: covers and playback

Covers: DC-60, DC-72, DC-74, DC-75, RP-09, RP-94, RP-99, RP-100, RP-102, RP-110
Needs: the standard game. Bottom button: **Covers**.

1. Open **Set list**. → One lane for each shortcut, with its songs as covers. The next song has a frame in the lane's colour. Under
   the lane's name: "4 songs · 14:20".
2. Click the third song of Break music. → It gets the frame. The songs do not change place.
3. Drag the first song to the end of the lane. → Its cover is in your hand, without a name. A faint copy shows where it will land, and the others make room.
4. Drag a song from the list at the left to **Penalty**. → It is added there.
5. Drag a song and press **Esc** before you let go. → It stays where it was, and music that plays goes on.
6. In **In-game**, start **Break music**. Go back. → The lane glows, moving bars say **PLAYING**, and beside it the time left goes down. Pause it:
   the bars stand still and say **PAUSED**. The lane has the border: it is chosen, though you started it in In-game.
7. Press **Space** twice. → The break music goes on, and pauses. No other lane starts. Stop the music. Click an empty part of the lane **Home goal**. → The lane gets a border. Press the round Play button at the top. →
   You hear the lane from its first song. Try the buttons next song, song before and to the start.
8. Click another lane. → What you heard stops.
9. Click a song and press **Delete**. → It is off the lane. It is still in the list at the left.
10. If you have a phone or tablet paired (C1), press **Media** on it and choose the shortcut **Penalty**. On the desk, drag a song of
    Penalty and hold it. Press **+ Add** at a song on the phone. → The song you hold stays in your hand, and the new one is at the end of
    the lane.

### A11. The bin, and moving lanes

Covers: DC-61, DC-71, DC-133
Needs: the standard game.

1. In **Set list**, drag a song. → A big see-through bin pops up at the bottom.
2. Hold the song over the bin. → The bin turns solid, its lid opens and its edge gets red. Let go. → The song is off the lane.
3. Drag a lane by its name to a place above another lane. Then drag it by an empty part. → The other lanes make room. In **In-game**
   its shortcut now comes right before that of the lane below it. The other shortcuts keep their order.
4. Drag a lane and press **Esc**. → It goes back.
5. Press **+ Add a lane** at the heading **Music**, write `Timeout` and press **Add lane**. → A new lane, and a new shortcut in **In-game**.
6. Double-click its name, change it and press **Enter**. → The new name shows in **In-game** too.
7. Drag the lane to the bin. → It asks "Remove the lane …?". Press **Keep it**. → It stays. Again, and press **Remove**. → It is gone.
8. Play **Break music** and try to drag its lane. → It does not move, no bin comes, and it says "Break music plays: stop it before you
   move it".
9. Press the button **Timeline** at the bottom and repeat steps 3 and 4. → The same.

### A12. The lane's switches

Covers: DC-61, DC-68, DC-69, RP-56, RP-98, RP-101, RP-104
Needs: the standard game. The switches are the small icons under the lane's name. Hold the mouse on one to read what it does, in a
small box beside it. The line under the lane's name does not change. The
one with the headphones is PFL: see A30.

1. Look at **Break music** in **Timeline**. → The first switch is on: "Plays on by itself". Between its songs is a double arrow.
   On **Home goal** it is off: "Each song waits for a press", and between the songs is a finger. Hold the mouse on the marks. → They say
   the same in words.
2. Switch the first on for **Home goal**. → The double arrow is there too. Play it to the end of a song. → The next follows by itself.
   Switch it off.
3. Go to **Covers**. Switch on the second (random order) for **Home goal**. Play and stop it three times. → The order is random,
   but no song comes twice. The songs do not move in the Set list.
4. Switch it off. The third (start over) is on already. Play past the last song. → It begins again. Switch it off and play past the last
   song. → "Nothing cued". Switch it on again.
5. Switch on the fourth. → It says "Carries on where it stopped". In **In-game**, play **Home goal**, stop it after 10 seconds and
   press it again. → The song goes on from the same place.
6. Press **Space** twice. → Pause, and on from the same place.
7. Open **Timeline**. → The same switches with the same positions.
8. Switch all four off for Home goal. Make the lanes high with **Shift** and the wheel. → The switches stand in two rows.

### A13. The timeline: make a mix

Covers: DC-58, DC-62, RP-93, RP-95, RP-96
Needs: the standard game. In **Set list**, press **Timeline** at the bottom.

1. Look at a lane. → Each song is a block with its waveform, as long as the song.
2. Drag the tool **Crossfade** (the crossing lines) to where the first and the second song of **Home goal** meet. → A line where the first
   song ends, and a lit stretch before it, show where the crossfade will be. It says "Ends with …: neither song has more sound at the
   cut". Let go. → It is there, and the lane has not moved. The two are one mix. A label says "Crossfade 2 s".
3. Click the label and press its **+** a few times. → It gets longer, a tenth of a second each time.
4. Press **Space**. → You hear the end of the first song and how the second comes in. Press **Space** again to stop.
5. Drag the right edge of the last song to the left. → It ends earlier. A fade-out of 1 s is set. Make it longer with its **+**.
6. In **In-game**, press **Home goal** once. → Both songs play as one, with one time for the whole mix.
7. Click the label in the timeline and press **Delete**. → "Cut": the second starts right after the first, with no gap. **Delete** again. →
   Two separate songs. Before each press, hold the mouse on the label: it says what **Delete** does next.
8. Drag the tool **Delay** (beside Crossfade) to where the two songs meet. → A pause of 1 s between them.

### A14. The timeline: cut, zoom and take away

Covers: DC-62, DC-71, DC-105, DC-126, DC-127, DC-132
Needs: A13.

1. Press **C** (the scissors) and click in the middle of a song. → It is two parts that follow each other. Press **V** for the hand.
   Click the label **Cut**. → It is chosen, and the line stays where it is. Press **Delete**. → It is one song again. Press **Ctrl+Z**. → It is cut again.
2. Click in a song: the line is there. Move the scissors close to the line. → The line gets brighter, and the cut is on the line.
3. Zoom with **Ctrl** and the wheel, with the slider and by a pinch on the touchpad. → What is under the pointer stays in place.
   Zoom out as far as it goes and click the small sign between two songs of a mix. → It is chosen, and says what it is.
4. Press **Shift+Z**. → The whole lane fits. Again → back.
5. **Shift** and the wheel → the lanes get higher or lower.
6. Drag a song out of the mix to another lane. → Only that song moves.
7. Cut a song in two in its middle, and drag the tool **Crossfade** to the cut. → The lit stretch has the cut in its middle. Let go. →
   The crossfade is there, and the lane is as long as before. Press its **+** a few times. → It grows to both sides. Drag its label to
   the bin. → It becomes a cut, where the cut was.
8. Play **Break music** in In-game and open **Set list**. → The timeline has the place where it plays in the middle.
9. Click further on in the song that plays. → The music goes on from there. Click in a song that does not play. → It is only chosen; the
   music goes on.
10. Stop the music. Make a crossfade, end a song earlier, take a song away and move a lane. Press **Ctrl+Z** four times. → Each is undone, the
    last first. **Ctrl+Shift+Z** does them again. The two arrows at the top left do the same, and say what they undo.
11. Make a crossfade, play that lane with **Space** and press **Ctrl+Z**. → It says that the lane plays, and nothing changes. Press **Space**
    and **Ctrl+Z** again. → It is undone. Play the lane from In-game: **Ctrl+Shift+Z** and the arrows say the same until it is stopped.
12. Quit OV DJ Desktop and start it. → **Set list** opens in **Timeline**, as you left it.

### A15. Media: the part of a song and its level

Covers: DC-55, DC-66, DC-76, DC-107, RP-90, RP-91, RP-106, RP-108, RP-145
Needs: the standard game.

1. In **Media**, click a goal song. → Its waveform fills the view, with a yellow edge at each end.
2. Drag the left yellow edge to the chorus. → "In 0:23.5" or so. The list shows the part too.
3. Click later in the waveform and press **O**. → The end is there. **Alt+O** → "To the end". Press **O** again.
4. Write `0:30` in the field **In** and `15` in **Length**, with **Enter** after each. → The edges move.
5. Press an edge and use the arrow keys. → A tenth of a second each. With **Shift**: one second.
6. Press Play. → You hear only the part, and it stops at the end of it.
7. Drag the yellow line across the waveform down. → The level goes down, and the waveform gets lower. Double-click the number in **Level**. → 0 dB.
8. Click in the field **Level** and press the up arrow quickly five times. → +0.5 dB. Every press counts.
9. Press the song's shortcut in **In-game**. → It plays the part, with the level you set. Stop it.
10. Back in **Media**, click on the yellow level line at two places. → Two points. Drag the second one down. → The line slopes between
    them, the waveform follows, and the point says its level and time.
11. Press Play. → The song gets quieter from the first point to the second. Drag the second point down and up while it plays, and keep holding it. → You hear
    it while you drag, with no gap or click.
12. Press the arrow keys. → The point with the ring moves by a tenth, with **Shift** by 1. Press **Delete**. → It is gone. Double-click the
    other one. → Gone too.

### A16. Media: drag to a lane, zoom, and the song that plays

Covers: DC-50, DC-73, DC-76, DC-79, RP-83
Needs: A15.

1. Drag from inside the yellow part to a lane under **LANES**. → The lane says "+ at the end". Let go: it is added.
   Hold it still at the lower end of the column. → The column scrolls to the lanes further down.
2. Drag across the waveform outside the part. → Only the line moves. The edges stay.
3. Press the button **Lanes**. → The column closes. Drag the part again. → The column comes while you drag. Open it again.
4. Zoom in with **Ctrl** and the wheel, and with **Ctrl** and two fingers on the touchpad. → A box in the small strip below shows what you see. Drag the box.
5. In **In-game**, play **Break music**. Open **Media**. → It opens on the song that plays, and the song has a small mark. The lane
   glows.
6. Click another song. When the next break song starts → the mark moves, but your chosen song stays.
7. Stop the music. Press Play on a song in **Media** and stop it. → The lanes and their next songs are as before.

### A17. The song list: views, order and filter

Covers: DC-77, DC-78, RP-111
Needs: the standard game.

1. In **Media**, press the three view buttons over the list. → A plain list, a list with covers, a grid.
2. Press the button beside **Filter** and sort by tempo. → The menu closes; the slowest first. Open it and choose tempo again → the fastest first. Songs without a
   tempo come last.
3. Look at the tempo of five songs you know. → They are right, not half or double.
4. Press **Filter** and choose a style. → "6 of 15 songs". Add a tempo and a length.
5. Close the filter. → Each choice is a small chip. Click a chip. → That filter is gone.
6. Filter on used in a lane, and not used. → It fits the Set list.
7. Open **Set list**. → The list at the left has the same filter and order. Press **Clear** in the filter.

### A18. Sessions

Covers: DC-40, DC-47, RP-36, RP-37, RP-38, RP-87
Needs: the standard game, saved as `UAT`.

1. Change something in the Set list. → The bottom line says "unsaved changes", in yellow, at its left end. **Sessions** says the
   same.
2. In **Sessions**, press **Save**. → The words go away.
3. Write `UAT` under **Save as** and press **Save as**. → The button says **Replace it**. Press it.
4. Save as `UAT 2`. → It is first in the list, with the teams, the score, how many songs and the time.
5. Play a goal, set the score to 2–1 and press **Save**. Then press **New game** on `UAT`. → Songs are not played, the score is 0–0.
6. Press **Continue** on `UAT 2`. → The score is 2–1 again and the goal song is played.
7. Play a song and press **New game** on `UAT`. → It says **Click again**. The music plays until you do.
8. Press **✕** on `UAT 2` twice. → It is gone.

### A19. A new game with the same songs

Covers: DC-60, RP-103
Needs: the standard game.

1. Play and stop some songs, and set the score to 1–1.
2. Look in **Set list**, in **Covers** and in **Timeline**. → **New game** is at the bottom right in both. While a song plays, press it
   once. → It says to stop the music first.
3. Stop the music. Press **New game**. → "Click again: new game". Wait 5 seconds. → It is **New game** again. Nothing happened.
4. Press it twice. → Every lane begins with its first song, and the score is 0–0.

### A20. Change the lanes and save them as a game type

Covers: DC-43, DC-53, DC-54, DC-123, DC-152, RP-68, RP-144
Needs: the standard game.

1. In **Set list**, right-click **Penalty**. → A menu with **Edit lane…**, **Rename** and **Remove lane…**. Press **Edit lane…**. Change its name,
   colour and icon, and press **Esc**. → Nothing has changed. Do it again and press **Save**. → **In-game** has all three.
2. Press **+ Add a lane** at the heading **Music**, give it a name, choose **2 s** under **Fade to its next song**, and press **Add
   lane**. → It says **In-game** at its right, and has a shortcut there. Drag two songs to it and switch on the first switch under its name
   (plays on by itself). → It plays both songs after each other, and one fades into the other. Open its dialog, choose **Next at full at
   once** and save. Play it again. → The second song starts at full level while the first fades out. Choose **Smooth** to go back.
3. Open **Sessions**. → The game types are at the bottom right. **Hockey**, **Normal match**, **F10 poolspel**, **Professional wrestling**, **Handball** and **Basketball** come with the program. There is no
   Game type in the menu at the left any more.
4. Press **Save this setup as one…** and write `Hockey`. → It cannot be saved: that one stays as it is. Write `UAT type` and press **Save**. → It is
   in the list, "Yours · in use". The file is in `Documents/OV DJ`.
5. Change a lane's colour. → **Sessions** says "Changed since". Press **Save to UAT type**. → Gone.
6. In **Set list**, right-click your new lane and press **Remove lane…**. → It asks first. Press **Remove**. → It is gone, and its shortcut too.
7. In **Sessions**, press **···** at **UAT type**. → Save to a stick (when one is plugged in), change the name, delete. Press it at **Hockey**. → It cannot
   be changed or deleted.

### A21. Start from a game type

Covers: DC-42, DC-133, DC-152, RP-64, RP-69
Needs: A20.

1. In **Sessions**, press **Start from it** at **Normal match**. → It asks first: the lanes after, the ones gone, changes that will be lost, and the
   songs that are not in your music folder. Nothing has changed yet.
2. Press **Cancel**. → All as before.
3. Play a song and press **Start from it** at **F10 poolspel**. → "Music plays: it is cut when you start from this game type." Press **Stop the music
   and start**. → It is silent, and loaded.
4. → **Set list** has what covers what, the top one first: Medals, Start/stop signal, Team change, Match music and Warm-up. **In-game** has the order
   of the day: Warm-up first, then Match music, Team change, Start/stop signal and Medals. The missing songs are marked. **F1** is on Warm-up.
5. Start from **UAT type**. → Your lanes, order, shortcuts and songs are back.

### A22. Equally loud songs

Covers: DC-63, RP-105
Needs: one loud and one quiet song on **Break music**.

1. In **Setup › Sound**, look at **Equally loud songs**. → A line says how many songs are measured, at last "All … songs are measured".
2. With it off, play the loud song and then the quiet one. → You hear the difference.
3. Switch it on, at −18 LUFS. Play both again from the start. → About equally loud. The change counts from the next song that starts.
4. Restart the box. → The switch is still on. Switch it off.

### A23. The look, and the tabs in Setup

Covers: DC-10, DC-11, DC-31, DC-32, DC-85
Needs: the standard game.

1. In **Setup › Look**, choose **Light**. Look at every view. → All text is easy to read, and behind it
   is the arena, light. Choose **Dark**.
2. Switch off **Cover art**. → **In-game**, **Media** and **Set list** show no covers, and names instead: not on
   a shortcut, nor beside what plays. Switch it on.
3. Set **Shortcut text** to **Small** and **Large**. → The text on the shortcuts follows. No shortcut name is cut.
4. Choose the tab **Venues**, quit and start. Open **Setup**. → It opens on **Venues**. The look is as you left it.

### A24. A restart in the middle of a game

Covers: RP-32, RP-33
Needs: the standard game.

1. Play a break song, set the score to 1–0, and restart the box: `systemctl --user restart ovdj-engine-dev`. → The music stops. The desk
   connects again by itself within a few seconds.
2. Look. → The shortcuts, the songs and the score are there. **Nothing plays by itself.**
3. Press **Break music**. → The same song plays from its start.
4. Pull the power, or hold the power button, only if you want to be sure. Start again. → The same as in step 2.

### A25. The box goes away

Covers: DC-16, DC-21, DC-85
Needs: the standard game.

1. Stop the box: `systemctl --user stop ovdj-engine-dev`. → **In-game** says "Offline — reconnecting…" and shows what it last knew. The bar at
   the top does not say Connected.
2. Press a shortcut. → Nothing plays, and nothing is played later either.
3. Open **Setup**. → The tab **Server** has a dot.
4. Start the box: `systemctl --user start ovdj-engine-dev`. → Connected again by itself.

### A26. Songs come and go in the music folder

Covers: RP-17, RP-40, RP-41, RP-60, RP-61, RP-191, DC-23, SD-14, RW-04
Needs: the standard game. For step 8, a song or two in your computer's own music folder.

1. Copy a new song into `~/uat-music/pause`. → It is in **Media** within a few seconds.
2. In **Sessions**, save as `UAT names`. Rename a file that is on **Break music**. → The lane keeps the song, now with its new name. In
   **Sessions**, press **Continue** on `UAT names`, twice if it says **Click again**. → The song is still there with its new name, and
   does not say "missing". Delete `UAT names` with **✕**, pressed twice.
3. Play **Break music**. Move the file of its next song out of the folder. → The song says "missing" in **Set list**. When the song that
   plays ends, the missing one is skipped and the one after it plays.
4. Move it back. → The word goes away.
5. Stop the music. Move the file of the next song of **Home goal** out of the folder. → The shortcut says **SKIPS 1 MISSING** in yellow, and
   shows the song after it. Press it. → That song plays, and the bar at the top names the one that is missing. The web screen and the
   Stream Deck say the same.
6. Stop the music. Move the only song of **Penalty** out of the folder. → The shortcut says **MISSING**. Press it. → Nothing plays, and a
   message comes. Move both files back and press **Penalty** again. → It plays.
7. Play **Break music** and move all its songs out of the folder. → At the end of the song the music stops, and does not try for ever. The
   message says "Break music stopped: none of its songs can be played". Move them back.
8. The music folder of a new installation. Run `xdg-user-dir MUSIC`. → It writes your computer's own music folder, `Musik` on a computer in
   Swedish. Run `mv ~/.config/ovdj/default.toml ~/uat-default.toml` and `systemctl --user restart ovdj-engine-dev`. → **Media** has the songs
   of that folder. Put the file back: `mv ~/uat-default.toml ~/.config/ovdj/default.toml`, and restart once more. → The songs of `~/uat-music`
   are back in **Media** and on the lanes.

### A27. The OVCP terminal

Covers: DC-17, DC-18, DC-19, DC-20, RP-04, RP-12, RP-21, RP-172
Needs: the standard game.

1. Press **Ctrl+Shift+T**. → A window of its own with the lines between desk and box, each with a time and an arrow.
2. Press **Home goal** in **In-game**. → You see `→ PLAY 1-60`, its answer and the events, in different colours. Press **No TIME**. →
   The ticking lines go away.
3. Write `PLAY 1-60` and press **Enter** while it plays. → An answer with 202. The song does not start again.
4. Write `PLA` and press **Tab**. → It becomes `PLAY`. Write `PLAY home` and press **Tab**. → It becomes `PLAY 1-60`. After a space, the
   beginning of a song and **Tab** give you the song.
5. Write `NONSENSE`. → 400. Write `PLAY 1`. → 401. Play **Home goal** and write `LANE REMOVE 1-60`. → 403, and why, in the answer's
   `text`: "Home goal is playing, paused or covered: stop it first". It plays on, and its lane is still there.
6. Press the up arrow. → The last lines you wrote. Try **Pause**, **Copy** and **Clear**.
7. Press **Ctrl+Shift+T**. → The window closes.

### A28. The setup file, right and wrong **[HW]**

Covers: RP-58, RP-59, RP-77, RP-116, RW-21
Needs: a USB sound card or headset plugged in. Keep a copy of your `default.toml`.

1. Run `ovdj-engine --list-outputs`. → All sound outputs with a name and a description. The USB one is there. A Bluetooth loudspeaker is
   there when it is connected.
2. Write `outputt = "default"` for channel 1 and restart the box. Look in the log. → It does not start. It says the line and the
   wrong word, and which words it knows.
3. Take away both `[[channel]]` parts and restart. → The box runs. OV DJ Desktop and <http://localhost:5271/> say "No buses set up —
   see default.toml on the server".
4. Set `output` of channel 1 and 2 to the USB one's name. Restart and play. → The sound comes from the USB one.
5. Put your copy back and restart. → All your shortcuts are there.

### A29. The sound is lost **[HW]**

Covers: DC-33, DC-34, RP-42, RP-71, RP-72, RP-73, RP-74, RP-75
Needs: a USB sound card or headset. In `default.toml`, write this for channel 1 **and** channel 2, instead of `output`, and restart:

```toml
outputs = [
  { name = "THE-USB-NAME" },
  { name = "default", muted = true },
]
```

`default` must be the laptop's own speakers: choose them in the desktop's sound settings, also after the USB one is in.

1. Stop the music. In the OVCP terminal, write `MIXER 1 TEST`. → A tone in the USB one. `MIXER 1 OUTPUT 2 TEST` → a tone in the
   speakers.
2. Play **Break music**. → Only the USB one sounds. Under the menu: Arena sound **Online**.
3. Pull out the USB plug. → A red banner: "Sound lost on … — switch to …?". Arena sound says **Lost**. Nothing switches by itself.
4. Press **Switch to standby**. → The music goes on in the speakers, about where it would have been.
5. Put the plug back. → The banner says that it is back. Press **Switch back to …**. → The sound moves back.
6. In **Setup › Sound**, set **If the sound is lost** to **Switch at once**. Play and pull the plug. → It moves by itself, and a message
   says so.
7. Put it back to **Ask**. Restore your `default.toml`.

### A30. Listen in the headphones first **[HW]**

Covers: DC-86, DC-89, DC-96, RP-125, RP-127, RP-132, RP-133
Needs: two outputs. The arena is the USB one, and your headphones are in the laptop's jack, or the other way round. Set channel 1
and 2 to the arena's name. Add this at the end with the headphones' name (not `default`) and restart:

```toml
[pfl]
outputs = [{ name = "THE-HEADPHONES-NAME" }]
```

Do you still have a channel with `headphones = true`? Take that channel out. The box does not start with it, and the log says what
to write.

1. Open **Setup › Sound**. → Headphones: **Ready**.
2. Press the round headphones button in the top bar. → It says **HEADPHONES ONLY**, and the whole screen is tinted, with a blue
   frame.
3. In **In-game**, press **Home goal**. → You hear the next goal song in the headphones, and the arena hears nothing. The top bar
   has the song's name. The shortcut has a small headphones sign and does not say **PLAYING**. Press it again. → Silence.
4. Press **Home goal** again, and then the headphones button. → The tint goes away. You still hear the goal song.
5. Press **Break music**. → It plays in the arena while you listen to the goal song.
6. Press the song's name in the top bar. → The headphones are silent. The arena plays on.
7. Press the button beside the headphones button. → Two sliders. Drag **Arena** up. → You hear the arena too. At the end: "Only
   what the arena hears". Change **Volume**. → Only the headphones change. Drag **Arena** down again.
8. Press **Esc**. → The sliders close, and the arena's music plays on.
9. In **Set list**, press the small headphones (PFL) under **Break music**. → It is blue, and you hear the break music in the
   headphones. Press **Home goal** in In-game. → The arena fades the break music under the goal song. In the headphones it stays
   as loud as it was, until it stops. Switch PFL off, and press **Stop music**.
10. In **Media**, press Play on a song, and then the small headphones on a song in the list. → Both only in the headphones, also
    with the headphones button off.
11. In **Set list**, press Play on a lane. → The arena hears it. Stop it, press the headphones button, and press Play again. →
    Only you hear it. Press the headphones button again.
12. Give three songs on **Break music** an end after 10 seconds (A15), take the others off it, and see that **Plays on by
    itself** and **Repeat** are on (A12). Press the headphones button and **Break music** in In-game. → You hear all three after
    each other, and then silence: one round. The arena hears nothing, and the shortcut never says **PLAYING**. Press the headphones
    button again.
13. Pull out the headphones' sound card, if it is the USB one, while you listen to a song. → A line says "Listening ended: …" with
    the reason. Nothing goes to the arena. Put it back.
14. Give the headphones the same output as the arena and restart. → The box does not start. The log says the line, and that the
    headphones need an output of their own. Put it right.

### A31. Compare two songs, and hear a transition **[HW]**

Covers: DC-87, DC-88
Needs: A30, and a crossfade between two songs (A13).

1. In **Media**, press **A/B**. Choose a song, click where it should start, and press **Set from the line** beside **A**.
2. Choose another song, or another place, and set **B**.
3. Press **Listen (X)**, then **X** a few times. → You change between the two in the headphones.
4. Press **Keep A** or **Keep B**. → That song now has its In where you set it. Close **A/B**.
5. In **Set list › Timeline**, click the crossfade's label and press its headphones button. → The end of the first song, the
   crossfade and the start of the next. Then silence. The arena hears nothing.

### A32. Log in to Spotify

Covers: DC-41, RP-52, RP-79, SP-03, SP-04, SP-05, SP-12, SP-14
Needs: Spotify Premium, Firefox, and your own app at developer.spotify.com with the address `http://127.0.0.1:8898/login`.
Spotify is for private listening, so do these tests at home.

1. If the box does not know your app: stop it and run `ovdj-engine --spotify-client-id YOUR-ID` once. Press **Ctrl+C** and start the
   service again.
2. In **Setup › Spotify**, log out if you are logged in. → A box says what Spotify's rules allow, with a link.
3. Press **I understand, log in**. → Spotify's own page opens in the browser. Log in. → The page says that you can close it. Setup says
   "Logged in as …".
4. Look at the bottom line and the web screen. → Both know that Spotify is on.
5. Restart the box. → Still logged in.
6. Run `ls -l ~/.local/share/ovdj/spotify`. → Only you can read `web-login.json` (`-rw-------`).
7. Look in the log. → No password and no long secret code.

### A33. Play Spotify songs

Covers: DC-36, DC-65, RP-51, RP-53, RP-186, RP-81, RP-82, RP-88, RP-89, SP-01, SP-02, SP-06, SP-07, SP-09, SP-11, SP-13, SP-15
Needs: A32.

1. In **Media**, paste a link to a Spotify song in the search field. → The song with its cover, artist and length. Add it to
   **Home goal** with **E**.
2. Paste a link to a playlist. → All its songs are listed.
3. Make the Spotify song next, and press **Home goal**. → It plays within about 2 seconds, in the same speakers. The level meter is
   hidden.
4. Try pause, **Announce** and **Stop music**. → They work as with a file.
5. Play a file on **Break music**, and press **Home goal** with the Spotify song next. → The break music plays on, as loud, while the
   shortcut says **Loading …**. The moment the Spotify song is heard, the break music fades out. There is no silence. Stop the
   goal song. → The break music comes back.
6. Set an In point in **Media** and play. → It begins there.
7. Start one Spotify song while another plays. → The first plays on until the second is ready, and then the second is heard, with at
   most a very short gap. They never sound together.
8. In the OVCP terminal, write `PLAY 1-60 ` and a word of the song's title, then **Tab**. → It finds the song.
9. Look in the Set list. → Only Spotify songs have a mark.
10. Restart the box. → The Spotify songs still have their names and covers.

### A34. Spotify without a network

Covers: RP-55, RP-60, RP-186, SP-08
Needs: A33. A Spotify song first and a file second on **Break music**.

1. Turn off the laptop's network. Press **Break music**. → The Spotify song fails with a message, and the file plays.
2. Look at **Setup › Spotify**. → It says that something is wrong.
3. Turn on the network and wait a minute. → Spotify songs play again without a restart.
4. Play a file on **Break music**, turn the network off, and press **Home goal** with a Spotify song next. → The break music plays on
   untouched, and within 5 seconds a message says that the song could not be started. Turn the network on.

### A35. Spotify and more than one output **[HW]**

Covers: RP-78, RP-126
Needs: A33, two outputs as in A29 but with `muted = false` for both, and then the headphones as in A30. "Listen" means: with the
headphones button on.

1. With the set-up of A29, and both outputs open, play a Spotify song. → It sounds in both.
2. With the set-up of A30, listen to a Spotify song in the headphones. Start a file in the arena. → Both play.
3. Start a Spotify song in the arena. → The headphones go silent. The arena goes first.
4. Listen to a Spotify song again. → A message says that Spotify is busy in the arena.

### A36. Follow a real game from OVR

Covers: DC-48, DC-81, RP-44, RP-45, RP-46, RP-48, RP-49, RP-80, RP-114, RP-115
Needs: a day with games in your district, and the internet.

1. In **Setup › Game**, set **Game time** and **Match data** to **OVR**. Press **Change …**. → Today's games with time, teams, league and
   arena, and if they are live.
2. Choose a live game. → **In-game** has the teams, the score, the period and the clock, and "OVR". It is 10 to 25 seconds late.
3. Click the score and press **+**. → It changes at once and "OVR has x–y" shows. After OVR's next report it is OVR's score again.
4. Click the score and press **Keep it by hand**. Change it. → It stays, and OVR does not change it.
5. Set **Game time** to **OVR** again. Choose a game that is finished. → "Final". Nothing is left from the other game.
6. Turn off the internet for a minute. → "No answer from OVR", and the last score stays. Turn it on.
7. Set both back to **By hand** and **Off**. → The Game sheet is gone from **In-game**.

### A37. The Game sheet

Covers: DC-27, DC-28, DC-29, DC-35, RP-47, RP-50
Needs: a live game as in A36. On a day without games, use the test server with invented players: in a checkout of this repo, run
`node clients/ovcp-web/dev/fake.mjs --tcp 5280`, and start `ovdj-desktop --ovcp 127.0.0.1:5280`. It has no sound. New events come when you
open <http://127.0.0.1:8080/fake/goal> or `/fake/timeout` in a browser.

1. Open **In-game**. → At the bottom the tabs **Events**, **Home**, **Away** and **Officials**. The newest event is last.
2. Click an event. → It is struck through. On another screen (<http://localhost:5271/>, or port 8080) it is struck too.
3. Hold it for one second. → Nothing. Hold it for 3 seconds. → A green ring fills round the pointer, and the line is gone.
4. Open **Home**. → Goalies first, then line 1, 2, 3, and the coaches last. Click some names as you read them.
5. When a new event comes → a number on the tab **Events**. Open it. → The number goes away.
6. Drag the sheet's top edge. Then try the three buttons on its right: small, normal and large.
7. Before a game: open **Home** when no line-up is out. → "Line-up not published yet".
8. After the test, run `grep -rl "A PLAYER'S LAST NAME" ~/.local/share/ovdj`. → Nothing: names are never saved.

### A38. A goal song hands over to the break music

Covers: DC-97, DC-98, DC-99, DC-102, RP-136
Needs: the standard game.

1. Press **Home goal** in **In-game**. → No chip on it, as it goes over to nothing. Press **Stop music**.
2. In **Set list**, right-click **Home goal** and press **Edit lane…**. Under **Goes over to**, press **Break music**. → **Crossfade** and **4 s** are chosen, and
   **Fade to its next song** is gone. Press **Save**. → After the last song of Home goal is a chip with an arrow and "Break music".
3. In **In-game**, press **Break music**. After 10 seconds, press **Home goal**. → Break music says **NEXT**. Home goal has a chip with
   an arrow and Break music's icon, name and colour; no other shortcut has one.
4. Press **Stop music**. Give the next goal song an end after 15 seconds (A15). Press **Home goal** and wait. → Near its end it
   goes over to the break music by itself: the goal song fades out over 4 seconds while the break music fades in.
5. Start a goal song without an end over the break music, and press **Break music**. → That goes over too, as it is armed (A59).
6. In **Set list**, look at the lane **Home goal**, in the covers and in the timeline. → After its last song is the chip **→ Break
   music**. Hold the mouse over it. → "To Break music, a crossfade". Zoom in until the last song is out of sight. → The chip stays at
   the right edge, and the song is not seen through it. Click it. → Its settings open. Choose **8 s**, then **Remove the
   hand-over**. → The chip is gone. Set it again as in step 2.
7. Press **Stop music**. Take all songs off **Break music**, and press **Home goal**. → The song ends as usual, and the bar at the top says that there is nothing to go over to. Wait a minute and open
   **Media**. → The bar still says it. Click it. → It is gone. Restart OV DJ Desktop. → A screen that starts later shows the last one again.
   Click it away.
8. Put songs on Break music. In **Sessions**, press **Save this setup as one…** and save it as `UAT hand over`. Choose **Nothing** under **Goes
   over to**, and save. → **Sessions** says "Changed since". Press **Start from it** at **UAT hand over**, and once more. → Home goal goes over to Break music.
9. Restart the box. → It still does. Choose **Nothing**.

### A39. A hand-over on the beat

Covers: DC-97, DC-98, RP-134, RP-135, RP-138
Needs: A38. Nobody has heard this yet, so listen well: with good headphones or loudspeakers.

1. In **Media**, sort by tempo (A17). Choose a goal song and a break song with a steady beat, whose tempos are at most 5 BPM
   apart. Put each as the next song on its lane.
2. In **Set list**, right-click **Home goal** and press **Edit lane…**. Choose **Break music** under **Goes over to**, then **On the beat** and **8 beats**, and
   press **Save**. Open it again. → "The
   songs that are next: on the beat". If it says "a crossfade" and why, try two others.
3. Press **Home goal** in **In-game**. → Its chip of Break music has the sign of a beat. Arm **On the beat**, and after 15 seconds
   press **Break music**. → The break song comes in on a beat. For 8 beats you hear both, and their beats fall together, like one
   drummer. No beat is doubled.
4. Listen to the break song after that. → Its pitch is right the whole time, not higher or lower. It goes back to its own tempo
   without a jump.
5. Do it again and let the goal song come to its end by itself. → It goes over on the beat, and starts on a bar.
6. Try three more pairs. Write down the songs, and those where the beats do not fall together.
7. Put a break song next that is much faster or slower, and press **Home goal**. → The sign on **Break music** is that of a
   crossfade. Press it. → An ordinary crossfade.
8. Choose **Nothing** under **Goes over to**, and save.

### A40. One press starts several shortcuts

Covers: DC-98, RP-137
Needs: A38, a sound on **Crowd SFX** and a song on **Penalty**.

1. In **Set list**, right-click **Home goal** and press **Edit lane…**. Under **A press also starts**, press **Crowd SFX** and **Penalty**. → Both are lit. Press
   **Save**.
2. In **In-game**, press **Home goal**. → The goal song, the crowd and the penalty song start together. None of them stops another.
3. Press **Penalty**. → Only that one stops. Press **Stop music**. → All go silent.
4. Press **Home goal** again. → The crowd sounds again: a sound effect keeps its sound. Penalty had only one song, so the other
   two start without it. The bar at the top says "Penalty did not start with Home goal: it has no song to play". Click it. → Gone.
5. In that dialog, press **Crowd SFX** and **Penalty** under **A press also starts** again, and save. → Neither is lit. Home goal starts
   alone.

### A41. The list of what was played

Covers: DC-100, DC-101, RP-139, RP-141, RP-143
Needs: the standard game with teams (A9), and a spreadsheet program. At least one song should have a composer in its tag.

1. Look at In-game, Set list and Sessions. → Nothing there says that songs are written down.
2. Play a goal song for about 20 seconds, with a pause of 10 seconds in it. Play a break song and cover it with a goal song.
   Listen to one song only in the headphones, if you have them (A30). Stop the music.
3. Open **Setup › Admin**. → Under **What was played**: today, the teams, and how many songs.
4. Press **Save as a spreadsheet…** and save it. → "Saved … songs". It says how many have no composer. Open the file. → One line
   for each song that the arena heard, with the right time, title and artist, and the composer where the file has one. Å, ä and ö
   are right. The paused song has about 20 seconds: the pause is not counted. The song that was covered is there. The song in the
   headphones is not. No column is wider than its songs need: the last line has the check sum alone in a column of its own,
   after **Match**.
5. Press **Save as a set list…**. → A text file with the same songs, easy to read.
6. Press **Some days** and choose today. → It can be saved. Write a day wrong. → It says how to write it.
7. Under **Is the list untouched?**, press **Check**. → "Nothing was changed in the list's … entries".
8. Copy the check sum, the last cell of the spreadsheet, into the field and press **Check**. → "The report with that check sum still
   holds." Change one figure of it. → It does not hold.
9. Change the title of a song in the list by hand. In a terminal: `cd ~/.local/share/ovdj; cp ovcp-play-log.txt ~/log-copy`, then
   change one letter of a title in `ovcp-play-log.txt` with a text editor and save. Press **Check** with an empty field. → "The
   list was changed afterwards", and which entry.
10. Put it back with `cp ~/log-copy ovcp-play-log.txt` and press **Check**. → Nothing was changed.
11. Play a song and restart the box in the middle of it. Press **Check**. → Nothing was changed. The song from before is still in
    the list.

### A42. A private session

Covers: DC-101, RP-140
Needs: A41.

1. Play a song and look at **Private session** in **Setup › Admin**. → "Stop the music to change it." The switch does nothing.
2. Stop the music and switch it on. → "Private: songs are not written down, until the next new game". The tab **Admin** has a
   yellow dot.
3. Play two songs and stop them. Open another tab in Setup, and **Admin** again. → The number of songs is the same as before.
4. In **Sessions**, press **New game**. → The dot is gone, and songs are written down again.
5. Switch it on, and restart the box. → Songs are written down again.
6. Press **Check**. → Nothing was changed.

### A43. Make In-game's shortcuts your own

Covers: DC-150, DC-151, RP-185
Needs: the standard game, and in **Automation & Alerts** the automation **An alert of your own** with the text `Raffle` (A53).

1. Look at **In-game**. → It is as before. The only new thing is a small **Edit** with a lock at the top.
2. Press **Edit**. → The lock is open, and each shortcut says what it does. Click them. → Nothing plays. Drag **Announce** onto **Home goal**.
   → They trade places if both fit, and else nothing happens.
3. Press **S**, **M** and **L** on **Away goal**. → It takes one, two and four places, and the others move aside. A size there is no room for is gray.
4. Press **Cancel**. → In-game is as before. Do it again with **Done**. → In-game is as you made it, and every button does what it did.
5. Press **Edit** and **Add shortcut**. Choose **Play a lane** and **Break music**. Press **+ Add an action**, **Run an automation** and **Raffle**. Give it a name and
   a star, and press **Save** and **Done**. → The shortcut has a small sign for what else it does. Press it. → Break music plays, and the
   banner **Raffle** comes, at once. Press it again. → The music stops, and no new banner comes.
6. Press **Edit**, right-click **Away goal** and press **Remove from In-game**. → It asks, and says
   that the lane and its songs stay. Press **Done**.
7. Open **Set list**. → **Away goal** says "Not in In-game". Press **+ Add**. → It is back in In-game.
8. Make a shortcut with **Announce** and **While held**. → It lowers the music for as long as you hold it.
9. Fill the grid. → **Add shortcut** goes, and it says to make a shortcut smaller. There are at most four rows.
10. Press **Edit** and start a song on the phone. → The shortcuts are locked again, and what you changed is kept.
11. Press **Edit** and then **Esc** while a song plays. → It closes as with Cancel, and the music goes on.
12. Open the Game sheet or make the window low. → Every button is still there, and can be pressed.
13. Save it as a game type in **Sessions**, `UAT shortcuts`. Restart OV DJ Desktop. → In-game is as you made it. Press **Edit**, **As it came** and **Done**. → All is
    as it was from the start.

### A44. The update from Puckspin to OV DJ Desktop **[HW]**

Covers: DC-108, DC-122, RP-146, RP-153, RP-154
Needs: a computer that still has Puckspin, with your own set-up. Do this before 1.3. Skip it if all your computers have the new names.

1. In Puckspin, look at your shortcuts, the look you use, the name of the game type and the Stream Deck's keys. Quit it.
2. Install the new version (1.2). → No error. The app menu has **OV DJ Desktop** (or **OV DJ Desktop (dev)**), and Puckspin is gone from it.
3. Start it. → The splash says **OV DJ** and **On Venue DJ**. The first-time tour comes once: press **Skip** and **Close**. The shortcuts, the look, the game type and the keys are as before, and no
   PIN is asked for.
4. Run `ls ~/.config "$(xdg-user-dir DOCUMENTS)"`. → `ovdj-desktop` and `OV DJ` are there. `puckspin` and `Puckspin` are not.
5. With the packages: `systemctl --user status ovdj`. → It shows `ovdj-engine.service`. If the box started by itself before, it still
   does after a restart of the computer.
6. If Puckspin was pinned in the dock: take the old icon away, and pin **OV DJ Desktop**. → One icon for the app that runs.
7. Look in **Setup › Server** and **Sessions**. → The server you had, and all your saved sessions.
8. Run `ls ~/.local/share/ovdj ~/.local/share/ovdj/sessions` on the computer with the server. → The files are called `ovcp-…` and
   `….ovcp.json`. None is called `rcp-…` or `….rcp.json`.
9. If you have a Companion, a screen or a script of your own that connects to `/rcp`: use it. → It works as before. The server's log says
   "uses the old path /rcp".

### A45. The first-time tour

Covers: DC-119, DC-120
Needs: a reset (1.6), with songs in `goals/`, `pause/` and `sfx/`. Do not press Skip this time.

1. Start OV DJ Desktop. → After the splash the tour opens: "Welcome to OV DJ", 1 of 7. The app behind it is dark. It says
   what OV DJ is for. No step speaks of a server.
2. Press **F1** and **Next**. → Nothing plays. It tells what a game type is. Press **Load it**. → The standard shortcuts come.
3. Press **Next**. → **Media**, 3 of 7. Put one song on **Home goal**, as it says. → Home goal goes from the list of empty ones.
4. Press **Fill the rest**. → Step 4 tells of the shortcuts, and of the bar with **Stop music** and **Stop now**. They cannot be pressed yet.
5. Press **Next**. → The set list. It says which shortcuts it filled, and they have songs from your folder: goal songs from `goals/`, break
   music from `pause/`, and no horn in the break. The third switch (start over) is on for every shortcut. Home goal has only your song. Break music plays on by itself.
6. Press **Next**, write a name and press **Next**. → "You are ready", 7 of 7. It says to press **Break music**. The name
   stands in the bottom line.
7. Press **Break music**, as it says. → You hear it, and the tour goes. Press it again. → It stops.
8. Restart the app. → The tour does not come.
9. In **Setup › Look**, press **Show the tour again**. → It starts. Your songs are still there. Press **Skip**. → It says what is left, or
   that everything is ready.
10. Play a song and look at **Show the tour again**. → It is gray: "Stop the music first". Stop the song and start the tour. Play a song
    from a phone, or with the deck. → The tour closes and says why.
11. Quit the app, stop the box, reset only the app (`test -d ~/uat-backup && rm -rf ~/.config/ovdj-desktop`) and start it. → The tour says
    that OV DJ can't find its music player, and shows where to write the address. **Next** is gray. Start the box. → The usual welcome comes,
   and **Next** works.

### A46. In Swedish and in English

Covers: DC-110, RP-147
Needs: the standard game.

1. In **Setup › Look**, open **Language** and choose **Svenska**. → Everything is in Swedish at once: the menu, the buttons and this page.
   The names of the shortcuts stay as they are.
2. Look at every view. → No text is cut, and no English is left, but the names of shortcuts and game types.
3. In **Match**, play a shortcut without a song. → The message is in Swedish.
4. Give **Break music** only songs whose files you then take out of the music folder, and play it. → The bar at the top says in Swedish
   that none of its songs can be played. Put the files back.
5. Quit and start. → It is still in Swedish.
6. Under **Språk**, choose **English**, and then the first in the list: **As the computer**, with its language after it. → English, and then the
   computer's own language.

---

### A47. The mixer

Covers: DC-125, RP-155, RP-158
Needs: the standard game, songs on **Break music** and a sound on **Crowd SFX**. For step 6 a second screen, if you have one. For
step 7 the headphones of A30.

1. Open **Mixer** in the menu at the left. → A strip for **Music** and one for **Effects**, and **Master** at the right. All stand at
   100 %.
2. Play **Break music** in **In-game** and go back to **Mixer**. → The meters of Music and Master move. The one of Effects is still.
3. Click beside the knob of Music. → Nothing moves. Drag the knob down to about 50 %, and up again. → The music follows your hand,
   with no crackle, and is as loud as before at the top. It cannot be made louder than that.
4. Press **Mute** under Music, and play **Crowd SFX**. → The music is silent and its song plays on. The effect is heard. **Mixer** in the
   menu has a red dot, on every page. Press **Muted**. → The music is back, as loud as before.
5. Drag **Master** down to 0 %. → Everything is silent. Restart the box with Master at 50 %. → It still stands at 50 %, and with
   nothing playing every meter is down. Drag it up.
6. Press **Open in its own window**. → The mixer is in a window of its own, to put on the other screen, and the page says so. The
   faders work there while the main window is on another page. Esc, Space and F1–F8 do there what they do in the main window. Close
   the window. → The mixer is a page again.
7. Press **Mute** under Music, then **PFL** above it, and play **Break music**. → The arena hears nothing, and you hear it in the
   headphones. In **Set list**, the headphones sign of every lane in Music has a blue outline. Press **PFL** and **Muted** again. → The
   headphones are silent, and the arena hears the music. Without headphones set up, **PFL** is grey and says why under the mouse.
8. Make the window as narrow as it goes. → The buses scroll sideways, with a bar under them. **Master** stays at the right.

---

### A48. Automation

Covers: DC-128, DC-129, DC-130, DC-131, DC-148, RP-162, RP-165, RP-166, RP-167
Needs: the standard game, songs on **Home goal** and **Break music**, and no hand-over set for Home goal. For step 8 a game on OVR.

1. Open **Automation & Alerts** in the menu at the left. → Every hand-over that is set is a line at the left. Press **+ Add**. → At the
   right are the scripts, each with what it does.
2. Press **Choose** at **Hand over when a song ends**. → **Add it** is gray. Press **Home goal** under From and **Break music** under To.
   → Home goal is not among the lanes under To, and **Add it** can be pressed. Press it. → The line "Home goal to Break music" is at the
   left, with "Not yet".
3. Play **Home goal** in **In-game** to the end of its song. → Break music takes over by itself. Go back to **Automation & Alerts**. → The line has
   the time, and **What they did** says what was done and when.
4. Press the line and set **On the beat**. → **Length** goes away and **Beats** comes. Go to **Set list** and press the chip after Home
   goal's last song. → It is on the beat there too. Press **In Automation**. → The same line is open.
5. Turn it off with its switch. → The chip in the Set list is gone. Turn it on. → The chip is back.
6. Press **Show the script**. → The script's text. It cannot be changed, and there is no button that makes, changes or removes one. Press
   **Back** and **+ Add**. → Under the scripts is the folder where your own are kept, on the computer that runs the Engine.
7. On that computer, save a file `test.lua` with only `return {` in that folder. → Within a few seconds `test` is in the list and says
   in red what is wrong with it. Delete the file. → It is gone from the list.
8. With a game on OVR: add **Goal song at a goal** with your two goal lanes, and **Intermission music when a period ends** with
   **Intermission**. → At a goal on OVR the right goal song starts, but not if you have just played it yourself. When the period ends, the
   intermission music takes over.
9. Press each line and then **Remove**. → The list is as it was before.

### A49. A goal song for each player

Covers: DC-137, DC-138, RP-173, RP-174
Needs: the standard game with songs on **Home goal**, and two more songs in **Media**, one with in and out points. For steps 8 and 9 a
game on OVR, as A36.

1. In **Automation & Alerts**, press **+ Add** and **Choose** at **Goal song at a goal**. Press **Home goal** under Home goal, then **Add it**.
2. Under **Home players with a song of their own**, write `17` and press **Choose a song…**. Pick the song with points. Do the same with `1`
   and the other song. → Two lines, with number and song.
3. Go to **In-game** and press **Home goal**. → "Home goal: who scored?" with 1 and 17. Press **17**. → That song plays, from its in point
   to its out point. Press **Stop music**.
4. Press **Home goal** and wait. → After a second the team's song plays. Stop it.
5. Press **Home goal**, and **Stop now** while it asks. → The question is gone and nothing plays. Press **Home goal**, and **Announce** while it asks.
   → You are announcing. Press it again.
6. Press F1 and type `17`. → Its song. Stop it. Press F1, `1` and Enter. → The other song. Stop it. Press F1 twice. → The team's song at once.
7. Open **Set list**. → Home goal has the songs it had; the players' songs are not there. Save the setup as a game type, and load it. →
   The list in **Automation & Alerts** is as it was.
8. With OVR on and a game chosen: → The list has the names of the players that are in the line-up. Press **Home goal** in **In-game**. →
   The team's song at once, with no question.
9. Put the numbers of some players in the list and wait for a goal, without pressing it yourself. → The song of the one who scored
   plays, or the team's when that player has none.
10. In **Automation & Alerts**, press the line of the goal song and then **Remove**. Press **Home goal** in **In-game**. → The team's song at once,
   with no question, as the other tests need it.

### A50. The sponsor report

Covers: DC-139, DC-140, RP-175, RP-176
Needs: A41, and two short jingles in **Media**.

1. In **Media**, pick a jingle and write a name under **Sponsor**, for example `The Ice Bakery`. Give the other jingle another sponsor.
2. Play the first jingle three times and the second once, one of them stopped halfway. Listen to one only in the headphones, if you have them.
3. Open **Setup › Admin**. → Under **For the sponsors**: both, with 3 times and 1 time. The one in the headphones is not counted.
4. Choose the first sponsor, press **Save a sponsor report…** and open the file. → Three lines with date, time, the teams, the title and
   how long it was heard; under them the count and the time in all, and the check sum. Nothing of the other sponsor.
5. Press **Save it as text to print…** and print the file, or save it as a PDF. → It is easy to read.
6. Copy the check sum from the report into **Is the list untouched?** and press **Check**. → "The report with that check sum still holds."
7. Take the sponsor away from the jingle in **Media**. → The report for today still has it.

### A51. The countdown to the start

Covers: DC-144, RP-178, RP-179
Needs: the standard game with songs on **Break music** (it is the warm-up here), **Home goal** and **Away goal** (the entrances). For step 8 a game
on OVR that starts within three hours.

1. In **Automation & Alerts**, press **Choose** at **Countdown to the start**. Write a start about 5 minutes from now. Warm-up: **Break music**.
   Entrance, home team: **Home goal**. Away team: **Away goal**. The entrance 2 minutes before, the home team after 30 s, and say so 5
   minutes before the entrance. Press **Add it**.
2. Go to **In-game**. → No banner. Press **Break music**. → A banner with **Entrance** and the time left to it.
3. Press **Crowd SFX**. → "You took over: no entrance by itself", for 20 s, and the break music plays on.
4. Press **Break music** twice, so that it stops and starts again. → The countdown is back, with the right time.
5. Wait. → 2 minutes before the start **Away goal** takes over in a crossfade, and the banner is **Home team enters**. 30 s later
   **Home goal** takes over from it, and the banner is **Game starts**.
6. → It fades out in the last 5 seconds, and it is silent when your clock turns to the minute you wrote. The banner is gone.
7. Write a start 4 minutes from now, and press **Break music**. When **Away goal** has come, press **Stop music**. → It is silent, and
   **Home goal** does not come. **Automation & Alerts** says "taken over by hand" in what it did.
8. Take the start away, so that the field is empty, and follow a game on OVR. Press **Break music**. → The countdown is to the start in OVR.
   Turn the automation off. → The banner goes away, and the music plays on.

### A52. What moves with the music

Covers: DC-145, DC-146, DC-147, RP-180
Needs: the standard game; on **Home goal** a song with a clear beat from **Media** (not Spotify).

1. Press **Home goal**. → One ring grows out of the shortcut and is gone in half a second.
2. Look at the shortcut and the round meter. → Their edge and size move softly **on the beat you hear**, also after two minutes. It is
   calm, and never flashes. If it is early or late, write down by how much.
3. Pause and resume. → It stands still, and goes on, with no new ring.
4. Play a Spotify song, or speech. → Nothing moves.
5. In **Setup › Look**, turn **Move to the beat** off. → It stands still. The ring at a goal still comes. Turn it on.
6. Open **Mixer**, and on a phone move a fader. → The knob here glides after it. The meters go up fast and come down softly.
7. Turn off animations in the computer's own settings, and press **Home goal**. → No ring, no beat. Turn them on.

### A53. Alerts

Covers: DC-144, DC-148, DC-149, RP-181, RP-182, RP-183, RP-184, RP-192, RW-42
Needs: the standard game, no game followed on OVR, a phone that is paired, and headphones set up (A28). For step 8 a game on OVR.

1. In **Automation & Alerts**, press **Choose** at **An alert of your own**. Write "Raffle: read the numbers", a time 3 minutes from now, and that
   it comes 2 minutes before. Turn on the soft chime. Press **Add it**. Go to **In-game** and open the phone.
2. Play **Break music** and wait. → A banner on both screens at the same time: a bell, your words, and the time that counts down. Two soft notes in
   the headphones, and nothing of them in the arena. The music plays on as before, and no shortcut is covered.
3. Press the banner in **In-game**. → It is gone there, and the phone still has it. Wait. → It goes from the phone when the time is out.
4. Open **Automation & Alerts**. → Under **Alerts** is the text with the time it came.
5. Add **One minute left of a period**. In **In-game**, press the score and then **Next period** and **Start the clock**. → The clock in the
   score goes by the second. Note what it says, and restart the box: `systemctl --user restart ovdj-engine-dev`. → When it is back, the clock has
   gone on as if the box had never been away, and the bar at the top says to check it against the arena's.
6. In the OVCP terminal: `MATCH SET CLOCK 18:50`. → Ten seconds later: "1 minute left of the 1st period: announce it", and it counts down. Press
   **Stop the clock**. → The time is gone from the banner. Press **Start the clock**. → It is back.
7. Add **The intermission ends** with the intermission 1 minute and 30 s before. `MATCH SET CLOCK 20:00`. → The clock stands. 30 s later: "The
   intermission is soon over". Press **Next period**. → The banner goes.
8. Follow a game on OVR that is played and add **A penalty ends**. → About 10 s before a player is back: "Player back: #17 home", with the right number and
   side, and no name. It can be some seconds wrong, as OVR is late.
9. Remove the automations.

### A54. Changing page

Covers: DC-153
Needs: the standard game, and songs in **Media**.

1. Start OV DJ, count to ten, and click through every page in the menu, back to **In-game** between each. → The new page is there as you
   click. No page is empty for a moment, and none makes you wait.
2. Do the same while a song plays. → As quick, and the music has no gap.
3. In **Media**, play a song in the headphones or as a preview, and go to **Set list**. → It goes silent.
4. In **Set list**, open **+ Add a lane**, and go to **Mixer** and back. → The question is gone, and nothing was added.

### A55. A wrestling show

Covers: DC-157, RP-187
Needs: a song each for three wrestlers, one short sound such as breaking glass, a bell, cheers, and intermission music, in the music folder.
Best done with someone who runs shows: write down what they look for and do not find.

1. In **Sessions**, press **Start from it** at **Professional wrestling**, and confirm. → **In-game** has six wrestlers, **Bell**, **Title
   fanfare**, **Cheers**, **Boos** and **Intermission**.
2. In **Set list**, give **Wrestler 1** to **Wrestler 3** their names (right-click, **Rename**) and drag each one's song to its lane. → **In-game**
   has the names.
3. In **Media**, set **In** for one of the songs where its first beat is. → That is where it starts from now on.
4. In **Set list**, **Timeline**, put the short sound before the first wrestler's song, as one with it. → One press plays the short sound, and
   the song straight after it.
5. Drag songs to **Intermission**, **Bell** and **Cheers**. Press **Intermission**, and then the first wrestler. → The entrance is there at
   once, and loud.
6. While it plays, press another wrestler: the interruption. → It cuts in at once, in the middle of the first one's song.
7. Press **Bell** and **Cheers** while the song plays. → Both are heard on top of it.
8. Press the wrestler that plays. → It fades out, and the intermission music does **not** come back.
9. Press the first wrestler: the winner. → The same entrance from its start.
10. Hold **Announce** while a song plays. → The music is low while you speak.
11. In **Setup › Look**, choose **Svenska**, and start from **Wrestling** in **Sessioner**. → **Wrestlare 1**, **Ringklocka**, **Titelfanfar**. Start
    from your own game type again.

### A56. The background is the sport's

Covers: DC-158, RW-43, RP-188
Needs: the standard game, and OV DJ Web open on another screen.

1. In **Sessions**, start from **Hockey**. → Behind **In-game** is the hockey rink, as before.
2. Start from **Professional wrestling**. → It is a ring instead, on every page and in OV DJ Web.
3. Press **Save this setup as one…** and choose each **Sport** in turn. → The background follows at once. The shortcuts are as easy to
   read with every one of them.
4. Choose **None**. → The background is plain.
5. Choose **Handball**, name it and save it. Start from **Hockey**, and then from the one you saved. → The handball court is back.
6. In **Setup › Look**, choose **Light**, and look at **In-game** again. → The same court, light.

### A57. By finger and by keys

Covers: DC-160, DC-161
Needs: the standard game. Steps 1 and 2 need a touch screen.

1. In **Set list**, hold a finger on a lane's name for half a second and let go. → The menu of a right click. Do the same on a song in **Media**.
2. Hold a finger on a lane's name and then move it. → The lane follows the finger, and no menu opens.
3. In **Setup › Look**, press Tab until a ring is round a switch, and press Enter. → It changes.
4. In **In-game**, press Tab until a ring is round a shortcut, and press Enter. → It plays. Press Space. → What Space does for the song
   that plays, wherever the ring is.

### A58. Handball and basketball

Covers: DC-159, RP-189
Needs: a few songs in the music folder. Best done with someone who plays the music at handball or basketball.

1. In **Sessions**, start from **Handball**. → **Game format** says two periods of 30 min, and the background is a handball court.
2. Look at **In-game**. → **Home goal**, **Away goal**, **7-metre throw**, **Suspension**, **Time-out**, **Break music**, **Half-time** and
   **Crowd SFX**. Is anything missing, or in the way?
3. Give the lanes songs, and play some of a game: a goal, a suspension, a time-out. → Each cuts in at once.
4. Open the score at the bottom, press **Next half**, set the clock to 28:55 and start it. → It says **Half 1**. After five seconds
   In-game says **1 minute left of the 1st half: announce it**.
5. Let the clock reach 30:00. → **Half-time** starts by itself.
6. In **Automation & Alerts**, open **Goal song at a goal** and give a home player a song. Press **Home goal** in In-game. → It asks who
   scored, and plays that player's song.
7. Start from **Basketball**. → Four periods of 10 min, **Quarter 1**, and **Home three** beside **Home basket**.
8. Put five songs in **Starting five** and press it for each player. → A song for each press, in order: a press stops the one that plays,
   and the next press plays the next.
9. In **Setup › Look**, choose **Svenska**, and start from **Handboll** and **Basket**. → Every name is in Swedish.
10. Start from **Hockey**. → Three periods of 20 min again.

### A59. How the next song comes in, and the bar

Covers: DC-163, DC-164, DC-165, RP-200, RP-201, RP-202
Needs: the standard game, songs on **Home goal** and **Break music**, and a sound effect. Nobody has heard this yet, so listen well.

1. Look at **In-game** when nothing plays. → Under **Announce** are three symbols: a step, a cross and a pulse. The step is white: **Cut** is
   armed. Hold the mouse over each. → Its name, and for the crossfade 4 s. There is no bar at the bottom, and no Pause, Stop music or Stop now.
2. Press **Break music**. → A bar comes at the bottom, with the song, its time left, **Pause**, **Stop music** and **Stop now**. No shortcut
   moves. Press **Home goal**. → It cuts in at once.
3. Let it end. → The break music comes back as it did before, at once.
4. Press the cross. → It is white, and the other shortcuts have a small cross in the corner. Press **Home goal**. → Both are heard for 4
   seconds while they cross over. Let it end. → The break music comes back with a crossfade too.
5. Press the pulse. → Shortcuts whose song fits the beat have a pulse in the corner, the others a cross. Press one of each. → The first comes
   in on a beat, with the beats together; the other with a crossfade.
6. Is what you armed always clear before you press? Would you have armed the wrong one in a game?
7. Go through every page while it plays. → The bar is on all of them, at the same place. Press **Pause**. → It says **Resume**, and stays.
   Press **Stop music**. → It says that it fades out, and then the bar goes.
8. Play only a sound effect. → The bar is there for as long as it is heard. Listen to a song in the headphones. → No bar.
9. Open the Game sheet over In-game while music plays, half and whole. → The bar is under it, and can be pressed.
10. Press **Edit** and **Add shortcut**, choose **Arm a transition**, **Crossfade** and **8 s**, and save. → A small square of its own beside the
    others. Drag it, make it **S**. → The S has its name too. Press **Done**, and press it. → It is lit, and the one with 4 s is not.
11. Start a game type you made before this version. → Every shortcut is where it was. **Stop music** and **Stop now** are gone from In-game, and
    where **Hand over** was is a button that goes through the three.
12. In **Setup › Look**, choose **Light**, and look at it all again. → The armed one is dark, and easy to see.

## Part B. The desk with the Stream Deck

You sit at the laptop with a Stream Deck beside you. Close every other program that uses the deck.

### B1. Plug it in, pull it out **[HW]**

Covers: SD-01, SD-02, SD-09, SD-11, SD-12
Needs: a Stream Deck, the standard game.

1. Without the deck, open **Setup › Controllers**. If a deck is in the list from before, **Remove** it: it asks once more. The app works as
   usual.
2. Plug in the deck. You need no root password. → It is shown under **Add a controller** within some seconds, by its name and serial number.
   Press **Add**. → The keys light up. The bottom line says **Deck** with a green dot.
3. Pull it out. → "Not plugged in", what to check, and a dot on the tab. Put it back. → It works again by itself.
4. Switch it off in the list. → The keys go dark. Switch it on.
5. Stop the box. → The keys turn gray and do nothing. Start the box. → They are back.
6. Quit OV DJ Desktop. → The keys go dark. Start it again. → They are back without a click.

### B2. Play from the deck **[HW]**

Covers: DC-58, SD-06, SD-13, SD-14, SD-17, SD-18, SD-21
Needs: B1. An XL shows all keys. A smaller deck shows fewer.

1. Look at the top row. → The shortcuts in the same order as **In-game**, with their colours and icons, and the next song's name.
2. Press **Home goal**. → You hear it at once. The key is lit and shows the time left.
3. Look at **Now playing**, **Title** and **Time left** in the second row. → They fit **In-game**.
4. Press it again. → It fades out.
5. Play **Break music**, then a goal. → Break music says that it is covered.
6. Press a sound effect: they come after the music. → It sounds on top of the music, and the key looks and stops as the others.
7. Press **Pause**, **Stop music** and **Stop now**. → The same as in **In-game**. **Stop now** is not gray when nothing plays.
8. In **In-game**, press **Edit**, remove a shortcut and press **Done**. In **Set list**, change a lane's colour. → The deck follows within a second.
   Press **+ Add** at the lane in **Set list**. → Its key is back.
9. Make a shortcut that plays **Break music** and runs an automation (A43). → Its key has a "+" after the name. Press it. → Both happen.

### B3. The Announce key **[HW]**

Covers: SD-20
Needs: B1. The microphone is off in **Setup › Sound**.

1. In **Setup › Controllers**, press the deck in the list and choose Announce key **While held**. Play music and hold the key. → The music is low while you hold it, and comes
   back when you let go.
2. Hold it and pull out the deck. → The music comes back.
3. Choose **On and off**. → One press lowers the music, the next brings it back.

### B4. Looks and brightness **[HW]**

Covers: SD-07
Needs: B1.

1. Choose **LCARS**, **Solarized Dark** and **Solarized Light**. → The keys change at once. All are easy to read.
2. Choose 30, 50, 70 and 100 %. → The brightness follows.
3. Restart OV DJ Desktop. → The deck is as you left it.

### B5. Choose what the keys do **[HW]**

Covers: SD-24, SD-26
Needs: B1.

1. In **Setup › Controllers**, press the deck in the list. Click an empty key in the last row and choose **Pause**. → The key on the deck changes at once.
2. Drag one key onto another. → They change places, on the deck too.
3. Read the list of what a key can do. → No score, no clock, no period and no new game.
4. Press **−** beside **Columns** twice. → The last two columns on the deck go dark.
5. Press **As the deck**. → The keys are back. Press **Standard layout**. → The first layout.

### B6. A key with your own commands **[HW]**

Covers: SD-25
Needs: B1.

1. Click a key in the editor and choose **Commands**. Give it the name `Low` and an icon. Write two lines: `MIXER 1 MASTERVOLUME 0.5` and
   `MIXER 2 MASTERVOLUME 0.5`. → The deck shows the name and the icon.
2. Play music and press the key. → The music gets lower.
3. Make another key with `MIXER 1 MASTERVOLUME 1` and `MIXER 2 MASTERVOLUME 1`. Press it. → As before.
4. Make a key with `PLAY 1-99`. Press it. → It shows "Error 401" for some seconds.
5. Press **Standard layout**.

### B7. The Headphones key **[HW]**

Covers: SD-27
Needs: B1 and the headphones of A30.

1. Give a key **Headphones**. → It says "Hold to listen".
2. Hold it. → The screen is tinted and says **HEADPHONES ONLY**. Press **Home goal** on the deck meanwhile. → You hear the goal
   song in the headphones, and the arena does not.
3. Let go. → The tint goes away. Press **Headphones** alone. → Silence in the headphones.
4. Press the headphones button on the screen, and then **Home goal** on the deck. → Only in the headphones. Press the button on
   the screen again.
5. Take `[pfl]` out of `default.toml` and restart the box. → The key is gray and says "None set up". The top bar has no headphones
   button.

### B8. Bitfocus Companion **[HW]**

Covers: SD-16
Needs: Companion on the box's computer. Switch the Stream Deck off in **Setup › Controllers** in OV DJ Desktop first. Skip this test if you do not use Companion.

1. Add the connection **Generic: TCP/UDP**: `127.0.0.1`, port `5270`, TCP.
2. Add a trigger that sends `PING` every 5 seconds.
3. Make a button that sends `PLAY 1-60` and one that sends `STOP 1-60 MIX 800`, both with `\r\n` at the end.
4. Press them. → The goal song plays and stops. OV DJ Desktop shows it within a second.

### B9. The transitions on the deck **[HW]**

Covers: SD-30, SD-36
Needs: B1 and the songs of A38. On another deck than the XL, first give a key **Transition: the next in turn** (B5).

1. Press **Standard layout** at the deck in **Setup › Controllers**. → The XL has **Cut**, **Crossfade** and **On the beat** at the left of the
   lowest row, as symbols. The armed one is white. A level meter on that row stays, and then they are not there.
2. In the editor, click the first key. → Under the keys stands **Home goal**, with what it goes over to and what a press also
   starts.
3. Choose **Break music** under **Goes over to**. → In **Set list**, **Edit lane…** at Home goal has the same.
4. Press **Crossfade** on the deck. → It is lit there and in **In-game**. Press **Home goal**, and later **Break music**. → They cross over 4 seconds.
5. With two songs that fit (A39), press **On the beat** and do it again. → They meet on the beat. Arm another in In-game. → The deck follows.
6. Choose **Nothing**.

### B10. The keys go with the game type **[HW]**

Covers: SD-31
Needs: B1.

1. At the deck in **Setup › Controllers**, drag **Stop music** onto **Pause**. → **Sessions** says "Changed since".
2. Save it there as the game type `UAT keys`. Then press **Standard layout** at the deck in **Setup › Controllers**. → The deck has its first layout.
3. In **Sessions**, press **Start from it** at **UAT keys**. → It says "The Stream Deck's keys change too." Press **Start from UAT keys**. → The
   two keys have traded places again.
4. Start from **Hockey**, which has no keys of its own. → The keys stay as they are.
5. Press **Standard layout**.

### B11. A DJ controller **[HW]**

Covers: DC-111, DC-112, DC-113, DC-114, DC-115, DC-116, DC-121, DC-174
Needs: a DJ controller with a USB cable, the standard game with songs on **Home goal** and **Break music**, and the headphones of A30 for
step 6. No other DJ program runs. Nobody has tried a real controller yet, so write down its make and model, and what does not work. If you
can, do steps 1 to 5 on Windows too.

1. Plug it in and open **Setup › Controllers**. → It is shown by its name under **Add a controller** within some seconds. Press **Add**. →
   "Connected", and its settings are open.
   Only the Pioneer DDJ-FLX4: press **Use the ready layout**. → Play, the headphones' CUE, the faders, SYNC, LOAD, the browse knob, the headphones' MIX and the
   pads (mode HOT CUE) are set. Then only press them in the steps below, instead of **Set**; write down each that does something else.
2. Under **What the decks play**, choose **Break music** for deck A and **Home goal** for deck B.
3. Press **Set** at **Play and stop** under Deck A, and then the play button on the controller. → The row names the button. Nothing plays. Do
   the same for deck B. Press **Set** at another row and then **Esc**. → That row is as before.
4. Press the play button of deck A. → You hear the break music, and the button's light is on. Press **Break music** in **In-game** to stop
   it. → The light goes out. If the lights do not work, write it down.
5. Set the two faders at **Level**. Play the break music and move its fader from the bottom to the top. → Nothing happens until it
   passes the level that is set. Then the music follows without steps or jumps.
6. Set **Listen first (PFL)** for deck B and press it. → You hear the goal song in the headphones and not in the arena. The light is on.
7. Set **Hand over** for deck A, and choose **Home goal** for Break music under **Goes over to** in its lane's dialog. Play the break music and
   press it. → It goes over to the goal song. Choose **Nothing** again.
8. Set **Stop music**, **Stop now** and **Announce**. Press them while music plays. → The same as in **In-game**.
9. Press **+ Penalty** under **Add a shortcut**, and a button. Press that button. → Penalty plays.
10. Set **Choose a song in Media** with the knob for songs, and **Add the song chosen in Media** for deck A. Go to **In-game** and turn the
    knob. → **Media** opens, and no song is added. Turn on. → The songs are chosen one after the other, in the right direction. Press the load
    button. → The song is on Break music.
11. Press **Save the layout…**. Take one control away with **×**, press **Load a layout…** and take the file. → It is back. Restart the app. →
    The controls are still set.
12. Pull out the cable while music plays. → The music goes on, and Setup says "Not plugged in". Put it back. → It works again, and
    the lights are right.
13. Switch the controller off in the list. → Its lights go out, and its buttons do nothing.

### B12. A Contour ShuttlePRO v2 **[HW]**

Covers: DC-134, DC-135, DC-136
Needs: a Contour ShuttlePRO v2, the standard game with songs on **Break music**, and the headphones of A30. No other program that uses
the ShuttlePRO runs. Nobody has tried a real one yet, so write down what does not work. "The wheel" is the inner one, "the ring" the outer one.

1. Plug it in. You need no root password. Open **Setup › Controllers**. → It is shown under **Add a controller** within some seconds. Press
   **Add**. → "Connected", and its settings are open.
2. Turn the wheel, turn the ring and press all 15 buttons, one by one. → Setup says "Wheel: forwards" when you turn it clockwise, "Ring: 7" at
   the end, and the right number of each button. Nothing on the screen scrolls or is clicked by itself.
3. Open **Media** and choose a song. Turn the wheel slowly, then fast, both ways. → The line follows, and you hear each place in the
   headphones. The arena is silent.
4. Turn the ring a little, and then all the way, both ways. → The song goes slowly, and then fast. At the third place it sounds as the song
   does. Let go. → It stops there, and is silent at once.
5. Press **Space**, and turn the wheel while the song plays in the headphones. → It plays on from the new place.
6. Hold the mouse over the list of songs and turn the ring. → The list scrolls, and the song's line stays.
7. Press button 10 and, further on, button 11. → In and Out are set where the line is. Press 15 and 14. → The next song, and the one before.
8. Open the **Set list**, **Timeline**, and choose **Break music**. Turn the wheel and the ring. → The line goes through its songs, from one to
   the next, and you hear it in the headphones. In **Covers** the ring scrolls.
9. Play **Break music** in the arena. In the timeline turn the wheel ten steps forwards. → The line goes ahead, and when the wheel rests the
   music jumps there once, 10 seconds on. Turn the ring. → You hear the song in the headphones, and the arena plays on as before.
10. Hold button 1. → The music is low for as long as you hold it. Press 13. → The music stops.
11. In Setup press **Set** at **Stop music**, then button 9. Press **+ Home goal** under **Add a shortcut**, then button 7. Press 7, then 9. →
    Home goal plays, and stops. Restart the app. → They are still set. Press **The buttons as from the start**.
12. Pull it out while you hold the ring turned. → The song stops winding, and Setup says "Not plugged in". Put it back. → It works again.
13. If you have a Stream Deck, use both at once, and plug one in and out. → The other works on.

### B13. The deck's greeting **[HW]**

Covers: SD-32
Needs: B1.

1. At the deck in **Setup › Controllers**, see that **Greet when connected** is on. Pull the deck out, count to ten and plug it in. → A puck, a skate and a
   bandy ball come in over the keys, meet in the middle and become a record. It turns once, and the keys turn into the shortcuts from the
   left. It is calm, smooth and does not flash, and the old keys are not seen first.
2. Do it again, and press **Stop music** while the record turns. → All the keys are there at once.
3. Quit OV DJ Desktop and start it. → The deck is greeted.
4. Pull the deck out and put it straight back. → The keys come back with no greeting.
5. Stop the box and start it. → No greeting.
6. Switch off **Greet when connected**, pull the deck out, count to ten and plug it in. → The keys are there with no greeting. Switch it on.

### B14. The deck moves with the music **[HW]**

Covers: SD-33
Needs: B1, A52, and a row on the deck that nothing uses, such as the third.

1. At the deck in **Setup › Controllers**, at **Level meter**, choose the free row. → The rows in use cannot be chosen.
2. Press a goal on the deck. → Its key gives one ring, then its edge moves on the beat. The meter goes from green towards red with the music.
3. Press other keys while it moves, fast. → Every press works at once.
4. Press **Stop music**. → The meter falls softly and is dark.
5. In the grid, put a shortcut on the row of the meter. → The keys of that row are back, and the setup says that the meter waits. Take it away.
   → The meter is back. Choose **Off**.

### B15. The Alerts key **[HW]**

Covers: SD-34
Needs: B1.

1. At the deck in **Setup › Controllers**, choose **Alerts** for an empty key. → The key has a bell, "Alerts" and "None now", and is gray.
2. In **Automation & Alerts**, add **An alert of your own** with a time 2 minutes from now that comes 2 minutes before. → The key shows your words and the
   time left, and flashes calmly.
3. Press the key. → It is gray again, and the banner in **In-game** is gone too. Remove the automation.

### B16. Several controllers **[HW]**

Covers: DC-154, DC-155, DC-156, SD-35
Needs: a Stream Deck and at least one more controller: another deck, a ShuttlePRO or a DJ controller. Two of the same kind are the best test.

1. Start the new version for the first time, where a Stream Deck was switched on in the version before. → The deck is in the list in
   **Setup › Controllers**, switched on, with its keys, look and brightness as they were.
2. Press **+ Add a controller**. → What is plugged in and not in the list is there, and the deck is not. Add the other one.
3. Press it in the list and give it a name, such as `Deck by the door`. → The list says that name.
4. With two decks: change a key and the look on one. → The other one is as it was. Press a shortcut on each. → Both work.
5. With two ShuttlePROs: wind the song in **Media** with one and then with the other. → Both work.
6. Pull one out, and put it into another USB port. → It is the same one, with its name and its settings, and the list says "Connected" again.
7. Switch one off. → Its lights and keys go dark and it does nothing. The other works on. Restart the app. → It is still off. Switch it on.
8. Press **Remove** at one, and wait. → "Click again", and after 4 s **Remove** again: nothing is removed. Press it twice. → It is gone from the list, and
   is offered under **Add a controller**.

### B17. A mixing surface **[HW]**

Covers: DC-170, DC-171, DC-172, DC-173
Needs: a small USB MIDI mixer. The ready layout is for the Korg nanoKONTROL2; with another one, skip step 2 and set the controls by hand. Songs on
**Break music**. Nobody has tried a real one yet, so write down its make and model, and what does not work.

1. Only the nanoKONTROL2: set **LED Mode** to **External** in Korg's own program, KONTROL Editor, once. Without that its lights do not follow.
2. Plug it in, add it in **Setup › Controllers**, and press **Use the ready layout**. → Fader 1 is the first bus, fader 8 the master, and the M buttons are the
   mutes. With another one: press **Set** at the rows under **Mixer**, and move or press the control.
3. Open **Mixer** and play the break music. Put its bus at about 50 % on the screen, and the fader on the surface at the bottom. Move it up slowly. →
   Nothing happens until it passes the level. Then the level follows, and nothing jumps.
4. Leave the fader, and move the level on the screen. Move the fader again. → It has to pass the new level first.
5. Do step 3 with the master's fader.
6. Press a mute on the surface. → The bus is silent, the button is lit, and the page says **Muted**. Unmute it on the page. → The light goes out.
7. Pull the cable out, change a level and a mute on the screen, and put it back. → No level changes. The lights are right.
8. Only with motor faders or rings of lights: press **Follows** at each fader. Move a level on the screen. → The motor or the ring goes there, and stays. Move
   it by hand. → The level follows at once, and the motor does not pull against your hand.

---

## Part C. The web screen on a phone or a tablet

The box is the laptop. Phone and laptop are on the same Wi-Fi. Find the laptop's address with `hostname -I`.

### C1. Open it and pair **[HW]**

Covers: DC-93, RP-28, RP-29, RP-30
Needs: a phone or a tablet, and the standard game.

1. On the phone, open `http://LAPTOP-ADDRESS:5271/`. → **Pair this screen**. It shows and does nothing before that.
2. Write `000000` and press **Pair**. → It says that the PIN is wrong.
3. On the laptop, press **Pair another screen** in **Setup › Server**. → A PIN of 6 digits.
4. Write the PIN and a name on the phone, and press **Pair**. → The screen opens.
5. Close the page and open it again. Restart the box. → No PIN is asked for.
6. On the phone, press **⋯** and **Pair another screen**. → A new PIN: the first one is used up.
7. Press **⋯** and **Forget this screen**. → It asks for a PIN again. Pair it.

### C2. A screen that can only look **[HW]**

Covers: RP-29
Needs: C1.

1. On the phone, forget the screen and pair it again with **View only** ticked.
2. Play a song on the laptop. → The phone shows it.
3. Press a shortcut on the phone. → Nothing plays.
4. Forget the screen, and pair it without **View only**.

### C3. Play a game from the screen **[HW]**

Covers: DC-14, RP-25, RW-01, RW-02, RW-04, RW-05, RW-06, RW-18, RW-23, RW-24, RW-29, RW-37
Needs: C1, and the sound effects of A6.

1. Look at **In-game**. → The same shortcuts, colours, icons and covers as on the desk. No technical words.
2. Press **Home goal**. → It plays at once. The desk shows it within a second. Press again. → It fades out, and says **PLAYING** until it is silent.
3. Play **Break music**, then a goal. → **COVERED**, and it comes back.
4. Press a sound effect: they come after the music. → It sounds on top of the music. If there are many shortcuts, they are lower, or you
   scroll to the last ones.
5. Press **Announce**. → The music goes low. Press it again. Change the slider **Music during announcements** and try again.
6. Press **Stop music**, and later **Stop now**. Open the Game sheet, also on a tablet on its side. → **Stop now** is still whole, above
   the sheet.
7. Tap the score, press **+** and **Done**. → The desk has the new score.
8. Start a song on the desk. → The phone shows it within a second.
9. Two people press **Home goal** on the desk and the phone at about the same time. → One song starts, not two.

### C4. Songs from the phone **[HW]**

Covers: RW-08, RW-28
Needs: C1.

1. Press **Media**. → A panel with the songs. Choose **Break music** under **Shortcut**. → What is cued and coming up, how long it is and
   what is left.
2. Search a song under **Library** and press **+ Add**. → It is last in the list, and in the desk's Set list.
3. Press **Remove** on it. → It is gone.
4. Play **Break music**. → The time left goes down.

### C5. Setup on the screen: game type, new game and teams **[HW]**

Covers: RW-17, RW-22, RW-27, RW-39
Needs: C1.

1. Open **Setup › Game type**. → The shortcuts now, and three game types. Press **Load…** at **F10 poolspel**. → A preview with what comes, what
   goes and what is missing. Press **Cancel**.
2. Press **Save file**. → The phone gets a file. Press **Choose a file…** and take it. → The same preview. Cancel it.
3. Open **Setup › Game**. Write two teams and press **Use these teams**. → The desk has them. Press **F14 2 × 20** under **Game
   format**. → **Sessions** on the desk has it chosen. Choose **Seniors 3 × 20** again.
4. While a song plays, press **New game** twice. → It says to stop the music first.
5. Stop the music and press **New game** twice. → 0–0, and nothing is played.
6. Load the session `UAT` on the desk again.

### C6. Sound effects on the screen **[HW]**

Covers: RW-07
Needs: C1, and a sound in `sfx/` that no shortcut has.

1. Open **Setup › Sound effects**. Press **Add them**. → Each new sound in `sfx/` has a shortcut.
2. Choose another sound for one of them. → It plays the new sound in **In-game**.
3. Write a name, choose a sound and press **Add**. → It is there, and on the desk it stands under **Effects**.
4. Press **Remove** on it. → It is gone, on the desk too.

### C7. The look of the screen **[HW]**

Covers: RW-03, RW-19, RW-25
Needs: C1. For step 3: the two outputs of A29.

1. In **Setup › Screen**, choose **Solarized light**, then **Dark**. → Both are easy to read.
2. Set **Shortcut text** to **Small** and **Large**. → No name is cut. The desk does not change.
3. With the set-up of A29, play and pull out the USB plug. → A banner asks to switch. Press the button. → The sound goes on. Put the plug
   back and press **Switch back to …**.

### C8. The Game sheet on the screen **[HW]**

Covers: RW-09, RW-10, RW-11, RW-12, RW-13, RW-14, RW-15, RW-16, RW-26
Needs: a day with games. Best on a tablet. Without games: open <http://127.0.0.1:8080/> on the laptop with the test server of A37.

1. In **Setup › Game time and match data**, set both to **OVR** and choose a game. → The Game sheet shows, here and on the desk.
2. Before the game → "Puck drop" and the time, and "Line-up not published yet". Less than 10 minutes before: "Line-up still missing", and a dot
   on the tab. (Test server: open `/fake/pregame?mins=8` and `/fake/roster?away=none`.)
3. Tap an event. → It is struck through on the desk too.
4. Hold it for 3 seconds. → A ring, big enough to see round your finger. Then the line is gone.
5. Open **Home**, **Away** and **Officials**. → Goalies first, coaches last.
6. Drag the top edge, and try the three buttons. Reload the page. → The size is as you left it.
7. Turn **Match data** to **Off** on the desk. → The sheet is gone from the phone too.

### C9. As an app, in both directions **[HW]**

Covers: RW-30, RW-31, RW-32
Needs: an iPhone or iPad with Safari, or Android with Chrome.

1. Safari: **Share › Add to Home Screen**. Chrome: **Install**. → The icon **OV DJ** on the home screen.
2. Open it from there. → Full screen, without the browser's bars. It may ask for a PIN once more.
3. Hold it upright and on its side. → Every button is on the screen and big enough for a finger. On a phone the menu is at the bottom.
4. Pinch, double-tap and drag the page. → It does not zoom or slide away.
5. Read the note about **Auto-Lock**, and press **OK**. Reload. → It does not come back.
6. Turn off Wi-Fi on the phone for 15 seconds. → "The box is not found…" and **Look again**. Turn it on. → It comes back.

### C10. Hand over from the screen **[HW]**

Covers: RW-34, RW-35
Needs: C1. On the desk, Home goal goes over to Break music, and a press of it also starts Crowd SFX and Penalty (A38, A40). Take
all songs off **Penalty**.

1. Look at **Hand over** on the screen. → It is gray. On a phone it is above **Stop music**.
2. Press **Home goal**. → The song and the crowd start together. A bar at the top says that Penalty did not start, until you press it. The shortcut has a small
   arrow, and Break music says **NEXT**.
3. Read **Hand over**. → "To Break music", and how, the same as on the desk. Press it. → The song goes over, and the desk shows it
   too.
4. On the desk, choose **Nothing** under **Goes over to**. Press **Home goal** on the screen. → Hand over is gray: "No hand-over
   set".

### C11. The songs' own covers **[HW]**

Covers: RW-36
Needs: C1, a song with a cover and one without. For step 3: Spotify (A32).

1. Put the song with a cover on **Home goal**, and the one without on **Away goal**. → On the screen, Home goal has the song's own
   cover after a moment. Away goal has a made-up picture.
2. Play **Home goal**. → The cover is beside the song's name at the top too. Press other shortcuts while covers are still coming.
   → They play at once.
3. Put a Spotify song on **Penalty**. → Its cover and its real title, not "Spotify track".
4. Load the session `UAT` again.

---

### C12. The screen in Swedish **[HW]**

Covers: RW-38
Needs: C1, and a phone whose language is Swedish.

1. Open the screen on the phone. → It is in Swedish.
2. Press **⋯** in the corner and choose **English** under **Språk**. → The screen is in English. Music that plays goes on. The desk does not change.
3. Close the page and open it again. → Still English. Press **⋯** and choose **As this device (Svenska)**. → Swedish again.

## Part D. Two computers: the box and the desk

The box is one computer with loudspeakers. The desk is the laptop. Both are on the same network. Install both from the same build. On
the laptop, stop its own box: `systemctl --user stop ovdj-engine-dev`. On the box, write the `default.toml` of 1.5 and add:

```toml
[pfl]
outputs = [{ network = "desks" }]
```

### D1. Pair the desk with the box **[HW] [2 PC]**

Covers: DC-92, DC-93, RP-29, RP-30
Needs: two computers.

1. On the laptop, write the box's address in **Setup › Server** and press **Connect**. → "… does not know this computer yet". Every view
   says so.
2. On the box, find the PIN: `journalctl --user -u ovdj-engine | grep PIN | tail -1`. Write a wrong PIN on the laptop first. → "Wrong PIN".
3. Write the right PIN and press **Pair**. → **Connected**. Your shortcuts are the box's.
4. Load the standard game on the box, and press **Home goal** on the laptop. → The music comes from the box.
5. Quit and start OV DJ Desktop. → Connected, without a PIN.
6. Run `ls -l ~/.config/ovdj-desktop/paired.json`. → Only you can read it.
7. Press **Forget this computer** in **Setup › Server**. → It asks for the PIN again. Pair it.

### D2. The headphones on the laptop **[HW] [2 PC]**

Covers: DC-86, DC-94, DC-96, RP-128, RP-129, SP-17
Needs: D1, headphones in the laptop.

1. In **Setup › Sound**, look at **Headphones**. → "Nobody hears them yet: turn them on here".
2. Press the headphones button in the top bar. → A message says that nobody hears the headphones, and the button does not turn on.
   In **Set list**, the small headphones under each lane are gray, and say why.
3. In **Setup › Sound**, switch on **On this computer** and choose the output. → **Ready**.
4. Press the headphones button, and then **Home goal**. → You hear the song in the laptop. The box's loudspeakers do not play it.
5. Listen for five minutes while the arena plays. → Smooth, with no cracks.
6. Turn up **Arena** in the headphones' sliders. → You hear the arena, a little late.
7. If the box has Spotify: play a Spotify song in the arena with **Arena** up. → Silence in the headphones. Spotify's sound is
   never sent.
8. Restart OV DJ Desktop. → The headphones are on, with the same output.
9. While you listen to a song, switch **On this computer** off. → "Listening ended: …" with the reason, and nothing goes to the
   arena. Switch it on.

### D3. Talk to the arena **[HW] [2 PC]**

Covers: DC-95, RP-130, RP-131, SD-28
Needs: D1 and a microphone. Turn the box's loudspeakers down first, or sit in another room.

1. Look at **Announce** in **In-game**. → **Announce**, as before. The microphone is off until you turn it on.
2. In **Setup › Sound**, switch on **Talk to the arena from this computer** and choose the microphone. → "Ready".
3. Hold **Hold to try** and speak. → The bar moves. The box is silent. Change **Louder** until the bar is good.
4. Play **Break music**. In **In-game**, hold **Hold to talk** and speak. → The music goes down and the loudspeakers have your voice. The
   button says **Talking**, how loud you are, and how late you are heard. Write down that number. It should be under about 55 ms.
5. Let go. → The music comes back.
6. Switch off the laptop's Wi-Fi while you talk. → The music comes back by itself within a second.
7. With a Stream Deck: hold its **Announce** key and speak. → The same, also when the key is set to **On and off**.
8. With a third computer or a second desk: talk from both. → The second one sees who is talking, and is not heard.
9. Switch the microphone off. → **Announce** is a normal button again.

### D4. The network is bad **[HW] [2 PC]**

Covers: DC-16, DC-30
Needs: D1.

1. Play **Break music** and pull the laptop's cable, or switch off its Wi-Fi. → The box plays on. The laptop says that it is offline
   within about 10 seconds.
2. Press **Home goal** at once after you pull it. → After 3 seconds: "Not delivered · press again". It does not play later by itself.
3. Put the network back. → Connected, and the screen is right.
4. Shut the laptop's lid for a minute and open it. → Connected again by itself.

### D5. Who may see what was played **[HW] [2 PC]**

Covers: DC-100, RP-142
Needs: D1. OV DJ Desktop is also installed on the box, or you use the OVCP terminal of an OV DJ Desktop that runs there.

1. Look in **Setup** on the laptop. → There is no tab **Admin**. In the laptop's OVCP terminal, write `PLAYLOG`. → 503.
2. In OV DJ Desktop on the box, open **Setup › Admin**. → **Who may see this** has the laptop's name, with **No**.
3. Switch it to **Admin**. → The laptop gets the tab **Admin** at once, with the same games.
4. On the laptop, save a game as a spreadsheet. → The file is on the laptop.
5. Switch it off on the box. → The tab goes away on the laptop.
6. Switch it on again. On the laptop, press **Forget this computer** and pair again. → It has no tab **Admin**: pairing never
   gives it.
7. Open the web screen on a phone. → Nothing there is about the list of played songs.

### D6. Hear the arena on the laptop **[HW] [2 PC]**

Covers: DC-94, RP-128, SP-17
Needs: D1. On the box, take `[pfl]` out of `default.toml`. Write this for channel 1 instead of `output`, with the loudspeakers'
name from `ovdj-engine --list-outputs`, and restart the box:

```toml
outputs = [
  { name = "THE-LOUDSPEAKERS-NAME" },
  { network = "desks" },
]
```

1. On the laptop, look at **Headphones** in **Setup › Sound**, with **On this computer** on. → "You hear what channel 1 plays in
   the arena".
2. Press **Break music**. → The loudspeakers and the laptop play it, the laptop a little late. A goal song that covers it sounds
   the same in both.
3. Listen for five minutes. → Smooth in both.
4. Quit OV DJ Desktop while it plays. → The loudspeakers play on without a gap. Start it again. → You hear it again.
5. If the box has Spotify: play a Spotify song. → The loudspeakers play it. The laptop is silent.
6. Leave the line with `network` in channel 1, and add `[pfl]` with `outputs = [{ network = "desks" }]` too. Restart. → The box
   does not start: the desks are one output, and only one may have it. Then put back the `default.toml` of part D.

---

### D7. Plan with a language model **[HW] [2 PC]**

Covers: RP-156, RP-157
Needs: Claude Code, or another program that speaks MCP, on the laptop and on the box. Songs in the music folder.

1. On the box, write `enabled = true` under `[mcp]` in `default.toml` and restart the engine. → Its log says "MCP on http://127.0.0.1:5272/mcp".
2. On the box: `claude mcp add --transport http ovdj http://127.0.0.1:5272/mcp`. Start `claude` and ask which lanes there are. → It tells
   of the same lanes and songs as the desk shows.
3. Ask it to put three songs with "rock" in the style on **Break music**. → They come on the desk at once.
4. Play **Break music** and ask it to take one of its songs away. → It says that the lane plays, and nothing changes. The music goes on.
5. Ask it to play a song. → It says that it cannot.
6. Ask it to make a game type for a youth game, with break music and a goal song. → It says where the file is, and the lanes on the desk stay
   as they are. Load the file on the desk. → The lanes and songs are there.
7. Set `address = "0.0.0.0"` under `[mcp]`, restart, and add it on the laptop with the box's address. → It is refused.
8. Make a token as the engine's README says, and add it with the token. → It works. `UNPAIR` it. → It is refused again.
9. Take `enabled = true` away and restart. → It is gone.

### D8. The box fails, and the desk plays **[HW] [2 PC]**

Covers: DC-141, DC-142, DC-143, RW-41
Needs: three songs on the laptop's own disk, and the web screen on a phone.

1. On the laptop, open **Setup › Sound**. Under **If the box is gone**, add two break songs and choose a goal song. Press **Try it**. → You
   hear the first one from the laptop. Press **Stop**.
2. Play **Break music** and pull the box's network cable. → After about 5 seconds the desk says how long the box has been gone, and
   offers **Break music** and **Goal song**. The box still plays, as the bar says it may. The phone says how long the box has been gone.
3. Put the cable back. → The bar goes away, and the music has not stopped.
4. Pull the box's power. Press **Goal song** in the bar. → The laptop plays it, and the bar is red and says **THIS COMPUTER PLAYS**. At its
   end it is silent, and the bar offers again.
5. Press **Break music**. Go to other pages. → The bar is on every page. Press **Next song**. → The other one plays.
6. Give the box its power again and wait. → The bar turns green: "The box is back". The laptop's song goes on, and the box plays nothing.
7. Press **Stop it here**. → It fades out and the bar is gone. Everything works as before.
8. Take away the songs in **Setup › Sound** and pull the cable again. → Nothing is offered.

### D9. A message to your phone when something goes wrong **[HW]**

Covers: RP-177
Needs: a phone with the app ntfy, the box on the internet, and a USB sound card.

1. In ntfy, subscribe to a long name of your own. In the box's `default.toml`, write `[notice]` with `url = "https://ntfy.sh/THAT-NAME"` and
   `arena = "UAT"`, and restart. → No message. The log says that notices are sent, and not the address.
2. Play something and pull the USB sound card. → A message within some seconds: UAT, the time, and which output is lost. No song is
   named in it.
3. Restart the box with `systemctl --user restart ovdj-engine-dev`. → No message.
4. Run `systemctl --user kill -s KILL ovdj-engine-dev`. → It starts again, and a message says so.
5. Take `[notice]` away and restart. Do step 4 again. → No message.

---

## Part E. In the arena

The box is connected to the arena's loudspeakers. Do this when nobody else is there. Begin with the amplifier low. Use your own
files, not Spotify: Spotify is not licensed for playing in public.

### E1. The right loudspeakers **[HW]**

Covers: RP-75, RP-76, RP-77
Needs: the arena's amplifier.

1. Run `ovdj-engine --list-outputs` and write the sound card's name in `default.toml` for channel 1 and 2. Restart.
2. Write `MIXER 1 TEST` in the OVCP terminal. → The tone is in the arena. The same with `MIXER 2 TEST`.
3. If the amplifier has only one cable: add `mono = true` to both channels and restart. Play a song with a clear left and right side. →
   You hear all of it.
4. Restart the computer. → The same loudspeakers, without a change.

### E2. The level in the arena **[HW]**

Covers: DC-63, DC-66, RP-19, RP-105, RP-108
Needs: E1, and the songs for a real game.

1. Switch on **Equally loud songs**, at −18 LUFS. Set the amplifier so that a goal song is as loud as you want it.
2. Play ten songs, old and new. → You do not need to touch the amplifier.
3. Is one still too loud or too quiet? Change its **Level** in **Media**. → It is right at its next start.
4. Stand far away. Let a goal cover the break music and come back. → No click and no hole in the sound.

### E3. Your voice in the arena **[HW]**

Covers: DC-95, RP-130, RP-131
Needs: E1, D3, and a microphone. Two computers if you can.

1. Stand where you will sit in a game. Set **Louder** to 0 dB and hold **Announce**. → The arena hears you. Is there a howl? Let go, turn the
   microphone down, or move it away from the loudspeakers.
2. Ask someone to stand on the ice. → They understand every word over the music. If not, lower **Music during announcements**.
3. Talk for a minute over the arena's Wi-Fi. → No words are lost. If words are lost, write it down: it decides how the voice is sent
   later on.
4. Do you hear yourself so late that it is hard to speak? Write down the number on the button.

### E4. Pull the cable in the arena **[HW]**

Covers: DC-34, RP-42
Needs: the standby set-up of A29 with the arena's sound card first.

1. Play **Break music** and pull the sound card's USB plug. → The red banner on every screen within some seconds.
2. Press **Switch to standby**. → The music goes on where the standby is connected.
3. Put the plug back and press **Switch back to …**. → The arena has the music again.

### E5. A whole game **[HW]**

Covers: DC-14, DC-24, DC-26
Needs: E1 to E3. A training game or a real one, with everything you use at a game: desk, deck and tablet.

1. Load your game type before the warm-up. Start the warm-up music. Restart nothing during the game.
2. Use it as usual: warm-up, break music at each whistle, goals, penalties, announcements, intermissions.
3. Write down each time that something did not do what you expected, with the time on the clock.
4. After the game, save the log: `journalctl --user -u ovdj-engine --since today > game.log`. → No press was lost, no song was wrong, and
   nothing had to be restarted.

### E6. Quicker from the press to the sound **[HW]**

Covers: RP-149, RP-152
Needs: E1. Do it at home first, on the laptop, and then on the Pi. A whole evening, so not on a game day.

1. Press **Home goal** in **In-game** a few times. → Remember how long it takes before you hear it.
2. In `default.toml`, write `[sound]` and under it `buffer = 256`. Restart. → The song comes noticeably sooner after the press.
3. Let **Break music** play the whole evening, and use the computer for other things meanwhile. → No crackling and no holes. Afterwards run
   `journalctl --user -u ovdj-engine-dev --since today | grep "had a gap"`. → No lines. Each line is a gap that the box noticed.
4. If it crackles, try 512 and then 1024. Write down the computer and the smallest number without crackling and without such lines: it decides the usual
   setting later on ([#279](https://github.com/fa1k3n/ovdj/issues/279)).
5. Write `buffer = 10`. Restart. → The box does not start, and its log says that the number must be 64 to 8192. Wait ten seconds. → The same line is
   the last one in the log: it does not try again and again. Take the line away, or keep the number that worked, and restart. → It works.
6. Run `pkill -9 -x ovdj-engine`. → The box is back after about 2 s, with your shortcuts.

---

## Part F. Plan at home with a USB stick

"The venue" is the box with its music folder. "Home" is the laptop with **another** music folder. With one computer: do F1, then change
`media` in `default.toml` to another folder, reset (1.6) and restart. Change back before F5.

### F1. At the venue: save the list of songs **[HW]**

Covers: DC-82, RP-118
Needs: the venue's computer and a USB stick.

1. Open **Setup › Venues**. Plug in the stick. → A button **Save to** and the stick's name. It is gray until the venue has a name.
2. Write the venue's name and press the button. → "Saved … songs to …. Eject it before you pull it out."
3. Look on the stick. → A file with the venue's name and today's date. Only a list: no songs, and nothing from Spotify.
4. Try **Save somewhere else…**. → The same file where you choose.

### F2. At home: read the list **[HW] [2 PC]**

Covers: DC-83, RP-119
Needs: F1.

1. Plug in the stick at home and open **Setup › Venues**. → **Read** and the venue's name.
2. Press it. → The venue is in the list with the age of its songs. The bottom line says "Planning for …".
3. Open **Media**. → The venue's songs are there with a mark of their own.
4. Click a song that only you have. → "not at …". You can still use it.
5. Click a venue song and add it to **Home goal** with **E**. → It is added. It says that it is silent until you find it on Spotify.

### F3. Find the venue's songs on Spotify **[HW] [2 PC]**

Covers: DC-83, RP-117
Needs: F2, and Spotify logged in at home.

1. In **Media**, click a venue song and press **Find on Spotify**. → Up to ten suggestions, the likeliest first, each with how much longer or
   shorter it is.
2. Press **It is this one** on the right one. → "you picked".
3. Press Play. → You hear it from Spotify.
4. Set an In point and a level.
5. Do the same with a song that has another length on Spotify. → It works. The length is told.
6. Restart the box. → Your choices are kept.
7. Press **Not this one** and find it again.

### F4. Save the plan to the stick **[HW] [2 PC]**

Covers: DC-84, RP-120
Needs: F3.

1. Put three songs on **Home goal**: the two of F3 and one Spotify song that the venue does not have.
2. In **Sessions**, press **Save this setup as one…** and write a name. → "Planned for …".
3. Press **Save to** and the stick's name. → "Saved … to …".

### F5. Back at the venue: load the plan **[HW] [2 PC]**

Covers: DC-84, RP-120
Needs: F4.

1. Plug in the stick at the venue. Open **Sessions**. → Among the game types is your plan, with the venue it is made for.
2. Press **Start from it**. → It says which songs have points to check, and how many are from Spotify.
3. Press **Start from …**, and in **In-game** press **Home goal**. → The venue's own file plays, not Spotify, from your In point.
4. In **Media**, click the song that had another length. → "check the points". Set the In point, or press **It is right**. → The mark goes
   away.
5. Look at the Spotify song. → "not at the venue". It is not refused.
6. At home, in **Setup › Venues**, press **Planning for it** and then **Remove** twice. → The venue is gone, and so is the text in the bottom
   line.

---

## Part G. The Raspberry Pi kit

This has never been tried on a real Pi. Use a **spare** SD card, so that what the Pi does today is safe. The whole guide is
[packaging/kit/GUIDE.md](../packaging/kit/GUIDE.md).

### G1. Make the kit **[HW] [2 PC]**

Covers: RP-121
Needs: a Raspberry Pi 4, a spare SD card, a USB sound card, a network cable, and the two packages (1.2).

1. Write Fedora's ARM image to the card. **Check with `lsblk` that `sdX` is the card: everything on it is erased.**
   `sudo arm-image-installer --image=FEDORA.raw.xz --target=rpi4 --media=/dev/sdX --resizefs`
2. Start the Pi with the card and the cable. Make a user.
3. Copy the two packages to it, and run `sudo dnf install ./ovdj-engine-*.rpm ./ovdj-kit-*.rpm`.
4. Run `sudo ovdj-kit setup --country SE`. → It ends with the network's name, the password and the address. Write them on a label.
5. Run it again. → The same password. Songs and shortcuts stay.

### G2. Play from a phone **[HW]**

Covers: RP-123, SP-16
Needs: G1. Only the Pi, its sound card and a phone.

1. Pull the power, wait 10 seconds and plug it in. → After about a minute the phone finds the network **OV DJ**.
2. Join it with the password. Open <http://ovdj.local>. If that fails: <http://10.42.0.1>. Write down which one worked. → The web screen,
   **without** a PIN.
3. Press **Home goal**. → A sample song in the loudspeaker. **Stop music** fades it.
4. Run `sudo ovdj-kit sound` on the Pi. → The outputs. Choose another with `sudo ovdj-kit sound NAME`, for example HDMI. Then go back.
5. Copy a song of your own to `/home/ovdj/Music`. → It is in **Media** after a few seconds.
6. Connect OV DJ Desktop on a laptop on the same Wi-Fi to `ovdj.local`. → No PIN. **Setup › Spotify** says that Spotify does not play here, and
   why.

### G3. Another Wi-Fi name and password **[HW]**

Covers: RP-122, RW-33
Needs: G2.

1. On the phone, open **Setup › Network**. → The kit's own name and password.
2. Write a new name and password and press **Save**. → The screen says which network to join.
3. Join it. → The screen comes back.

### G4. The kit on the venue's Wi-Fi **[HW]**

Covers: RP-122, RW-33
Needs: G3, opened as `http://ovdj.local`, and a Wi-Fi you know.

1. In **Setup › Network**, press **The venue's**. → The networks near you.
2. Choose yours, write a **wrong** password and press **Join**. → Within about a minute the kit's own network is back, and the screen says what went
   wrong.
3. Do it again with the right password. Join the same network with the phone. → <http://ovdj.local> opens, without a PIN.
4. Open it on another phone. → That one must give a PIN: `sudo ovdj-kit pin` shows it.
5. Press **Its own** to go back.

### G5. Take the kit away **[HW]**

Covers: RP-121
Needs: G1.

1. Run `sudo ovdj-kit remove`. → The network and the start at power on are gone. The songs in `/home/ovdj` stay.
2. Put the old SD card back. → The Pi does what it did before.

### G6. The list of what was played, on the kit **[HW] [2 PC]**

Covers: RP-142
Needs: G4, on the venue's Wi-Fi, and OV DJ Desktop on a laptop on the same Wi-Fi. Do this before G5.

1. In OV DJ Desktop, connect to `ovdj.local`. Get the PIN with `sudo ovdj-kit pin` on the Pi, and pair. → **Connected**. There is no
   tab **Admin** in **Setup**.
2. In the OVCP terminal, write `PAIRED`. → The names of the paired screens, with the laptop's.
3. On the Pi, run `sudo ovdj-kit admin "NAME"` with that name. → "… is an admin now". The tab **Admin** comes at once.
4. Play a song, stop it, and press **Check** there. → Nothing was changed.
5. Run `sudo ovdj-kit admin "NAME" off`. → The tab goes away.
6. Run it with a name that is not there. → It says that no paired screen has that name.

### G7. A hand-over on the beat, on the Pi **[HW] [2 PC]**

Covers: RP-134, RP-138
Needs: G2, step 6. Do this before G5. It has never been tried on a Pi.

1. In OV DJ Desktop, put **One Man Up** (128 BPM) on **Home goal** and **Fresh Ice** (126 BPM) on **Break music**, and click each so
   that it is next. They are sample songs of the kit.
2. In **Set list**, right-click **Home goal** and press **Edit lane…**. Choose **Break music** under **Goes over to**, then **On the beat** and **8 beats**, and
   press **Save**. Open it again. → "The
   songs that are next: on the beat". If it says that no beats are known, wait a few minutes: the Pi may still be measuring the songs.
3. Press **Home goal**. Arm **On the beat**, and after 15 seconds press **Break music**. → The beats fall together. The sound has no cracks and no gaps,
   during the 8 beats and after.
4. Run `top` on the Pi while you do it again. → Write down the highest CPU of `ovdj-engine`.

---

## Part H. OV DJ Desktop and OV DJ Engine on Windows

In H1 to H5 the box runs on another computer (part D), and Windows has only the desk. In H6 to H10 the box is on Windows too. Its sound
has never been tried on a real Windows computer. Spotify does not play from a box on Windows yet.

### H1. Install **[HW] [2 PC]**

Covers: DC-90
Needs: Windows 10 or 11, and `ovdj-…-windows-x64.exe` (1.2).

1. Start the installer. → Windows warns, because it is not signed. Press **More info** and **Run anyway**.
2. Choose to install for you only. → No administrator password is asked for.
3. Choose **Only OV DJ Desktop: OV DJ Engine runs on another computer**.
4. Start **OV DJ Desktop** from the Start menu. → The splash, then the main window. It says that it is not connected.

### H2. Use it with the box **[HW] [2 PC]**

Covers: DC-90, DC-92
Needs: H1 and D1.

1. In **Setup › Server**, write the box's address and pair with the PIN. → **Connected**.
2. Do A4, A7 and A10 in short: play, announce, and move a song in the Set list. → As on Fedora.
3. In **Sessions**, press **Save this setup as one…** and give it a name. → The file is in `Documents\OV DJ`.
4. Plug in a USB stick and open **Setup › Venues**. → The stick has a button.
5. Press **F11**. → Full screen without a frame.

### H3. The Stream Deck on Windows **[HW] [2 PC]**

Covers: DC-91
Needs: H2 and a Stream Deck.

1. Start Elgato's Stream Deck app. Switch on **Stream Deck** in OV DJ Desktop. → Setup says to close Elgato's app. The keys are still Elgato's.
2. Quit Elgato's app. → OV DJ Desktop takes the deck. Press **Home goal**. → It plays.

### H4. Headphones and microphone on Windows **[HW] [2 PC]**

Covers: DC-94, DC-95
Needs: H2, and headphones and a microphone in the Windows computer.

1. Do D2, steps 3 to 5. → You hear the song.
2. Do D3, steps 2 to 5. → The box has your voice. Windows may ask if the app may use the microphone: say yes.

### H5. Update and remove **[HW] [2 PC]**

Covers: DC-90
Needs: H2.

1. Run the installer again. → Your settings, the pairing and your game types are there.
2. Remove **OV DJ** in Windows' settings. → **OV DJ Desktop** is gone from the Start menu. `%APPDATA%\ovdj-desktop` and `Documents\OV DJ` stay.

### H6. The box on Windows: install and play **[HW]**

Covers: RP-124, SP-16
Needs: Windows 10 or 11 with loudspeakers, songs in the Windows **Music** folder, and no `%APPDATA%\ovdj` from before.

1. Run the installer for you only. Choose **Both, on this computer**. Leave **Start OV DJ Engine with Windows** ticked.
2. At the end, start both. → The icon of OV DJ Engine is in the tray, by the clock (perhaps behind the small arrow). OV DJ Desktop says **Connected**. If
   it still has the address of part D, write `127.0.0.1` in **Setup › Server** and press **Connect**.
3. **In-game** has the shortcuts of **Hockey** by itself. In **Media**, put songs on **Home goal** and **Break music**. → Your songs from the
   Music folder are there.
4. Press **Break music**, then **Home goal**. → You hear them in the loudspeakers, clean and without breaks. **This is the first time that the
   sound is tried on Windows.** Do A5 and A7 as well.
5. Open **Setup › Spotify**. → It says that OV DJ cannot play Spotify on a Windows computer yet.

### H7. The icon in the tray, and the setup **[HW]**

Covers: RP-124
Needs: H6.

1. Click the icon. → The web screen opens in the browser.
2. Right-click it. → Open the web screen, Change the setup…, Restart, Show the log, Quit.
3. Choose **Show the log (and the PIN)**. → Notepad opens the log.
4. In PowerShell, run `& "$env:LOCALAPPDATA\Programs\OV DJ\ovdj\ovdj-engine.exe" --list-outputs`. → The computer's sound outputs with their names.
5. Choose **Change the setup…**. → Notepad opens `default.toml`, with your Music folder in it. Write another output's name for channel 1 and
   2, save, and choose **Restart, with the setup as it is now**. → The sound comes from that output. The shortcuts are kept.
6. Play a song and choose **Quit: stops the music**. → Silence, and the icon is gone. OV DJ Desktop says that it is offline.
7. Start **OV DJ Engine** from the Start menu. → The icon is back, and OV DJ Desktop is connected. Your shortcuts are there and nothing plays by
   itself.

### H8. Let a phone reach the box on Windows **[HW]**

Covers: RP-124
Needs: H6 and a phone on the same Wi-Fi. Windows must call that network **private** (Settings › Network).

1. In **Change the setup…**, write `address = "0.0.0.0"` under `[ovcp]`, save, and choose **Restart, with the setup as it is now**. → Windows may ask
   if OV DJ Engine may use the network. Allow it on private networks only.
2. Find the computer's address with `ipconfig`. Open `http://ITS-ADDRESS:5271/` on the phone. → **Pair this screen**.
3. Find the PIN with **Show the log (and the PIN)**. Pair, and press **Home goal** on the phone. → It plays.
4. If you can be administrator: remove the program, and install it for everybody with the firewall choice ticked. → Windows does not ask, and
   the phone gets in. In **Windows Defender Firewall**, the rule **OV DJ** is for private networks only.

### H9. The box on Windows stops, crashes and starts again **[HW]**

Covers: RP-124
Needs: H7.

1. Play a song. In PowerShell, run `taskkill /F /IM ovdj-engine.exe`. → The music stops. After a few seconds OV DJ Desktop is connected again, with your
   shortcuts. Nothing plays by itself.
2. Set the score to 2–1. Log out of Windows and log in. → OV DJ Engine starts by itself. The score and the shortcuts are there.
3. In **Change the setup…**, write a wrong word, for example `outputt = "default"`. Save and restart it from its menu. → After some tries a
   notice says "OV DJ Engine does not start", with the line that is wrong. It does not go on for ever.
4. Correct it, save, and choose **Restart, with the setup as it is now**. → It works again.

### H10. Update and remove the box on Windows **[HW]**

Covers: RP-124
Needs: H6. Do this last.

1. Play a song and run the installer again. → It stops OV DJ Engine, updates it, and offers to start it. Your shortcuts are there.
2. Remove the program in Windows' settings while OV DJ Engine runs. → The icon goes away and the music stops. OV DJ Engine and OV DJ Desktop are gone from the
   Start menu.
3. Look in `%APPDATA%\ovdj`. → Your setup, your shortcuts and the log stay. Your music is not touched.

---

## Not tested by hand

Every requirement that no test above covers, and why.

### Tested by machine only

"Automatic" means the Robot tests, the OVCP scripts and the unit tests, which run on every change. The file names are in
[requirements/](../requirements/README.md).

| Requirement | What | Why not by hand |
|---|---|---|
| DC-01 | Builds for Fedora, Windows and macOS | Fedora is used in part A and Windows in part H. macOS has never been built. The row is still a draft. |
| DC-15 | Tests can drive the app | Internal: only for the automatic tests. |
| DC-109 | The names are written in one place | Nothing to see. Automatic. |
| DC-67, RP-109 | Settings and data move from the old name RinkDJ | Happens once per computer, and your computers have done it. Automatic. |
| SP-10 | Tests run without a Spotify account | Internal: it is about the tests. |
| SD-10 | Key pictures and layout are tested without a deck | Internal: it is about the tests. |
| SD-19 | Only safe path data is drawn as an icon | Needs a harmful file made on purpose. Automatic. |
| RW-20 | 200 taps during a storm of updates are all sent | Too fast for a hand. Automatic. C3 and E5 are the nearest by hand. |
| RW-40 | The web page comes up by itself when the network was away as it loaded | Automatic: the network must go in the short moment that the page loads. |
| RP-08, RP-14, RP-15, RP-84, RP-85 | Details of the commands for a lane: clear, played songs, start and end points, shuffle | No screen shows them directly, or no screen uses them any more. Automatic. |
| RP-20 | The curve of the volume | No screen has it. Automatic. |
| RP-22, RP-23, RP-24, RP-26, RP-27 | Repeated commands, names, numbered events, idle connections, slow lookups | Internal to the protocol. Automatic. D4 is the nearest by hand. |
| RP-31 | Foreign web pages are refused | Needs a hostile web page. Automatic. |
| RP-34 | Reads saved files from old versions | Needs old files. Automatic. |
| RP-35 | A damaged saved file is replaced by its backup | Means breaking your data on purpose. Automatic. |
| RP-54 | The next Spotify song is kept ready | Not seen directly. A33 step 3 (starts within 2 seconds) shows the effect. |
| RP-63, RP-65, RP-67 | Wrong game type files are refused | Needs broken files made on purpose. Automatic. |
| RP-112 | Whole random games with two desks agree after every step | Thousands of steps, made by a program. E5 is the nearest by hand. |
| RP-159 | What scripts hear and send | Automatic. A48 uses the shipped ones. |
| RP-160, RP-161 | What a script cannot reach, and its limits | Automatic: scripts that misbehave, made for the test. |
| RP-163 | Automations are kept over a restart, and with sessions and game types | Automatic. |
| RP-164 | `PLAY … THEN …` hands over this once | Automatic: a command with no button. |
| RP-168 | A crossfade keeps where its cut was, over a restart, in sessions and in game types | Automatic. A14 step 7 shows, without a restart, that the cut comes back where it was. |
| RP-169, RP-170 | Too many connections, too long lines, one that does not read, and lines that are not UTF-8 | Automatic: programs that misbehave, made for the test. |

### Retired

These rows are replaced by others, or taken away. The row itself names what replaced it, and the tests cover that one.

- Sessions: SE-01, SE-02, SE-03, SE-04, SE-05, SE-06, SE-07, SE-08, SE-09, SE-10, SE-11, SE-12, SE-13, SE-14, SE-15, SE-17
- Desk: DC-02, DC-03, DC-04, DC-05, DC-06, DC-07, DC-08, DC-09, DC-12, DC-38, DC-39, DC-44, DC-45, DC-49, DC-51
- Stream Deck: SD-03, SD-04, SD-05, SD-08, SD-15, SD-22, SD-23

## Results

Write **OK**, **Fail** or **Skipped**, and a few words.

| Test | Title | Needs | Result |
|---|---|---|---|
| A1 | Start, splash and full screen | laptop | |
| A2 | A new box gets the standard game type | laptop | |
| A3 | Find songs and put them on shortcuts | laptop | |
| A4 | Play and stop a shortcut | laptop | |
| A5 | A goal covers the break music, which comes back | laptop | |
| A6 | Sound effects, and the buses | laptop | |
| A7 | Announce, Stop music and Stop now | laptop | |
| A8 | The landscape and the level meter | laptop | |
| A9 | Score, teams and game format by hand | laptop | |
| A10 | The Set list: covers and playback | laptop | |
| A11 | The bin, and moving lanes | laptop | |
| A12 | The lane's switches | laptop | |
| A13 | The timeline: make a mix | laptop | |
| A14 | The timeline: cut, zoom and take away | laptop | |
| A15 | Media: the part of a song and its level | laptop | |
| A16 | Media: drag to a lane, zoom, and the song that plays | laptop | |
| A17 | The song list: views, order and filter | laptop | |
| A18 | Sessions | laptop | |
| A19 | A new game with the same songs | laptop | |
| A20 | Change the lanes and save them as a game type | laptop | |
| A21 | Start from a game type | laptop | |
| A22 | Equally loud songs | laptop | |
| A23 | The look, and the tabs in Setup | laptop | |
| A24 | A restart in the middle of a game | laptop | |
| A25 | The box goes away | laptop | |
| A26 | Songs come and go in the music folder | laptop | |
| A27 | The OVCP terminal | laptop | |
| A28 | The setup file, right and wrong | laptop, USB sound card [HW] | |
| A29 | The sound is lost | laptop, USB sound card [HW] | |
| A30 | Listen in the headphones first | laptop, USB sound card, headphones [HW] | |
| A31 | Compare two songs, and hear a transition | laptop, USB sound card, headphones [HW] | |
| A32 | Log in to Spotify | laptop, Spotify | |
| A33 | Play Spotify songs | laptop, Spotify | |
| A34 | Spotify without a network | laptop, Spotify | |
| A35 | Spotify and more than one output | laptop, Spotify, two outputs [HW] | |
| A36 | Follow a real game from OVR | laptop, a day with games | |
| A37 | The Game sheet | laptop, a game or the test server | |
| A38 | A goal song hands over to the break music | laptop | |
| A39 | A hand-over on the beat | laptop, good headphones or loudspeakers | |
| A40 | One press starts several shortcuts | laptop | |
| A41 | The list of what was played | laptop | |
| A42 | A private session | laptop | |
| A43 | Make In-game's shortcuts your own | laptop | |
| A44 | The update from Puckspin to OV DJ Desktop | a computer with Puckspin [HW] | |
| A45 | The first-time tour | laptop; a phone or the deck for step 10 | |
| A46 | In Swedish and in English | laptop | |
| A47 | The mixer | laptop; a second screen for step 6 | |
| A48 | Automation | laptop; a game on OVR for step 8 | |
| A49 | A goal song for each player | laptop; a game on OVR for steps 8 and 9 | |
| A50 | The sponsor report | laptop | |
| A51 | The countdown to the start | laptop; a game on OVR for step 8 | |
| A52 | What moves with the music | laptop; a phone for step 6 | |
| A53 | Alerts | laptop, phone, headphones; a game on OVR for step 8 | |
| A54 | Changing page | laptop | |
| A55 | A wrestling show | laptop | |
| A56 | The background is the sport's | laptop | |
| A57 | By finger and by keys | laptop; a touch screen for steps 1 and 2 | |
| A58 | Handball and basketball | laptop | |
| A59 | How the next song comes in, and the bar | laptop, good headphones or loudspeakers | |
| B1 | Plug it in, pull it out | laptop, deck [HW] | |
| B2 | Play from the deck | laptop, deck [HW] | |
| B3 | The Announce key | laptop, deck [HW] | |
| B4 | Looks and brightness | laptop, deck [HW] | |
| B5 | Choose what the keys do | laptop, deck [HW] | |
| B6 | A key with your own commands | laptop, deck [HW] | |
| B7 | The Headphones key | laptop, deck, headphones [HW] | |
| B8 | Bitfocus Companion | laptop, Companion [HW] | |
| B9 | The transitions on the deck | laptop, deck [HW] | |
| B10 | The keys go with the game type | laptop, deck [HW] | |
| B11 | A DJ controller | laptop, a DJ controller, headphones [HW] | |
| B12 | A Contour ShuttlePRO v2 | laptop, ShuttlePRO, headphones [HW] | |
| B13 | The deck's greeting | laptop, Stream Deck [HW] | |
| B14 | The deck moves with the music | laptop, Stream Deck [HW] | |
| B15 | The Alerts key | laptop, Stream Deck [HW] | |
| B16 | Several controllers | laptop, two or more controllers [HW] | |
| B17 | A mixing surface | laptop, a USB MIDI mixer [HW] | |
| C1 | Open it and pair | laptop, phone or tablet [HW] | |
| C2 | A screen that can only look | laptop, phone or tablet [HW] | |
| C3 | Play a game from the screen | laptop, phone or tablet [HW] | |
| C4 | Songs from the phone | laptop, phone or tablet [HW] | |
| C5 | Setup on the screen: game type, new game and teams | laptop, phone or tablet [HW] | |
| C6 | Sound effects on the screen | laptop, phone or tablet [HW] | |
| C7 | The look of the screen | laptop, phone or tablet [HW] | |
| C8 | The Game sheet on the screen | laptop, phone or tablet, a day with games [HW] | |
| C9 | As an app, in both directions | laptop, phone or tablet [HW] | |
| C10 | Hand over from the screen | laptop, phone or tablet [HW] | |
| C11 | The songs' own covers | laptop, phone or tablet, Spotify [HW] | |
| C12 | The screen in Swedish | laptop, phone in Swedish [HW] | |
| D1 | Pair the desk with the box | box, laptop [HW] [2 PC] | |
| D2 | The headphones on the laptop | box, laptop, headphones [HW] [2 PC] | |
| D3 | Talk to the arena | box, laptop, microphone [HW] [2 PC] | |
| D4 | The network is bad | box, laptop [HW] [2 PC] | |
| D5 | Who may see what was played | box, laptop, phone [HW] [2 PC] | |
| D6 | Hear the arena on the laptop | box, laptop [HW] [2 PC] | |
| D7 | Plan with a language model | box, laptop, Claude Code [HW] [2 PC] | |
| D8 | The box fails, and the desk plays | two computers, a phone [HW] | |
| D9 | A message to your phone when something goes wrong | the box, a phone with ntfy, USB sound card [HW] | |
| E1 | The right loudspeakers | arena [HW] | |
| E2 | The level in the arena | arena [HW] | |
| E3 | Your voice in the arena | arena, microphone [HW] | |
| E4 | Pull the cable in the arena | arena, a second output [HW] | |
| E5 | A whole game | arena [HW] | |
| E6 | Quicker from the press to the sound | laptop, then the Pi; sound card [HW] | |
| F1 | At the venue: save the list of songs | venue and home, stick [HW] | |
| F2 | At home: read the list | venue and home, stick [HW] [2 PC] | |
| F3 | Find the venue's songs on Spotify | home, stick, Spotify [HW] [2 PC] | |
| F4 | Save the plan to the stick | venue and home, stick [HW] [2 PC] | |
| F5 | Back at the venue: load the plan | venue and home, stick [HW] [2 PC] | |
| G1 | Make the kit | Pi, phone [HW] [2 PC] | |
| G2 | Play from a phone | Pi, phone [HW] | |
| G3 | Another Wi-Fi name and password | Pi, phone [HW] | |
| G4 | The kit on the venue's Wi-Fi | Pi, phone [HW] | |
| G5 | Take the kit away | Pi [HW] | |
| G6 | The list of what was played, on the kit | Pi, laptop [HW] [2 PC] | |
| G7 | A hand-over on the beat, on the Pi | Pi, laptop [HW] [2 PC] | |
| H1 | Install | box, Windows PC [HW] [2 PC] | |
| H2 | Use it with the box | box, Windows PC [HW] [2 PC] | |
| H3 | The Stream Deck on Windows | box, Windows PC, deck [HW] [2 PC] | |
| H4 | Headphones and microphone on Windows | box, Windows PC, headphones, microphone [HW] [2 PC] | |
| H5 | Update and remove | box, Windows PC [HW] [2 PC] | |
| H6 | The box on Windows: install and play | Windows PC, loudspeakers [HW] | |
| H7 | The icon in the tray, and the setup | Windows PC, two outputs [HW] | |
| H8 | Let a phone reach the box on Windows | Windows PC, phone [HW] | |
| H9 | The box on Windows stops, crashes and starts again | Windows PC [HW] | |
| H10 | Update and remove the box on Windows | Windows PC [HW] | |
