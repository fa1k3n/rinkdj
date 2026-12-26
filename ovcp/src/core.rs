//! The core (handover step 2): lanes, what they hold and mixer levels. It takes a command, the time and its state, and
//! gives a reply, events and audio instructions. No network, disk or sound: media lengths come from an index that
//! an edge (the media scanner, or a test) fills in, and the time is a number of milliseconds handed in.
//!
//! The rules are the spec's, with the decisions of 2026-12-20:
//! - A lane is a layer; on a channel a higher layer covers a lower one. Starting a lane covers the playing lanes
//!   below it (suspended when the lane is set to resume, else ended `REPLACED`) and ends every lane above it.
//!   When nothing on the channel plays any more, the highest suspended lane resumes.
//! - A plain PLAY on a playing lane does nothing, whatever is cued.
//! - A lane holds a list of songs: the first is the cue, the others wait behind it in order (`LOADBG` adds,
//!   `LOADBG … AT n` inserts, `CLEAR lane n` removes, `MOVE lane from to` moves). When the cue starts, the next one becomes the cue.
//! - When a song ends for any reason but CLEAR, it goes to Played. `END` is sent when the song starts to fade out.
//! - STOP ends the lane's song and never starts the next, so the next press plays the next song.
//! - A lane set to AUTO starts its cue by itself when its song finishes: at the end with MIX 0, else crossfaded
//!   over the MIX. A song that is stopped, cleared or replaced does not.
//! - On an AUTO lane a song that fails (or a cue whose file is missing) is skipped: the next one starts with the
//!   lane's MIX. After one full round of failures in a row on a LOOP lane, the lane stops with song 1 cued and
//!   the screens are warned.
//! - With real sound ([`Core::audio_timing`]) a song's position and end come from the sound edge ([`Core::heard`],
//!   [`Core::ended`]): the samples it played, so a slow start or a file longer or shorter than its metadata counts.
//!   Without it (fake audio, the session files) songs play by the clock.
//! - A lane set to LOOP starts over once its last song has ended (any end but CLEAR) and nothing waits: Played
//!   goes back to waiting in the order it played, its first the cue. With AUTO it plays on into song 1.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use ovdj_names::{Message, msg};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::grid::{self, Apart, Grid, Meet};
use crate::line::{Addr, Command, How, LaneOp, MixerProp, OutputOp, PFL, Piece, Then, Topic, Transition, Uses};
use crate::venues::{self, There, Venues};

/// What the media index knows of a clip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipInfo {
    pub length: u64,
    pub title: Option<String>,
    pub artist: Option<String>,
    /// The cover's address (a streaming track's album art, #82); None when there is none.
    pub art: Option<String>,
    /// The kind of music, as the file's tag has it (#134).
    pub style: Option<String>,
    /// Beats a minute: the tag's, else measured ([`crate::tempo`]). None when neither gives one.
    pub tempo: Option<u32>,
    /// Where its beats are, once measured (#220); None also when it has none.
    pub beats: Option<Arc<Grid>>,
    /// The recording's code (ISRC), as the file's tag has it (#176).
    pub isrc: Option<String>,
    /// Who wrote it, as the file's tag has it (#232): a report to STIM asks for it.
    pub composer: Option<String>,
    /// Who released the recording, from the tag: a report to SAMI and IFPI is about recordings (#232).
    pub label: Option<String>,
    /// The file's own mark, from its content: the same under another name. None for a streaming track.
    pub mark: Option<String>,
    /// When it was first seen, seconds since 1970; 0 when that is not known.
    pub added: u64,
}

impl ClipInfo {
    /// The clip as `CINF`, `MEDIA LIST` and `STREAMING TRACKS` give it: what is not known is left out.
    pub fn json(&self, clip: &str) -> Value {
        let name = clip.rsplit(['/', ':']).next().unwrap_or(clip);
        let mut v = track_json(clip, Some(self.title.as_deref().unwrap_or(name)), self.artist.as_deref(), self.length, self.art.as_deref());
        if let Some(s) = &self.style {
            v["style"] = s.as_str().into();
        }
        if let Some(t) = self.tempo {
            v["tempo"] = t.into();
        }
        if let Some(i) = &self.isrc {
            v["isrc"] = i.as_str().into();
        }
        if let Some(c) = &self.composer {
            v["composer"] = c.as_str().into();
        }
        if let Some(l) = &self.label {
            v["label"] = l.as_str().into();
        }
        if self.added > 0 {
            v["added"] = self.added.into();
        }
        v
    }
}

/// A track as `CINF`, `STREAMING LINK` and `STREAMING TRACKS` give it: `art` left out when there is none (#82).
pub fn track_json(clip: &str, title: Option<&str>, artist: Option<&str>, length: u64, art: Option<&str>) -> Value {
    let mut v = json!({"clip": clip, "title": title, "artist": artist, "length": length});
    if let Some(a) = art {
        v["art"] = a.into();
    }
    v
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Running,
    Paused,
    /// Covered by a higher lane; `paused` says how it was when covered.
    Suspended {
        paused: bool,
    },
}

/// The song in a lane's foreground.
#[derive(Clone, Debug, PartialEq)]
pub struct Fg {
    pub clip: String,
    pub length: u64,
    /// Where it was cued from: its start point, kept in Played.
    pub start: u64,
    /// Where it plays from: `start`, or where `CALL … SEEK` put it. What plays from here on sets how long it can fade out.
    pub from: u64,
    /// The position at `since`.
    pub pos: u64,
    pub since: u64,
    /// How long it plays on from `since` while it fades out into a pause (a MIX as it is covered, or stopped with HOLD).
    pub out: u64,
    pub run: Run,
    /// Played with ALONGSIDE: it mixes with whatever sounds on the channel. It neither covers nor ends other
    /// lanes, and is neither covered nor ended when another lane starts.
    pub alongside: bool,
    /// Played with PREVIEW (#77): it leaves the lane as it was. It does not go to Played when it ends, and an AUTO
    /// lane does not go on after it.
    pub preview: bool,
    /// Played with ONCE (#402): it is no song of the lane, and does not go to Played.
    pub once: bool,
    /// The song's end point on the lane, when it stops before the file's end: `length` is then the end point.
    pub end: Option<u64>,
    /// The entry it was cued as; None when it was played by name.
    pub cue: Option<Cue>,
    /// Its `FADE` runs: it plays on, softer, until its end.
    pub fading: bool,
    /// STOP paused it (HOLD): it waits for the next press, and the lanes it covered are heard meanwhile. PAUSE keeps them
    /// silent.
    pub stopped: bool,
    /// The output went away while it was covered, and its voice with it: it is started again, not resumed.
    pub lost: bool,
    /// It came in on another song's beat (#220), at that song's tempo: up to here it does not play at its own.
    pub bent: u64,
    /// It came in with a crossfade so long (#419): what it covered comes back over as long, before its end.
    pub back: Option<u64>,
}

/// The song that a press goes over from, for a transition on the beat: where it is, its out point, and the first moment that the
/// other can come in, ms.
struct Going {
    lane: Addr,
    clip: String,
    at: u64,
    out: u64,
    earliest: u64,
}

impl Fg {
    /// Where it is. Paused or covered: where it goes on from, so that a screen shows one place, also while it fades out.
    pub fn position(&self, now: u64) -> u64 {
        match self.run {
            Run::Running => self.heard(now),
            _ => (self.pos + self.out).min(self.length),
        }
    }
    /// Where its voice is.
    pub fn heard(&self, now: u64) -> u64 {
        let on = now.saturating_sub(self.since);
        (self.pos + if self.run == Run::Running { on } else { on.min(self.out) }).min(self.length)
    }
    /// It comes in on the beat in so many ms: told of, and not begun.
    pub fn waits(&self, now: u64) -> u64 {
        if self.run == Run::Running { self.since.saturating_sub(now) } else { 0 }
    }
    /// Fix the position at `now`, before the state changes.
    fn settle(&mut self, now: u64) {
        let on = if self.run == Run::Running { self.out } else { now.saturating_sub(self.since) };
        (self.pos, self.out, self.since) = (self.heard(now), self.out.saturating_sub(on), now);
        // What comes next (a pause, a resume, a seek) sets the level anew.
        self.fading = false;
    }
    /// What lets it sound again after a pause.
    fn sound_again(&mut self, lane: Addr, fade_in: u64) -> Audio {
        if std::mem::take(&mut self.lost) {
            Audio::Start { lane, clip: self.clip.clone(), from: self.pos, fade_in }
        } else {
            Audio::Resume { lane, fade_in }
        }
    }
    /// The entry's own `FADE`, at most the part that plays.
    fn fade_out(&self) -> Option<u64> {
        let f = self.cue.as_ref()?.piece.fade?;
        Some(f.min(self.length.saturating_sub(self.from)))
    }
    fn heard_lately(&self, now: u64) -> bool {
        now.saturating_sub(self.since) < HEARD_STALE
    }
    /// The entry's own part of the song (`LENGTH`), which the lane's start and end points do not change.
    fn own(&self) -> bool {
        self.cue.as_ref().is_some_and(|c| c.piece.length.is_some())
    }
    /// What it is in Played: where it was cued from, not where it stopped.
    pub fn played(&self) -> Cue {
        let was = self.cue.clone().unwrap_or(Cue { clip: String::new(), seek: 0, mix: None, piece: Piece::default(), place: None });
        // A clip's name may have changed since, and SEEK moves a song's start point, but not an entry's own part.
        Cue { clip: self.clip.clone(), seek: if self.own() { was.seek } else { self.start }, ..was }
    }
    fn sounding(&self) -> bool {
        matches!(self.run, Run::Running | Run::Paused)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub clip: String,
    pub seek: u64,
    pub mix: Option<u64>,
    pub piece: Piece,
    /// Its place in the lane's plan, when the lane plays in another order (SHUFFLE, or another song chosen while one
    /// plays); None: the lane plays in the order of its plan.
    pub place: Option<u32>,
}

impl Cue {
    /// What the entry has of its own, on its JSON; nothing for a song without, so that its JSON stays as it was.
    fn piece_json(&self, v: &mut Value) {
        if let Some(l) = self.piece.length {
            v["seek"] = self.seek.into();
            v["end"] = (self.seek + l).into();
        }
        if self.piece.auto {
            v["auto"] = true.into();
            v["mix"] = self.mix.unwrap_or(0).into();
        }
        if let Some(d) = self.piece.delay {
            v["delay"] = d.into();
        }
        if let Some(f) = self.piece.fade {
            v["fade"] = f.into();
        }
        if let Some((before, after)) = self.piece.past {
            v["past"] = json!([before, after]);
        }
        if let Some(p) = self.place {
            v["place"] = p.into();
        }
    }
}

/// What the sound edge is told ahead (#98): the song that follows by itself, to start at the exact sample.
#[derive(Clone, Debug, PartialEq)]
pub struct Ahead {
    pub clip: String,
    pub from: u64,
    /// Where the song that plays ends, in it; None: where its file does.
    pub at: Option<u64>,
    /// The crossfade, over the last ms of the song that plays; 0 is a cut.
    pub fade: u64,
}

/// How long before its start the next song is told ahead, ms: time to open the file.
pub const AHEAD: u64 = 3_000;
/// The clock takes over when the edge has not said of the switch this long after it should have been.
const LATE: u64 = 200;
/// A hand-over on the beat (#220) is given to the edge this long before, ms: time to open the file and make its first sound.
const LEAD: u64 = 400;
/// How long before a song goes over the automation is asked what to, ms (#335).
const ASK: u64 = 10_000;
/// The soonest that it can still be, ms; and after a press, where it was not to be seen coming.
const SOON: u64 = 150;
const PRESSED: u64 = 250;
/// What a song whose length is not known yet counts as in its lane's time (#135), ms.
const LENGTH_GUESS: u64 = 180_000;

/// The pause before an AUTO entry with a DELAY.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Due {
    /// When the cue starts; None: another lane covers this one, and the cue starts when that is over.
    pub at: Option<u64>,
    pub alongside: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub name: String,
    /// Suspended, rather than ended, when a higher lane covers it.
    pub resume: bool,
    pub volume: f64,
    pub fg: Option<Fg>,
    /// In the pause before the cue, which has a DELAY.
    pub due: Option<Due>,
    /// What the sound edge was told of the song that follows; for the song that plays now.
    pub ahead: Option<Ahead>,
    /// The edge cannot do it ahead: the next song starts by the clock, as one on Spotify does.
    pub no_ahead: bool,
    /// The cue: entry 1 of the lane's list. Empty only when nothing waits.
    pub bg: Option<Cue>,
    /// The songs waiting behind the cue, in order: entries 2, 3, …
    pub waiting: VecDeque<Cue>,
    /// Played, newest first.
    pub played: Vec<Cue>,
    /// The rest of the mix being previewed (`PREVIEW PLAN n`): what follows by itself, apart from the list.
    pub trial: VecDeque<Cue>,
    /// Back to back: the cue starts by itself when the song finishes.
    pub auto: bool,
    /// With AUTO, the crossfade into the next song in ms; 0 is gapless.
    pub mix: u64,
    /// LOOP: after the last song, Played goes back to waiting and the lane starts over.
    pub looping: bool,
    /// SHUFFLE: what waits is in a random order, a new one each time the lane starts over.
    pub shuffle: bool,
    /// STOP pauses its song, and the next press goes on from there.
    pub hold: bool,
    /// The shape of its fades (#91): a press, a stop and what follows by itself.
    pub shape: Shape,
    /// The lane that takes over when its song is at its out point (#220), before its own AUTO and LOOP.
    pub then: Option<Then>,
    /// The automation was asked what comes when this song ends (#335): then it is `armed` and not `then`, also when that is None.
    asked: bool,
    armed: Option<Then>,
    /// The lanes a press of it starts too, all at once.
    pub with: Vec<Addr>,
    /// Songs that failed in a row since the last one that played (AUTO skips them; a full round stops it).
    pub fails: usize,
    /// Each song's start point on this lane (the last one used), in ms; a song not here starts at 0.
    pub starts: BTreeMap<String, u64>,
    /// Each song's end point on this lane (#77), in ms: where it stops; a song not here plays to its end.
    pub ends: BTreeMap<String, u64>,
    /// With `THEN … BEAT`: whether the two songs will meet on the beat (`ON`), or why not (`TEMPO`, `NO BEATS`, `SPOTIFY`): then
    /// it is a crossfade. None: one of the songs is not known yet.
    pub matched: Option<&'static str>,
    /// `#rrggbb`, the same on every screen (#49); None: the screen picks one.
    pub color: Option<String>,
    /// A built-in icon's name or SVG path data (never markup, see [`crate::gametype::icon`]); None: the screen picks.
    pub icon: Option<String>,
}

impl Lane {
    pub fn new(name: &str, resume: bool) -> Lane {
        Lane {
            name: name.into(),
            resume,
            volume: 1.0,
            fg: None,
            due: None,
            ahead: None,
            no_ahead: false,
            bg: None,
            waiting: VecDeque::new(),
            played: Vec::new(),
            trial: VecDeque::new(),
            auto: false,
            mix: 0,
            looping: false,
            shuffle: false,
            hold: false,
            shape: Shape::Smooth,
            then: None,
            asked: false,
            armed: None,
            with: Vec::new(),
            matched: None,
            fails: 0,
            starts: BTreeMap::new(),
            ends: BTreeMap::new(),
            color: None,
            icon: None,
        }
    }

    /// The look's keys for a lane's JSON: `color` and `icon` when set (left out otherwise, as
    /// `missing` is).
    pub fn look_json(&self, v: &mut Value) {
        if let Some(c) = &self.color {
            v["color"] = c.clone().into();
        }
        if let Some(i) = &self.icon {
            v["icon"] = i.clone().into();
        }
        if self.shuffle {
            v["shuffle"] = true.into();
        }
        if self.hold {
            v["hold"] = true.into();
        }
        if self.shape != Shape::Smooth {
            v["shape"] = self.shape.name().to_lowercase().into();
        }
        if let Some(t) = &self.then {
            v["then"] = t.json();
        }
        if let Some(m) = self.matched {
            v["match"] = m.into();
        }
        if !self.with.is_empty() {
            v["with"] = self.with.iter().map(Addr::to_string).collect::<Vec<_>>().into();
        }
    }

    /// The shape of the fade into what follows by itself: the lane's own, and smooth within a mix, where the song says how.
    fn next_shape(&self) -> Shape {
        let first = if self.trying() { self.trial.front() } else { self.bg.as_ref() };
        if first.is_some_and(|c| c.piece.auto) { Shape::Smooth } else { self.shape }
    }

    fn set_look(&mut self, look: &crate::line::LaneLook) {
        if let Some(c) = &look.color {
            self.color = c.clone();
        }
        if let Some(i) = &look.icon {
            self.icon = i.clone();
        }
        if let Some(s) = look.shuffle {
            self.shuffle = s;
        }
        if let Some(h) = look.hold {
            self.hold = h;
        }
        if let Some(s) = look.shape {
            self.shape = s;
        }
        if let Some(t) = look.then {
            self.then = t;
        }
        if let Some(w) = &look.with {
            self.with = w.clone();
        }
    }

    /// Every song of the lane as it plays them: Played (the oldest first), the one playing, the cue, what waits.
    pub(crate) fn cues(&mut self) -> Vec<&mut Cue> {
        let now = self.fg.as_mut().filter(|f| !f.preview).and_then(|f| f.cue.as_mut());
        self.played.iter_mut().rev().chain(now).chain(&mut self.bg).chain(&mut self.waiting).collect()
    }

    /// Gives every song its place in the plan: as they play when none has one; else a new one comes after the song before it.
    fn mark_places(&mut self) {
        let mut cues = self.cues();
        if cues.iter().all(|c| c.place.is_none()) {
            for (i, c) in cues.iter_mut().enumerate() {
                c.place = Some(i as u32);
            }
            return;
        }
        while let Some(i) = cues.iter().position(|c| c.place.is_none()) {
            let p = if i > 0 { cues[i - 1].place.expect("placed") + 1 } else { 0 };
            for c in cues.iter_mut().filter(|c| c.place.is_some_and(|q| q >= p)) {
                c.place = c.place.map(|q| q + 1);
            }
            cues[i].place = Some(p);
        }
    }

    /// Places are kept only while the lane plays in another order than its plan's.
    fn tidy(&mut self) {
        let shuffle = self.shuffle;
        let mut cues = self.cues();
        if cues.iter().any(|c| c.place.is_some()) && !shuffle && cues.windows(2).all(|w| w[0].place < w[1].place && w[0].place.is_some()) {
            cues.iter_mut().for_each(|c| c.place = None);
        }
    }

    /// Its song plays: not paused, not covered.
    fn runs(&self) -> bool {
        self.fg.as_ref().is_some_and(|f| f.run == Run::Running)
    }

    /// How many entries are the rest of the mix that plays: they come first, whatever is chosen.
    fn rest(&self) -> usize {
        if self.fg.as_ref().is_some_and(|f| !f.preview) || self.due.is_some() {
            self.bg.iter().chain(&self.waiting).take_while(|c| c.piece.auto).count()
        } else {
            0
        }
    }

    /// How many songs the lane's list holds: the cue and the waiting ones.
    pub fn entries(&self) -> usize {
        self.bg.iter().count() + self.waiting.len()
    }

    /// AUTO plays this lane's next song when one ends: not on a lane that goes over to another then (#220).
    fn goes_on(&self) -> bool {
        self.auto && self.handing().is_none()
    }

    /// What takes over when its song ends: what the automation said for this song, else what is set.
    fn handing(&self) -> Option<Then> {
        if self.asked { self.armed } else { self.then }
    }

    /// A preview plays, or is in the pause between two of its songs: the list has no part in what comes next.
    fn trying(&self) -> bool {
        self.fg.as_ref().map_or(!self.trial.is_empty(), |f| f.preview)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    /// The PFL bus alone: how much of the arena is in the headphones (`MIXER PFL BLEND`), 0 to 1.
    pub blend: f64,
    /// What the screens call it (`[[channel]] name`): the heading over its lanes, which take turns (#264).
    pub name: Option<String>,
    pub master: f64,
    /// Silent (`MIXER ch MUTE`, #322), whatever its level and its outputs.
    pub muted: bool,
    pub duck: f64,
    /// How the channel's levels map to gain.
    pub curve: Curve,
    /// How loud its songs should be, LUFS; None: as they are.
    pub loudness: Option<f64>,
    pub lanes: BTreeMap<u32, Lane>,
    /// The sound outputs (`[[channel]] outputs` in `default.toml`, numbered from 1) and how each is, as the
    /// audio edge last said; none until the setup or an edge says.
    pub outputs: Vec<OutputState>,
}

/// A mute comes and goes over this long, ms: no click.
const MUTE_MS: u64 = 30;

/// The points between which a song's level moves (#133): where in the song, ms, and dB on top of its `GAIN`; in order.
pub type Anchors = Vec<(u64, f64)>;

/// At most this many a song, this far up or down.
pub const ANCHORS: usize = 32;
pub const ANCHOR_DB: f64 = 30.0;

/// Points as they are kept: in order, to a tenth of a dB; None when they are none, too many, out of range, or two at one place.
pub fn anchors(mut all: Anchors) -> Option<Anchors> {
    all.sort_by_key(|(ms, _)| *ms);
    all.iter_mut().for_each(|(_, db)| *db = (*db * 10.0).round() / 10.0 + 0.0);
    let good = (1..=ANCHORS).contains(&all.len()) && all.iter().all(|(_, db)| db.abs() <= ANCHOR_DB) && all.windows(2).all(|w| w[0].0 < w[1].0);
    good.then_some(all)
}

/// The dB at `ms`: a straight line between two points, and as the first before it and the last after it.
pub fn anchored(all: &[(u64, f64)], ms: u64) -> f64 {
    let after = all.partition_point(|(at, _)| *at <= ms);
    match (after.checked_sub(1).map(|i| all[i]), all.get(after)) {
        (Some((a, x)), Some((b, y))) => x + (y - x) * (ms - a) as f64 / (b - a) as f64,
        (Some((_, x)), None) => x,
        (None, Some((_, y))) => *y,
        (None, None) => 0.0,
    }
}

/// The shape of a fade (#91): what its level, which moves evenly from 0 to 1, is as a gain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    /// Equal power, a quarter of a sine: two songs crossfading are as loud halfway as before and after.
    #[default]
    Smooth,
    /// The gain is the level: a crossfade dips by 3 dB in the middle.
    Linear,
    /// The next song is at full level at once, while the last one fades out (smoothly).
    Cut,
}

impl Shape {
    pub fn parse(w: &str) -> Option<Shape> {
        match w.to_ascii_uppercase().as_str() {
            "SMOOTH" => Some(Shape::Smooth),
            "LINEAR" => Some(Shape::Linear),
            "CUT" => Some(Shape::Cut),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Shape::Smooth => "SMOOTH",
            Shape::Linear => "LINEAR",
            Shape::Cut => "CUT",
        }
    }
    pub fn gain(self, level: f64) -> f64 {
        let l = level.clamp(0.0, 1.0);
        if self == Shape::Linear { l } else { (l * std::f64::consts::FRAC_PI_2).sin() }
    }
    /// The level that has this gain.
    pub fn level(self, gain: f64) -> f64 {
        let g = gain.clamp(0.0, 1.0);
        if self == Shape::Linear { g } else { g.asin() / std::f64::consts::FRAC_PI_2 }
    }
}

/// How a channel's levels (lane volume, duck, master volume and fades, 0 to 2) map to gain. Each level is
/// mapped on its own and the gains multiply; a fade moves its level evenly and maps every step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Curve {
    /// The gain is the level.
    Linear,
    /// The gain is the level squared: 0.5 is a quarter (-12 dB), 2.0 is 4× (+12 dB).
    #[default]
    Square,
    /// Even in dB: 1.0 is 0 dB and each 0.1 below is 6 dB less, down to -60 dB just above 0.0; 0.0 is silence.
    /// Above 1.0 it is as SQUARE (2.0 is +12 dB), so no level can go further up than with SQUARE.
    Log,
}

impl Curve {
    pub fn parse(w: &str) -> Option<Curve> {
        match w.to_ascii_uppercase().as_str() {
            "LINEAR" => Some(Curve::Linear),
            "SQUARE" => Some(Curve::Square),
            "LOG" => Some(Curve::Log),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Curve::Linear => "LINEAR",
            Curve::Square => "SQUARE",
            Curve::Log => "LOG",
        }
    }
    /// The gain for a level.
    pub fn gain(self, level: f64) -> f64 {
        let l = level.max(0.0);
        match self {
            Curve::Linear => l,
            Curve::Square => l * l,
            Curve::Log if l == 0.0 => 0.0,
            Curve::Log if l <= 1.0 => 10f64.powf(60.0 * (l - 1.0) / 20.0),
            Curve::Log => l * l,
        }
    }
    /// The level that has this gain.
    fn level(self, gain: f64) -> f64 {
        match self {
            Curve::Linear => gain,
            Curve::Log if gain <= 0.0 => 0.0,
            Curve::Log if gain <= 1.0 => (1.0 + gain.log10() * 20.0 / 60.0).max(0.0),
            Curve::Square | Curve::Log => gain.max(0.0).sqrt(),
        }
    }
}

/// One of the channel's sound outputs: `ok`, `missing` (no device yet), `lost` (gone while running) or `off` (no
/// sound on purpose), and what went wrong last, in words for the operator. A muted output gets silence but stays
/// open; only a command mutes or unmutes it, never the server by itself.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputState {
    /// What people see: the device's description once the edge found it, else the name in `default.toml`.
    pub name: String,
    pub muted: bool,
    pub state: String,
    pub error: Option<Message>,
    /// It is the desks that listen over the network (`{ network = "desks" }`).
    pub network: bool,
    /// How many gaps its sound had since the start (#279).
    pub dropouts: u32,
}

impl OutputState {
    pub fn new(name: &str, muted: bool) -> OutputState {
        OutputState { name: name.into(), muted, state: "missing".into(), error: None, network: false, dropouts: 0 }
    }
}

/// A change for the screens: `101 NAME` and a line of JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub name: &'static str,
    pub topic: Topic,
    pub body: Map<String, Value>,
}

/// What the audio engine should do. The core decides; an edge plays.
#[derive(Clone, Debug, PartialEq)]
pub enum Audio {
    /// The points a song's level moves between (#133), on top of its `GAIN`; none: it does not.
    Levels {
        clip: String,
        points: Anchors,
    },
    /// The shape of the fades told after this one, in the same breath (#91). SMOOTH again after them.
    Shape(Shape),
    /// What the lane plays is in the headphones as well, before its fader (#215), or no longer.
    Pfl {
        lane: Addr,
        on: bool,
    },
    /// The song that follows the one playing in the lane, for the exact moment; None: nothing does after all.
    Next {
        lane: Addr,
        next: Option<Ahead>,
    },
    Start {
        lane: Addr,
        clip: String,
        from: u64,
        fade_in: u64,
    },
    /// Get this Spotify song going without anyone hearing it (#418): the sound edge says when it sounds, and what plays plays on
    /// until then. None: not after all.
    Ready {
        lane: Addr,
        song: Option<(String, u64)>,
    },
    /// A lane goes over into another beat on beat (#220): `lane` starts `clip` as `meet` says, by the sound of the song in lane
    /// `after`, which ends with the crossfade. `wait`: how long until then, ms, by the clock.
    Match {
        lane: Addr,
        clip: String,
        after: Addr,
        wait: u64,
        meet: Meet,
    },
    Stop {
        lane: Addr,
        fade: u64,
    },
    /// Nothing plays in the arena any more, by a STOP: what still fades out is silent within `fade` (#280).
    Hush {
        fade: u64,
    },
    Pause {
        lane: Addr,
        fade: u64,
    },
    /// The song's own `FADE` begins: down to silence over `fade` ms, then as [`Audio::Pause`]. A fade in that is not over goes on in
    /// it (#380): the song comes up, and goes down.
    FadeOut {
        lane: Addr,
        fade: u64,
    },
    Resume {
        lane: Addr,
        fade_in: u64,
    },
    /// The speaker's voice goes to this channel (#158); None: nobody talks.
    Talk {
        channel: Option<u32>,
    },
    Level {
        target: Addr,
        prop: MixerProp,
        level: f64,
        ms: u64,
    },
    /// Hold a Spotify track ready at `from`, so that its `Start` begins in ms: the one hot Spotify cue. Only one
    /// Spotify track can sound at a time, so the edge loads it when no Spotify track sounds.
    Cue {
        lane: Addr,
        clip: String,
        from: u64,
    },
    /// How the channel's levels map to gain from now.
    Curve {
        channel: u32,
        curve: Curve,
    },
    /// A song's own level, dB (#92), wherever it plays; None: 0 dB.
    Gain {
        clip: String,
        db: Option<f64>,
    },
    /// A file has another name now: the song that plays and its level go by that one.
    Rename {
        clip: String,
        to: String,
    },
    /// How loud the channel's songs should be, LUFS, from the next one that starts; None: as they are.
    Loudness {
        channel: u32,
        target: Option<f64>,
    },
    /// Silence on one output of the channel (counted from 1), or sound again, from where the channel's mix is.
    Mute {
        channel: u32,
        output: usize,
        muted: bool,
    },
    /// A soft chime in the headphones (#414).
    Chime,
    /// A test tone on the channel's unmuted outputs, or on output `output` alone (muted or not).
    Test {
        channel: u32,
        output: Option<usize>,
    },
}

/// The answer to a command, before the hub adds the code and the command's name.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// 202
    Ok,
    /// 201 and one line
    One(String),
    /// 200, lines and an empty line
    List(Vec<String>),
}

#[derive(Debug, Default, PartialEq)]
pub struct Fx {
    pub events: Vec<Event>,
    pub audio: Vec<Audio>,
    /// Things the operator should know, in plain words: the hub sends them as `WARNING`.
    pub warnings: Vec<Message>,
}

impl Fx {
    /// The fades told from `from` on have this shape.
    fn shaped(&mut self, from: usize, shape: Shape) {
        if shape != Shape::Smooth && self.audio.len() > from {
            self.audio.insert(from, Audio::Shape(shape));
            self.audio.push(Audio::Shape(Shape::Smooth));
        }
    }

    /// And what comes of something else.
    fn and(&mut self, more: Fx) {
        self.events.extend(more.events);
        self.audio.extend(more.audio);
        self.warnings.extend(more.warnings);
    }

    pub(crate) fn ev(&mut self, name: &'static str, body: Value) {
        let Value::Object(body) = body else { unreachable!("events are objects") };
        self.events.push(Event { name, topic: Topic::State, body });
    }
}

/// What the media scanner saw change in the folder since it last looked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaChange {
    /// Clips new to the index (new files, files back again, and the new names of renamed files), and clips
    /// whose file changed.
    pub added: Vec<(String, ClipInfo)>,
    /// Clips whose file is gone: now missing.
    pub removed: Vec<String>,
    /// Old name → new name: the same content under another path. The old name leaves the index.
    pub renamed: Vec<(String, String)>,
}

impl MediaChange {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.renamed.is_empty()
    }
}

/// How long a covered or resumed song fades when no MIX is given.
pub const FADE: u64 = 800;

/// The crossfade of a lane made AUTO ON without a MIX.
pub const AUTO_MIX: u64 = 2000;

/// How long a song fades out before its end point (#77), so it does not stop with a click; when an
/// AUTO lane goes on to its next song, the lane's MIX counts instead. At most half of what plays.
pub const END_FADE: u64 = 1000;

/// Someone talks to the arena.
#[derive(Clone, Debug, PartialEq)]
pub struct Talk {
    /// The desk, by its name.
    pub who: String,
    pub channel: u32,
    /// The channels whose music went down for it: from which level, and to which.
    ducked: Vec<(u32, f64, f64)>,
}

/// How long a Spotify song may take to sound before it is given up (#418), ms.
pub const NO_START: u64 = 5_000;

/// A press that waits for its Spotify song to sound (#418).
#[derive(Clone, Debug, PartialEq)]
pub struct Coming {
    cmd: Command,
    lane: Addr,
    clip: String,
    until: u64,
}

#[derive(Clone)]
pub struct Core {
    pub channels: BTreeMap<u32, Channel>,
    /// The master over all channels of the arena (`MIXER MASTER VOLUME`, #322), 0 to 1; the headphones have their own.
    pub main: f64,
    /// Who talks to the arena now (#158).
    pub talk: Option<Talk>,
    /// Each song's own level, dB (`GAIN`, #92); a song not here is at 0 dB.
    pub gains: BTreeMap<String, f64>,
    /// Whose song it is (`SPONSOR`, #403): what is played of it is in the sponsor's report.
    pub sponsors: BTreeMap<String, String>,
    /// The points between which its level moves (#133), on top of that.
    pub levels: BTreeMap<String, Anchors>,
    pub media: BTreeMap<String, ClipInfo>,
    /// The Spotify track a file is, confirmed by the DJ on this computer (#176): the file's mark → `spotify:track:…`.
    pub matches: BTreeMap<String, String>,
    /// The marks of those whose track is of another length than the file, by more than [`crate::gametype::AGREE`]; or of one not
    /// known (#179).
    pub other: BTreeSet<String>,
    /// The songs of a plan made at home whose points are to be checked here, and its Spotify songs, which no file here covers.
    pub check: BTreeSet<String>,
    pub uncovered: BTreeSet<String>,
    /// The sport that the game type loaded names (#441), for the picture behind a screen's game page.
    pub sport: Option<String>,
    /// How the next press goes over from what plays (#419): `CUT` at every start.
    pub transition: Transition,
    /// With `BEAT` armed: the lanes whose press would meet what plays on the beat, as last told, and when that was looked at.
    meets: Vec<Addr>,
    looked: u64,
    /// The venues' lists (#178), their songs as clips, and what the venue planned for has.
    pub venues: Venues,
    pub remotes: BTreeMap<String, ClipInfo>,
    pub there: Option<There>,
    /// How many of the media folder's files have their loudness measured, and of how many; None: nothing measures.
    pub measured: Option<(usize, usize)>,
    /// The media folder is being read for the first time since the start: so many files, and of how many (0: not known yet).
    /// Until it is, a song that is not in the index is not called missing.
    pub reading: Option<(usize, usize)>,
    /// Clips whose file went away. Lanes keep them, reported missing, until the file comes back or turns up
    /// under another name.
    pub missing: BTreeSet<String>,
    /// What renamed files were called before, and what they are called now (#383): a session or a game type saved before has
    /// the old name.
    pub renamed: BTreeMap<String, String>,
    /// Until when a song that ended is heard, the last of them.
    fading: u64,
    /// The one Spotify cue held ready (only one Spotify track can sound at a time).
    pub(crate) hot: Option<Addr>,
    /// SHUFFLE's random numbers (xorshift), stirred with the time of each shuffle.
    rng: u64,
    /// Positions and ends come from the sound edge rather than the clock (`--sound`).
    pub audio_timing: bool,
    /// Which Spotify songs are waited for (#418): those of a player that says when a song sounds. None: they start as files do.
    pub slow: Option<fn(&str) -> bool>,
    /// The press that waits for its song, if any: nothing of it has happened yet.
    pub coming: Option<Coming>,
    /// The server runs without `--sound`: its outputs are all `off`, and that is no reason to refuse the headphones.
    pub no_sound: bool,
    /// Each song's own in and out points (`POINTS`, #122), by clip: what it has when it is added to a lane.
    pub points: BTreeMap<String, Points>,
    /// The lanes that are in the headphones as well (`MIXER ch-layer PFL ON`). Not kept: after a restart none is.
    pub pfl: BTreeSet<Addr>,
    /// The channels that are, with every lane they have or get (`MIXER ch PFL ON`, #322). Not kept either.
    pub pfl_channels: BTreeSet<u32>,
    /// The lanes the sound edge has in the headphones, for the one reason or the other.
    pub in_ear: BTreeSet<Addr>,
}

/// A song's own in and out points, in ms (#122); None: from its start, to its end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Points {
    #[serde(rename = "in", default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u64>,
    #[serde(rename = "out", default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
}

impl Points {
    fn json(&self) -> Value {
        json!({"in": self.start, "out": self.end})
    }
}

/// With [`Core::audio_timing`], a playing song the sound edge has said nothing of for this long goes by the
/// clock again (no output, or the edge is stuck), so it still ends.
pub const HEARD_STALE: u64 = 2_000;

pub fn is_spotify(clip: &str) -> bool {
    clip.starts_with("spotify:")
}

/// Is it heard through Spotify's player here: a Spotify track, or a venue's song ([`crate::venues`])? One at a time then.
pub fn streams(clip: &str) -> bool {
    is_spotify(clip) || venues::mark_of(clip).is_some()
}

impl Default for Core {
    fn default() -> Self {
        Core::new()
    }
}

impl Core {
    /// Lane names: 1 to 60 characters, not only what cannot be seen.
    fn lane_name(name: &str) -> Result<String, u16> {
        crate::line::name_ok(name).ok_or(403)
    }

    /// The start point for `clip` on lane `a`: `seek` when given (and it becomes the lane's start point for the
    /// song), else the last one used there. Checked against the song's length. A SEEK sends no `START`: the
    /// command's own event (`seek` in LOADBG and WAITING, `position` in PLAY) says it.
    fn seek_for(&mut self, a: Addr, clip: &str, seek: Option<u64>, length: u64) -> Result<u64, u16> {
        let lane = self.lane(a)?;
        let ms = seek.unwrap_or_else(|| lane.starts.get(clip).copied().unwrap_or(0));
        let length = lane.ends.get(clip).map_or(length, |e| length.min(*e));
        if ms >= length.max(1) {
            return Err(403);
        }
        if seek.is_some() {
            self.set_start(a, clip, ms, &mut Fx::default());
        }
        Ok(ms)
    }

    /// A song's start point on a lane; `START` when it changed.
    fn set_start(&mut self, a: Addr, clip: &str, ms: u64, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        let was = lane.starts.get(clip).copied().unwrap_or(0);
        if ms == 0 {
            lane.starts.remove(clip);
        } else {
            lane.starts.insert(clip.to_string(), ms);
        }
        if was != ms {
            fx.ev("START", json!({"layer": a.to_string(), "clip": clip, "seek": ms}));
        }
    }

    /// No channels and no lanes: nothing is built in (#47). The venue's channels come from `default.toml`
    /// ([`Core::with_channels`]); the lanes from the saved state, or from a game type a screen loads.
    pub fn new() -> Core {
        Core {
            measured: None,
            reading: None,
            gains: BTreeMap::new(),
            sponsors: BTreeMap::new(),
            levels: BTreeMap::new(),
            channels: BTreeMap::new(),
            media: BTreeMap::new(),
            matches: BTreeMap::new(),
            other: BTreeSet::new(),
            check: BTreeSet::new(),
            uncovered: BTreeSet::new(),
            sport: None,
            transition: Transition::Cut,
            meets: Vec::new(),
            looked: 0,
            venues: Venues::default(),
            remotes: BTreeMap::new(),
            there: None,
            missing: BTreeSet::new(),
            renamed: BTreeMap::new(),
            hot: None,
            fading: 0,
            talk: None,
            rng: 0x2545_f491_4f6c_dd1d,
            audio_timing: false,
            slow: None,
            coming: None,
            no_sound: false,
            points: BTreeMap::new(),
            main: 1.0,
            pfl: BTreeSet::new(),
            pfl_channels: BTreeSet::new(),
            in_ear: BTreeSet::new(),
        }
    }

    /// Shuffles in another order from now on; without it the order is the same each time, as the tests want it.
    pub fn seed(&mut self, n: u64) {
        self.rng = n | 1;
    }

    /// The venue's channels, each at full level with no lanes. Channels have no priority between them.
    pub fn with_channels(ids: impl IntoIterator<Item = u32>) -> Core {
        let mut c = Core::new();
        for id in ids {
            c.channels.insert(
                id,
                Channel {
                    blend: 0.0,
                    name: None,
                    master: 1.0,
                    muted: false,
                    duck: 1.0,
                    curve: Curve::default(),
                    loudness: None,
                    lanes: BTreeMap::new(),
                    outputs: Vec::new(),
                },
            );
        }
        c
    }

    /// The venue has headphones (`[pfl]`): a bus with a player of its own (#215). It is no part of a game type or a session, and
    /// the state has it under `pfl`, so that what a screen does to every channel leaves it alone. `blend`: at the first start.
    pub fn add_pfl(&mut self, blend: f64) {
        self.channels.extend(Core::with_channels([PFL]).channels);
        let ch = self.channels.get_mut(&PFL).expect("just added");
        ch.blend = blend;
        ch.lanes = BTreeMap::from([(1, Lane::new("Headphones", false))]);
    }

    /// The headphones' player, when the venue has headphones.
    pub fn player(&self) -> Option<Addr> {
        self.channels.contains_key(&PFL).then_some(Addr::PLAYER)
    }

    /// Why nobody hears the headphones now, in words for the operator; None: they are heard. Without `--sound` there is no
    /// output to be found, and they count as heard until one is said to be gone.
    pub fn pfl_silent(&self) -> Option<Message> {
        let Some(ch) = self.channels.get(&PFL) else { return Some(msg!("pfl.none")) };
        if ch.outputs.is_empty() && !self.audio_timing {
            return None;
        }
        if ch.outputs.iter().all(|o| o.muted) {
            return Some(msg!("pfl.muted"));
        }
        let heard = |o: &OutputState| !o.muted && (o.state == "ok" || self.no_sound || !self.audio_timing && o.state == "missing");
        if ch.outputs.iter().any(heard) {
            None
        } else if ch.outputs.iter().any(|o| o.state == "off") {
            Some(msg!("pfl.no_output_no_desk"))
        } else {
            Some(msg!("pfl.no_output"))
        }
    }

    /// A lane or a whole channel is in the headphones, or no longer (`MIXER ch-layer PFL`, `MIXER ch PFL`).
    fn set_pfl(&mut self, a: Addr, on: bool, fx: &mut Fx) {
        let changed = match (a.layer, on) {
            (Some(_), true) => self.pfl.insert(a),
            (Some(_), false) => self.pfl.remove(&a),
            (None, true) => self.pfl_channels.insert(a.channel),
            (None, false) => self.pfl_channels.remove(&a.channel),
        };
        if changed {
            let mut ev = json!({"channel": a.channel, "property": "PFL", "on": on});
            if a.layer.is_some() {
                ev["layer"] = a.to_string().into();
            }
            fx.ev("MIXER", ev);
        }
        fx.audio.extend(self.tell_ear());
    }

    /// What the sound edge is to change for the lanes there are now to be in the headphones: by themselves, or with their channel.
    fn tell_ear(&mut self) -> Vec<Audio> {
        let lanes = self.arena().flat_map(|(c, ch)| ch.lanes.keys().map(|n| Addr { channel: *c, layer: Some(*n) }));
        let now: BTreeSet<Addr> = lanes.filter(|a| self.pfl.contains(a) || self.pfl_channels.contains(&a.channel)).collect();
        let was = std::mem::replace(&mut self.in_ear, now.clone());
        let off = was.difference(&now).map(|a| Audio::Pfl { lane: *a, on: false });
        off.chain(now.difference(&was).map(|a| Audio::Pfl { lane: *a, on: true })).collect()
    }

    /// Lanes that are gone (another session or game type) take their PFL with them, and new ones have their channel's. The
    /// screens read the whole state then.
    pub fn trim_pfl(&mut self) -> Vec<Audio> {
        let gone: Vec<Addr> = self
            .pfl
            .iter()
            .copied()
            .filter(|a| a.layer.is_none_or(|l| self.channels.get(&a.channel).is_none_or(|c| !c.lanes.contains_key(&l))))
            .collect();
        self.pfl.retain(|a| !gone.contains(a));
        self.tell_ear()
    }

    /// Silence in the headphones: the player's song and what would have followed it, and the PFL of every lane and channel.
    fn clear_pfl(&mut self, reason: &str, now: u64, fx: &mut Fx) {
        self.clear_player(reason, now, fx);
        let channels = self.pfl_channels.iter().map(|c| Addr { channel: *c, layer: None });
        for a in self.pfl.iter().copied().chain(channels).collect::<Vec<_>>() {
            self.set_pfl(a, false, fx);
        }
    }

    /// Nobody hears the headphones any more: what was in them ends, and it is said.
    fn pfl_lost(&mut self, now: u64) -> Fx {
        let on = !self.pfl.is_empty()
            || !self.pfl_channels.is_empty()
            || self.player().is_some_and(|h| self.lane(h).is_ok_and(|l| l.fg.is_some() || l.due.is_some() || l.entries() > 0));
        let Some(why) = self.pfl_silent().filter(|_| on) else { return Fx::default() };
        self.settled(now, |c| {
            let mut fx = Fx::default();
            c.clear_pfl("STOPPED", now, &mut fx);
            fx.warnings.push(msg!("pfl.ended", why = why));
            Some(fx)
        })
    }

    /// The player's song, and what would have followed it, go.
    fn clear_player(&mut self, reason: &str, now: u64, fx: &mut Fx) {
        let Some(h) = self.player() else { return };
        self.end(h, reason, 0, fx);
        self.undue(h, false, fx);
        if self.lane(h).is_ok_and(|l| l.entries() > 0) {
            self.put_list(h, VecDeque::new(), false, fx);
        }
        self.resume_covered(PFL, now, fx);
    }

    /// How loud the player's next song is: as the lane that lends its level has it, or as the song is.
    fn lend(&mut self, volume: f64, target: Option<f64>, fx: &mut Fx) {
        if self.lane(Addr::PLAYER).is_ok_and(|l| l.volume != volume) {
            self.mixer(Addr::PLAYER, MixerProp::Volume, Some(volume), 0, fx).expect("the player");
        }
        if let Some(ch) = self.channels.get_mut(&PFL).filter(|ch| ch.loudness != target) {
            ch.loudness = target;
            fx.audio.push(Audio::Loudness { channel: PFL, target });
        }
    }

    /// The channels the arena hears.
    pub fn arena(&self) -> impl Iterator<Item = (&u32, &Channel)> {
        self.channels.iter().filter(|(c, _)| **c != PFL)
    }

    /// Whether the arena has channel `c`.
    pub fn in_arena(&self, c: u32) -> bool {
        c != PFL && self.channels.contains_key(&c)
    }

    /// Spotify plays one track at a time, and the arena comes first: while a song of the arena has the player, also one that is
    /// paused or covered, nothing else of Spotify is listened to.
    fn arena_has_spotify(&self) -> bool {
        self.arena().any(|(_, ch)| ch.lanes.values().any(|l| l.fg.as_ref().is_some_and(|f| streams(&f.clip))))
    }

    /// A Spotify song is about to sound in the arena: one in the headphones gives way at once.
    fn free_spotify(&mut self, a: Addr, clip: &str, fx: &mut Fx) {
        let Some(h) = self.player().filter(|_| a.channel != PFL && streams(clip)) else { return };
        if self.lane(h).is_ok_and(|l| l.fg.as_ref().is_some_and(|f| streams(&f.clip))) {
            self.end(h, "REPLACED", 0, fx);
        }
    }

    fn lane(&mut self, a: Addr) -> Result<&mut Lane, u16> {
        self.channels.get_mut(&a.channel).and_then(|c| c.lanes.get_mut(&a.layer?)).ok_or(401u16)
    }

    fn clip(&self, clip: &str) -> Result<ClipInfo, u16> {
        self.media.get(clip).cloned().ok_or(404u16)
    }

    /// A song that can be planned with: also a venue's that cannot be heard here.
    fn known(&self, clip: &str) -> Result<ClipInfo, u16> {
        self.media.get(clip).or_else(|| self.remotes.get(clip)).cloned().ok_or(404u16)
    }

    /// A file of the music folder, or of a venue.
    pub fn file(&self, clip: &str) -> Option<&ClipInfo> {
        self.media.get(clip).or_else(|| self.remotes.get(clip)).filter(|_| !is_spotify(clip))
    }

    /// What the sound edge plays for a clip: for a venue's song, the Spotify track confirmed for it.
    pub fn track_of<'a>(&'a self, clip: &'a str) -> &'a str {
        venues::mark_of(clip).and_then(|m| self.matches.get(m)).map_or(clip, String::as_str)
    }

    /// Is the song not at the venue planned for? Never a lock, only something to show.
    pub fn away(&self, clip: &str, mark: Option<&str>) -> bool {
        let Some(t) = &self.there else { return self.uncovered.contains(clip) };
        let there = t.clips.contains(clip)
            || mark.is_some_and(|m| t.marks.contains(m))
            || is_spotify(clip) && self.matches.iter().any(|(m, u)| u == clip && t.marks.contains(m));
        !there
    }

    /// The venues' lists or the confirmed tracks changed: their songs again, those that can be heard among `media`. The
    /// lanes with a song that is another now are told.
    pub fn venues_changed(&mut self, fx: &mut Fx) {
        self.there = self.venues.there();
        let was = std::mem::replace(&mut self.remotes, self.venues.songs());
        let heard: BTreeMap<String, ClipInfo> =
            self.remotes.iter().filter(|(c, _)| self.track_of(c) != c.as_str()).map(|(c, i)| (c.clone(), i.clone())).collect();
        let before: BTreeSet<String> = self.media.keys().filter(|c| venues::mark_of(c).is_some()).cloned().collect();
        self.media.retain(|c, _| venues::mark_of(c).is_none());
        let mut touched: BTreeSet<String> = before.iter().filter(|c| !heard.contains_key(*c)).cloned().collect();
        touched.extend(heard.keys().filter(|c| !before.contains(*c)).cloned());
        touched.extend(was.keys().filter(|c| !self.remotes.contains_key(*c)).cloned());
        touched.extend(self.remotes.keys().filter(|c| !was.contains_key(*c)).cloned());
        self.media.extend(heard);
        self.missing.retain(|c| !self.remotes.contains_key(c));
        if self.hot.is_some_and(|h| !self.spotify_cue(h)) {
            self.hot = None;
        }
        self.tell_lanes(|c| touched.contains(&c.clip), fx);
    }

    /// The track confirmed for a venue's song is another: its level goes to the sound edge under the new one, and so does the
    /// cue held ready.
    pub fn track_changed(&mut self, clip: &str, fx: &mut Fx) {
        if self.gains.contains_key(clip) {
            fx.audio.push(Audio::Gain { clip: clip.into(), db: self.gains.get(clip).copied() });
        }
        if let Some(points) = self.levels.get(clip) {
            fx.audio.push(Audio::Levels { clip: clip.into(), points: points.clone() });
        }
        let lanes = self.channels.iter().flat_map(|(c, ch)| ch.lanes.iter().map(|(n, l)| (Addr { channel: *c, layer: Some(*n) }, l)));
        let cues: Vec<Addr> = lanes.filter(|(_, l)| l.bg.as_ref().is_some_and(|c| c.clip == clip)).map(|(a, _)| a).collect();
        for a in cues {
            if self.spotify_cue(a) && self.hot.is_none_or(|h| h == a) {
                self.cued(a, false, fx);
            }
        }
    }

    /// Has Spotify's player something to play for it: a venue's song only once a track is confirmed?
    pub fn streams_here(&self, clip: &str) -> bool {
        streams(clip) && !(venues::mark_of(clip).is_some() && self.track_of(clip) == clip)
    }

    /// A song of a HOLD lane waits, paused, for the next press.
    pub(crate) fn held(&self, a: Addr) -> bool {
        let lane = self.channels.get(&a.channel).zip(a.layer).and_then(|(c, n)| c.lanes.get(&n));
        lane.is_some_and(|l| l.hold && l.fg.as_ref().is_some_and(|f| f.run == Run::Paused && !f.preview))
    }

    /// The lanes in use: a song playing, paused or covered, or the pause between two songs. One held by a STOP does not
    /// count: it is ended ([`Core::end_held`]) when its lane is to go.
    pub(crate) fn playing(&self) -> Vec<Addr> {
        let lanes = self.arena().flat_map(|(c, ch)| ch.lanes.iter().map(|(n, l)| (Addr { channel: *c, layer: Some(*n) }, l)));
        lanes.filter(|(a, l)| l.due.is_some() || l.fg.is_some() && !self.held(*a)).map(|(a, _)| a).collect()
    }

    /// Ends every held song: the lanes are about to be others, or to start again.
    pub(crate) fn end_held(&mut self, fx: &mut Fx) {
        let all: Vec<Addr> = self.channels.iter().flat_map(|(c, ch)| ch.lanes.keys().map(|n| Addr { channel: *c, layer: Some(*n) })).collect();
        for a in all {
            if self.held(a) {
                self.end(a, "STOPPED", 0, fx);
            }
        }
    }

    /// An entry as LOADBG makes it.
    fn entry(&mut self, a: Addr, clip: &str, seek: Option<u64>, mix: Option<u64>, piece: Piece) -> Result<Cue, u16> {
        self.lane(a)?;
        let length = self.known(clip)?.length;
        // An entry with a part of its own leaves the song's start and end points on the lane alone, and is not held to them.
        let seek = match (piece.length, seek) {
            (Some(_), Some(ms)) if ms >= length => return Err(403),
            (Some(_), ms) => ms.unwrap_or(0),
            (None, ms) => self.seek_for(a, clip, ms, length)?,
        };
        Ok(Cue { clip: clip.into(), seek, mix, piece, place: None })
    }

    /// A song added to a lane without a part of its own takes the song's in and out points (#122): its own part from
    /// the in point to the out point, or from the in point on. An entry that is replaced keeps what it is given.
    fn with_points(&self, clip: &str, seek: Option<u64>, mut piece: Piece, replace: bool) -> (Option<u64>, Piece) {
        let p = match self.points.get(clip) {
            Some(p) if !replace && seek.is_none() && piece.length.is_none() => *p,
            _ => return (seek, piece),
        };
        let from = p.start.unwrap_or(0);
        piece.length = p.end.filter(|e| *e > from).map(|e| e - from);
        (p.start.or(piece.length.map(|_| 0)), piece)
    }

    /// Lane `a`'s plan: each song's place, and its index in the list; None for one that plays; past the list for one that
    /// has played.
    #[allow(clippy::type_complexity)]
    fn plan(&mut self, a: Addr) -> Result<Vec<(u32, Option<usize>)>, u16> {
        let lane = self.lane(a)?;
        lane.mark_places();
        let gone = lane.played.iter().map(|c| (c.place, Some(usize::MAX)));
        let now = lane.fg.iter().filter(|f| !f.preview).filter_map(|f| f.cue.as_ref()).map(|c| (c.place, None));
        let list = lane.bg.iter().chain(&lane.waiting).enumerate().map(|(i, c)| (c.place, Some(i)));
        let mut plan: Vec<_> = gone.chain(now).chain(list).map(|(p, at)| (p.expect("placed"), at)).collect();
        plan.sort_by_key(|(p, _)| *p);
        Ok(plan)
    }

    fn planned(&self, a: Addr, place: u32) -> Option<&Cue> {
        let l = self.channels.get(&a.channel)?.lanes.get(&a.layer?)?;
        l.bg.iter().chain(&l.waiting).chain(&l.played).find(|c| c.place == Some(place))
    }

    /// The places of `count` songs of a plan from the n-th on; 403 when they are not there, or one plays or is of the mix
    /// that does.
    fn movable(&mut self, a: Addr, plan: &[(u32, Option<usize>)], n: usize, count: usize) -> Result<Vec<u32>, u16> {
        let rest = self.lane(a)?.rest();
        let of = n.checked_sub(1).filter(|_| count > 0).and_then(|i| plan.get(i..i.checked_add(count)?));
        match of {
            Some(of) if of.iter().all(|(_, at)| at.is_some_and(|i| i >= rest)) => Ok(of.iter().map(|(p, _)| *p).collect()),
            _ => {
                self.lane(a)?.tidy();
                Err(403)
            }
        }
    }

    /// Takes songs out of lane `a`, in the order of the plan. The caller tells of it (`taken`, `put_list`).
    fn take(&mut self, a: Addr, places: &[u32]) -> Vec<Cue> {
        let lane = self.lane(a).expect("lane");
        let mut out = Vec::new();
        let mut keep = |c: &Cue| {
            let go = c.place.is_some_and(|p| places.contains(&p));
            if go {
                out.push(c.clone());
            }
            !go
        };
        lane.played.retain(&mut keep);
        lane.waiting.retain(&mut keep);
        if lane.bg.as_ref().is_some_and(|c| !keep(c)) {
            lane.bg = None;
        }
        out.sort_by_key(|c| c.place);
        out
    }

    /// After `take`: the next song moves up, and the screens hear of it.
    fn taken(&mut self, a: Addr, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        if lane.bg.is_none() {
            lane.bg = lane.waiting.pop_front();
            self.cued(a, false, fx);
        }
        self.lane(a).expect("lane").tidy();
        self.waiting_event(a, fx);
    }

    /// Puts songs in lane `a`'s plan, the first as its n-th. On a SHUFFLE lane they come at any time of the round.
    fn insert(&mut self, a: Addr, mut cues: Vec<Cue>, n: usize, fx: &mut Fx) -> Result<(), u16> {
        let plan = self.plan(a)?;
        if n < 1 || n > plan.len() + 1 {
            self.lane(a)?.tidy();
            return Err(403);
        }
        let k = cues.len() as u32;
        let before = plan.get(n - 1).map(|(p, _)| *p);
        let p = before.unwrap_or_else(|| plan.last().map_or(0, |(l, _)| l + 1));
        let lane = self.lane(a)?;
        let rest = lane.rest();
        let next = lane.bg.iter().chain(&lane.waiting).nth(rest).and_then(|c| c.place);
        for c in lane.cues().into_iter().filter(|c| c.place.is_some_and(|q| q >= p)) {
            c.place = c.place.map(|q| q + k);
        }
        for (i, c) in cues.iter_mut().enumerate() {
            c.place = Some(p + i as u32);
        }
        let shuffle = lane.shuffle;
        let mut list = self.list(a)?;
        if shuffle {
            // Behind the cue, and never inside a mix.
            let starts: Vec<usize> = (rest + 1..=list.len()).filter(|i| list.get(*i).is_none_or(|c| !c.piece.auto)).collect();
            let at = if starts.is_empty() { list.len() } else { starts[(self.random() % starts.len() as u64) as usize] };
            for (i, c) in cues.into_iter().enumerate() {
                list.insert(at + i, c);
            }
            self.put_list(a, list, false, fx);
        } else {
            self.lane(a)?.played.extend(cues); // `follow_plan` sorts them in
            // Put right before the next one, or with nothing next, it is the next one.
            let next = if next.is_none() || next == before { p } else { next.map_or(p, |q| if q >= p { q + k } else { q }) };
            self.follow_plan(a, Some(next), false, fx);
        }
        Ok(())
    }

    /// Lane `a` plays its plan on from the song at place `next` (None: it is at its end), after what is left of the mix that
    /// plays; what is before it is over.
    fn follow_plan(&mut self, a: Addr, next: Option<u32>, take: bool, fx: &mut Fx) {
        let mut list = self.list(a).expect("lane");
        let lane = self.lane(a).expect("lane");
        let mut all: Vec<Cue> = list.split_off(lane.rest()).into();
        all.append(&mut lane.played);
        all.sort_by_key(|c| c.place);
        let at = next.map_or(all.len(), |n| all.iter().position(|c| c.place >= Some(n)).unwrap_or(all.len()));
        list.extend(all.split_off(at));
        all.reverse();
        lane.played = all;
        self.put_list(a, list, take, fx);
        self.lane(a).expect("lane").tidy();
    }

    /// A song as it starts in lane `a`: its length is its end point on the lane when that comes before the file's end.
    fn fg(&self, a: Addr, clip: String, length: u64, start: u64, alongside: bool, preview: bool) -> Fg {
        let end = self.channels.get(&a.channel).and_then(|c| c.lanes.get(&a.layer?)).and_then(|l| l.ends.get(&clip)).copied();
        let end = end.filter(|e| *e < length && *e > start);
        // `since` is set as it starts (`Core::start`).
        Fg {
            clip,
            length: end.unwrap_or(length),
            start,
            from: start,
            pos: start,
            since: 0,
            out: 0,
            run: Run::Running,
            alongside,
            preview,
            once: false,
            end,
            cue: None,
            fading: false,
            stopped: false,
            lost: false,
            bent: 0,
            back: None,
        }
    }

    /// An entry of the list as it starts: its own part of the song when it has one.
    fn fg_of(&self, a: Addr, cue: Cue, length: u64, alongside: bool) -> Fg {
        let mut fg = self.fg(a, cue.clip.clone(), length, cue.seek, alongside, false);
        if let Some(l) = cue.piece.length {
            fg.end = Some(cue.seek + l).filter(|e| *e < length);
            fg.length = fg.end.unwrap_or(length);
        }
        fg.cue = Some(cue);
        fg
    }

    /// Does a command: its reply, and what the screens and the sound edge hear of it.
    pub fn apply(&mut self, cmd: &Command, now: u64) -> Result<(Reply, Fx), u16> {
        let starts = |c: &Command| match c {
            Command::Play { addr, preview: false, .. } | Command::Resume(addr) | Command::HandOver(addr, _) => Some(*addr),
            _ => None,
        };
        let was = self.coming.clone();
        let mut called_off = None;
        if let (Some(a), Some(c)) = (starts(cmd), &self.coming) {
            if c.cmd == *cmd {
                return Ok((Reply::Ok, Fx::default())); // pressed again: it is on its way
            }
            // The later press is the one that counts, as when both had sounded.
            if a.channel == c.lane.channel {
                called_off = self.call_off_coming();
            }
        }
        let stops = |c: &Coming| match cmd {
            Command::Stop { addr, .. } | Command::Pause(addr) => *addr == c.lane || Some(*addr) == starts(&c.cmd),
            Command::Clear(addr, None) => *addr == c.lane,
            _ => false,
        };
        if self.coming.as_ref().is_some_and(stops) {
            called_off = self.call_off_coming();
        }
        if let Some((lane, clip, from)) = starts(cmd).and_then(|_| self.must_wait(cmd, now)) {
            let mut fx = called_off.unwrap_or_default();
            fx.and(self.call_off_coming().unwrap_or_default()); // one player: only one can be on its way
            fx.ev("COMING", json!({"layer": lane.to_string(), "clip": clip}));
            fx.audio.push(Audio::Ready { lane, song: Some((clip.clone(), from)) });
            self.coming = Some(Coming { cmd: cmd.clone(), lane, clip, until: now + NO_START });
            return Ok((Reply::Ok, fx));
        }
        let done = self.apply_now(cmd, now);
        match (done, called_off) {
            (Ok((r, fx)), Some(mut all)) => {
                all.and(fx);
                Ok((r, all))
            }
            // What was asked to stop had not begun.
            (Err(_), Some(all)) if starts(cmd).is_none() => Ok((Reply::Ok, all)),
            (Err(e), Some(_)) => {
                self.coming = was; // refused: the one on its way is not replaced
                Err(e)
            }
            (done, None) => done,
        }
    }

    /// The Spotify song that `cmd` would start over something that plays, and from where: that plays on until the song sounds.
    fn must_wait(&self, cmd: &Command, now: u64) -> Option<(Addr, String, u64)> {
        let slow = self.slow?;
        let running: Vec<Addr> = self
            .arena()
            .flat_map(|(c, ch)| ch.lanes.iter().map(|(n, l)| (Addr { channel: *c, layer: Some(*n) }, l)))
            .filter(|(_, l)| l.fg.as_ref().is_some_and(|f| f.run == Run::Running))
            .map(|(a, _)| a)
            .collect();
        if running.is_empty() || !self.media.keys().any(|c| streams(c)) {
            return None;
        }
        // What would it do? Done to a copy, so nothing has happened.
        let mut then = self.clone();
        let (_, fx) = then.apply_now(cmd, now).ok()?;
        let gives_way = |a: &Audio| matches!(a, Audio::Stop { lane, .. } | Audio::Pause { lane, .. } if running.contains(lane));
        if !fx.audio.iter().any(gives_way) {
            return None;
        }
        fx.audio.iter().find_map(|a| match a {
            Audio::Start { lane, clip, from, .. } if lane.channel != PFL && streams(clip) && slow(self.track_of(clip)) => {
                Some((*lane, clip.clone(), *from))
            }
            Audio::Resume { lane, .. } if lane.channel != PFL => {
                let f = then.at(*lane)?.fg.as_ref().filter(|f| streams(&f.clip) && slow(self.track_of(&f.clip)))?;
                Some((*lane, f.clip.clone(), f.pos))
            }
            _ => None,
        })
    }

    /// The press that waits is off: its song is not to sound.
    fn call_off_coming(&mut self) -> Option<Fx> {
        let c = self.coming.take()?;
        let mut fx = Fx::default();
        fx.ev("COMING", json!({"layer": c.lane.to_string(), "clip": null}));
        fx.audio.push(Audio::Ready { lane: c.lane, song: None });
        Some(fx)
    }

    /// The song that was waited for sounds: what the press asked for is done now.
    pub fn sounds(&mut self, lane: Addr, clip: &str, now: u64) -> Fx {
        let Some(c) = self.coming.clone().filter(|c| c.lane == lane && self.plays_track(&c.clip, clip)) else { return Fx::default() };
        // The lane may have been changed while it loaded: then the press is over.
        let mut then = self.clone();
        let same = |a: &Audio| match a {
            Audio::Start { lane: l, clip: x, .. } => *l == lane && *x == c.clip,
            Audio::Resume { lane: l, .. } => *l == lane,
            _ => false,
        };
        let still = then.apply_now(&c.cmd, now).is_ok_and(|(_, fx)| fx.audio.iter().any(same));
        if !still {
            return self.call_off_coming().unwrap_or_default();
        }
        self.coming = None;
        let mut fx = Fx::default();
        fx.ev("COMING", json!({"layer": lane.to_string(), "clip": null}));
        if let Ok((_, done)) = self.apply_now(&c.cmd, now) {
            fx.and(done);
        }
        fx
    }

    /// The song that was waited for does not come: what plays plays on, and the operator is told. The song goes to Played as one
    /// that failed, so the next press takes the next one.
    pub fn no_sound_of(&mut self, lane: Addr, clip: &str, now: u64) -> Fx {
        let Some(c) = self.coming.clone().filter(|c| c.lane == lane && self.plays_track(&c.clip, clip)) else { return Fx::default() };
        let clip = c.clip.as_str();
        let mut fx = self.call_off_coming().expect("one waits");
        let title = self.media.get(clip).and_then(|i| i.title.clone()).unwrap_or_else(|| clip.to_string());
        fx.warnings.push(msg!("spotify.not_sounding", song = title));
        fx.and(self.settled(now, |c| {
            let mut fx = Fx::default();
            if c.lane(lane).is_ok_and(|l| l.fg.is_none() && l.bg.as_ref().is_some_and(|b| b.clip == clip)) {
                c.skip_cue(lane, &mut fx);
            }
            Some(fx)
        }));
        fx
    }

    fn apply_now(&mut self, cmd: &Command, now: u64) -> Result<(Reply, Fx), u16> {
        let mut reply = Err(500);
        let shape = match cmd {
            Command::Play { shape: Some(s), .. } | Command::Stop { shape: Some(s), .. } => *s,
            Command::Play { addr, .. } | Command::Stop { addr, .. } | Command::Try { addr, .. } | Command::HandOver(addr, _) => {
                self.at(*addr).map_or(Shape::Smooth, |l| l.shape)
            }
            _ => Shape::Smooth,
        };
        let fx = self.settled(now, |c| match c.command(cmd, now) {
            Ok((r, mut fx)) => {
                fx.shaped(0, shape);
                reply = Ok(r);
                Some(fx)
            }
            Err(code) => {
                reply = Err(code);
                None
            }
        });
        reply.map(|r| (r, fx))
    }

    /// The screens show a song that fades out until its END said it is over (#266): one that goes sooner is told of (#280).
    fn tell_hush(&mut self, now: u64, fx: &mut Fx) {
        let ends = fx.events.iter().filter(|e| e.name == "END").filter_map(|e| e.body.get("fade")?.as_u64()).max();
        let hush = fx.audio.iter().find_map(|a| if let Audio::Hush { fade } = a { Some(*fade) } else { None });
        if let Some(fade) = hush {
            if self.fading > now + fade {
                fx.ev("HUSH", json!({"fade": fade}));
            }
            self.fading = now + fade;
        }
        self.fading = self.fading.max(ends.map_or(0, |ms| now + ms));
    }

    /// Does `what`, and settles the songs' places in their plans after it: all of a lane's songs have one, or none has. The
    /// screens hear the places as they are in the end, whatever the events along the way said. None: it was refused, and the
    /// places it looked at go again.
    fn settled(&mut self, now: u64, what: impl FnOnce(&mut Core) -> Option<Fx>) -> Fx {
        type Places = (Option<u32>, Vec<Option<u32>>);
        let places = |l: &Lane| -> Places { (l.bg.as_ref().and_then(|c| c.place), l.waiting.iter().chain(&l.played).map(|c| c.place).collect()) };
        let lanes = |c: &Core| -> Vec<(Addr, Places)> {
            let of = |(ch, x): (&u32, &Channel)| x.lanes.iter().map(|(n, l)| (Addr { channel: *ch, layer: Some(*n) }, places(l))).collect::<Vec<_>>();
            c.channels.iter().flat_map(of).collect()
        };
        let before: BTreeMap<Addr, Places> = lanes(self).into_iter().collect();
        // Without places on either side the events said it all.
        let placed = |p: &Places| p.0.is_some() || p.1.iter().any(Option::is_some);
        let done = what(self);
        let refused = done.is_none();
        let mut fx = done.unwrap_or_default();
        if !refused {
            self.tell_matches(now, &mut fx);
            self.tell_meets(now, &mut fx);
            self.tell_hush(now, &mut fx);
            self.call_off(&mut fx);
        }
        for (a, _) in lanes(self) {
            let lane = self.lane(a).expect("lane");
            if refused {
                if before.get(&a).is_some_and(|p| !placed(p)) {
                    lane.cues().into_iter().for_each(|c| c.place = None);
                }
                continue;
            }
            if lane.cues().iter().any(|c| c.place.is_some()) {
                lane.mark_places();
                lane.tidy();
            }
            let (now, cued) = (places(lane), lane.bg.is_some());
            let was = before.get(&a).cloned().unwrap_or_default();
            let of = a.to_string();
            let told = |fx: &Fx, name: &str| fx.events.iter().rposition(|e| e.name == name && e.body.get("layer") == Some(&json!(of)));
            for (name, moved) in [("LOADBG", cued && was.0 != now.0), ("WAITING", was.1 != now.1)] {
                let at = told(&fx, name);
                if !(placed(&was) || placed(&now) || at.is_some()) || (at.is_none() && !moved) || (name == "LOADBG" && !cued) {
                    continue;
                }
                let mut last = Fx::default();
                if name == "LOADBG" {
                    self.loadbg_event(a, &mut last)
                } else {
                    self.waiting_event(a, &mut last)
                }
                match at {
                    Some(i) => fx.events[i] = last.events.remove(0),
                    None => fx.events.append(&mut last.events),
                }
            }
        }
        fx
    }

    fn command(&mut self, cmd: &Command, now: u64) -> Result<(Reply, Fx), u16> {
        let mut fx = Fx::default();
        let reply = match cmd {
            Command::Transition(None) => Reply::One(self.transition_json().to_string()),
            Command::Transition(Some(t)) => {
                if self.transition != *t {
                    self.transition = *t;
                    self.meets = self.would_meet(now);
                    self.looked = now;
                    fx.ev("TRANSITION", self.transition_json());
                }
                Reply::Ok
            }
            Command::Play { transition: Some(t), .. } => return self.go_over(cmd, *t, now),
            Command::LoadBg { addr, clip, seek, mix, at, replace, piece } => {
                let len = self.lane(*addr)?.entries();
                self.known(clip)?;
                if streams(clip) && !self.in_arena(addr.channel) {
                    return Err(403); // Spotify's player holds the arena's next song ready, and two of its songs never mix
                }
                // AT n: 1 to one past the end (to add); with REPLACE an entry that is there.
                let last = if *replace { len.max(1) } else { len + 1 };
                if at.is_some_and(|n| n < 1 || n > last) {
                    return Err(403);
                }
                let (seek, piece) = self.with_points(clip, *seek, *piece, *replace);
                let mut cue = self.entry(*addr, clip, seek, *mix, piece)?;
                let mut list = self.list(*addr)?;
                // nothing is refused from here; a song that is listened to keeps its level
                if addr.channel == PFL && self.lane(*addr)?.fg.is_none() {
                    self.lend(1.0, None, &mut fx);
                }
                let n = at.unwrap_or(if *replace { 1 } else { len + 1 }) - 1;
                if *replace && n < list.len() {
                    cue.place = list[n].place;
                    list[n] = cue;
                } else if at.is_none() {
                    // Added last: last in the plan too.
                    cue.place = self.lane(*addr)?.cues().iter().filter_map(|c| c.place).max().map(|p| p + 1);
                    list.push_back(cue);
                } else {
                    list.insert(n, cue);
                }
                self.put_list(*addr, list, n == 0, &mut fx);
                Reply::Ok
            }
            Command::Play { addr, clip: Some(clip), seek, mix, preview, once, .. } => {
                self.lane(*addr)?;
                let info = self.clip(clip)?;
                if streams(clip) && !self.in_arena(addr.channel) && self.arena_has_spotify() {
                    return Err(403);
                }
                if *once {
                    // as the song itself says, whatever the lane has for it
                    let own = self.points.get(clip).copied().unwrap_or_default();
                    let from = seek.or(own.start).unwrap_or(0);
                    if from >= info.length.max(1) {
                        return Err(403);
                    }
                    let mut fg = self.fg(*addr, clip.clone(), info.length, from, false, false);
                    fg.end = own.end.filter(|e| *e > from && *e < info.length);
                    (fg.length, fg.once) = (fg.end.unwrap_or(info.length), true);
                    self.play_fg(*addr, fg, mix.unwrap_or(0), now, &mut fx);
                    self.make_ready(*addr, &mut fx);
                    return Ok((Reply::Ok, fx));
                }
                // A preview changes nothing of the lane (#94): its SEEK is for this once, and may be past the end point.
                let seek = match seek {
                    Some(ms) if *preview && *ms < info.length => *ms,
                    Some(_) if *preview => return Err(403),
                    _ => self.seek_for(*addr, clip, *seek, info.length)?,
                };
                self.play_named(*addr, clip, seek, mix.unwrap_or(0), (false, *preview), now, &mut fx)?;
                if !preview {
                    self.make_ready(*addr, &mut fx);
                }
                Reply::Ok
            }
            Command::HandOver(addr, as_said) => {
                if let Some(t) = as_said {
                    self.lane(*addr)?;
                    self.lane(t.lane)?;
                }
                let lane = self.lane(*addr)?;
                let plays =
                    lane.fg.as_ref().is_some_and(|f| f.sounding() && !f.preview) || lane.due.is_some_and(|d| d.at.is_some()) && !lane.trying();
                let (set, asked) = (lane.then, lane.asked);
                let then = as_said.or(set).filter(|_| plays).ok_or(403u16)?;
                if !self.has_song(then.lane) {
                    return Err(404);
                }
                // as said, for this once
                let lane = self.lane(*addr)?;
                (lane.then, lane.asked) = (Some(then), false);
                self.hand_over(*addr, "STOPPED", then.ms(), now, &mut fx);
                let lane = self.lane(*addr)?;
                (lane.then, lane.asked) = (set, asked);
                Reply::Ok
            }
            // On the headphones' own player: with the points and the level of the lane that lends them, else the song's own.
            Command::Listen { clip, seek, length, lane } => {
                let h = self.player().ok_or(403u16)?;
                let info = self.clip(clip)?;
                let own = self.points.get(clip).cloned().unwrap_or_default();
                let (mut start, mut end, mut volume, mut target) = (own.start.unwrap_or(0), own.end, 1.0, None);
                if let Some(a) = lane {
                    let l = self.lane(*a)?;
                    (start, end, volume) = (l.starts.get(clip).copied().unwrap_or(0), l.ends.get(clip).copied(), l.volume);
                    target = self.channels[&a.channel].loudness;
                }
                if let Some(ms) = seek {
                    start = *ms;
                }
                if start >= info.length.max(1) {
                    return Err(403);
                }
                if streams(clip) && self.arena_has_spotify() {
                    return Err(403);
                }
                if let Some(l) = length {
                    end = Some(start.saturating_add(*l));
                }
                self.clear_player("REPLACED", now, &mut fx);
                self.lend(volume, target, &mut fx);
                let mut fg = self.fg(h, clip.clone(), info.length, start, false, true);
                fg.end = end.filter(|e| *e > start && *e < info.length);
                fg.length = fg.end.unwrap_or(info.length);
                self.start(h, fg, 0, false, now, &mut fx);
                Reply::Ok
            }
            Command::Pfl { addr, on } => {
                let is = match addr.layer {
                    Some(_) => {
                        self.lane(*addr)?;
                        self.pfl.contains(addr)
                    }
                    None => self.channels.get(&addr.channel).map(|_| self.pfl_channels.contains(&addr.channel)).ok_or(401u16)?,
                };
                let Some(on) = on else { return Ok((Reply::One(if is { "ON" } else { "OFF" }.into()), fx)) };
                self.set_pfl(*addr, *on, &mut fx);
                Reply::Ok
            }
            // An entry as a press would play it, with the songs that follow it by themselves; the list is left alone.
            Command::Try { addr, n, seek, mix } => {
                let lane = self.lane(*addr)?;
                lane.mark_places();
                let mut plan: Vec<Cue> = lane.cues().into_iter().map(|c| c.clone()).collect();
                lane.tidy();
                plan.sort_by_key(|c| c.place);
                let mut before: Vec<Cue> = plan.into_iter().map(|c| Cue { place: None, ..c }).collect();
                let at = n.checked_sub(1).filter(|i| *i < before.len()).ok_or(403u16)?;
                let mixed = before.split_off(at + 1);
                let cue = before[at].clone();
                // An AUTO lane goes on past the mix, and with LOOP it comes round to this one again (#227).
                let (auto, looping) = (self.lane(*addr)?.goes_on(), self.lane(*addr)?.looping);
                let mut rest: VecDeque<Cue> = mixed.into_iter().take_while(|c| auto || c.piece.auto).collect();
                if auto && looping {
                    rest.extend(before);
                }
                let info = self.clip(&cue.clip)?;
                let (clip, own) = (cue.clip.clone(), cue.mix.filter(|_| !cue.piece.auto));
                let mut fg = self.fg_of(*addr, cue, info.length, false);
                if let Some(ms) = seek {
                    if *ms < fg.start || *ms >= fg.length {
                        return Err(403);
                    }
                    (fg.start, fg.pos) = (*ms, *ms);
                }
                self.free_spotify(*addr, &clip, &mut fx); // nothing is refused from here (#377)
                fg.preview = true;
                let dip = self.dips(*addr, &clip, true);
                let mix = mix.or(own).unwrap_or(0);
                if self.lane(*addr)?.fg.is_some() {
                    self.end(*addr, "REPLACED", if dip { mix / 2 } else { mix }, &mut fx);
                }
                self.undue(*addr, true, &mut fx);
                self.lane(*addr)?.trial = rest;
                self.start(*addr, fg, mix, dip, now, &mut fx);
                Reply::Ok
            }
            Command::Play { addr, clip: None, mix, .. } => {
                // A double tap: nothing new to start.
                if !self.lane(*addr)?.runs() {
                    self.press_all(*addr, *mix, now, &mut fx)?;
                }
                Reply::Ok
            }
            Command::Pause(addr) => {
                let lane = self.lane(*addr)?;
                let fg = lane.fg.as_mut().ok_or(403u16)?;
                if fg.run == Run::Running {
                    fg.settle(now);
                    fg.run = Run::Paused;
                    fx.ev("PAUSE", json!({"layer": addr.to_string(), "position": fg.pos}));
                    fx.audio.push(Audio::Pause { lane: *addr, fade: 0 });
                }
                Reply::Ok
            }
            Command::Resume(addr) => {
                let lane = self.lane(*addr)?;
                match lane.fg.as_ref().ok_or(403u16)?.run {
                    Run::Running => {}
                    _ => self.wake(*addr, 0, now, &mut fx),
                }
                Reply::Ok
            }
            Command::Seek { addr, ms } => {
                let clip = self.lane(*addr)?.fg.as_ref().filter(|f| f.sounding()).ok_or(403u16)?.clip.clone();
                let file = self.clip(&clip)?.length;
                if *ms >= file {
                    return Err(403);
                }
                let lane = self.lane(*addr)?;
                let fg = lane.fg.as_mut().expect("fg");
                // From past the end point it plays to the end of the song, this once.
                let own = fg.cue.as_ref().and_then(|c| Some(c.seek + c.piece.length?));
                let end = own.or(lane.ends.get(&clip).copied()).filter(|e| *e < file && e > ms);
                (fg.pos, fg.from, fg.since, fg.out, fg.fading, fg.lost) = (*ms, *ms, now, 0, false, false);
                (fg.end, fg.length) = (end, end.unwrap_or(file));
                let paused = fg.run == Run::Paused;
                (lane.ahead, lane.no_ahead) = (None, false);
                fx.ev("SEEK", json!({"layer": addr.to_string(), "clip": clip, "position": ms, "length": fg.length}));
                fx.audio.push(Audio::Start { lane: *addr, clip, from: *ms, fade_in: 0 });
                if paused {
                    fx.audio.push(Audio::Pause { lane: *addr, fade: 0 });
                }
                Reply::Ok
            }
            // One lane, as in CasparCG: the song goes to Played and the cue (the next song) stays for the next
            // press. Never starts the next, even on an AUTO lane.
            Command::Stop { addr, mix, .. } => {
                // HOLD: the song waits where it is for the next press. A second STOP ends it.
                let lane = self.lane(*addr)?;
                let fg = lane.fg.as_mut().filter(|f| lane.hold && !f.preview);
                if let Some(fg) = fg.filter(|f| !matches!(f.run, Run::Paused | Run::Suspended { paused: true })) {
                    fg.stopped = true;
                    if fg.run == Run::Running {
                        fg.settle(now);
                        fg.run = Run::Paused;
                        fg.out = mix.unwrap_or(0);
                        fx.audio.push(Audio::Pause { lane: *addr, fade: fg.out });
                    } else {
                        fg.run = Run::Suspended { paused: true }; // covered, and silent when that is over
                    }
                    fx.ev("PAUSE", json!({"layer": addr.to_string(), "position": fg.position(now)}));
                    self.resume_covered(addr.channel, now, &mut fx);
                } else if self.lane(*addr)?.fg.is_some() {
                    self.end(*addr, "STOPPED", mix.unwrap_or(0), &mut fx);
                    self.resume_covered(addr.channel, now, &mut fx);
                } else if self.lane(*addr)?.due.is_some() {
                    self.undue(*addr, true, &mut fx);
                    self.resume_covered(addr.channel, now, &mut fx);
                }
                // The last one stopped: what is on its way out, of a crossfade or of a stop before, goes as fast (#280). A horn
                // that is faded out says nothing about the song under it: the sound effects are the lanes of any channel but
                // the first (#264).
                let fade = mix.unwrap_or(0);
                let music = self.channels.keys().next() == Some(&addr.channel);
                let counts = addr.channel != PFL && (fade == 0 || music);
                if counts && self.running(now).iter().all(|(a, _)| a.channel == PFL) {
                    fx.audio.push(Audio::Hush { fade });
                }
                Reply::Ok
            }
            Command::Clear(addr, Some(n)) => {
                let mut list = self.list(*addr)?;
                if *n < 1 || *n > list.len() {
                    return Err(403);
                }
                list.remove(n - 1);
                self.put_list(*addr, list, false, &mut fx);
                Reply::Ok
            }
            // The plan: what plays next is chosen in it, and an edit of it chooses nothing.
            Command::Cue { addr, n } => {
                let mut plan = self.plan(*addr)?;
                // Another song than the one a STOP holds: the next press plays it, so the held one is over.
                if plan.get(n.wrapping_sub(1)).is_some_and(|(_, at)| at.is_some()) && self.held(*addr) {
                    self.end(*addr, "STOPPED", 0, &mut fx);
                    plan = self.plan(*addr)?;
                }
                let (place, at) = *n.checked_sub(1).and_then(|i| plan.get(i)).ok_or(403u16)?;
                let rest = self.lane(*addr)?.rest();
                if at.is_none() || at.is_some_and(|i| i < rest) {
                    return Err(403); // it plays, or belongs to the mix that does
                }
                self.lane(*addr)?.fails = 0;
                if self.lane(*addr)?.shuffle {
                    let mix: Vec<u32> = std::iter::once(place)
                        .chain(plan[*n..].iter().map(|(p, _)| *p).take_while(|p| self.planned(*addr, *p).is_some_and(|c| c.piece.auto)))
                        .collect();
                    let mut mix = self.take(*addr, &mix);
                    let mut list = self.list(*addr)?;
                    let after = list.split_off(rest.min(list.len()));
                    list.extend(mix.drain(..));
                    list.extend(after);
                    self.put_list(*addr, list, true, &mut fx);
                } else {
                    self.follow_plan(*addr, Some(place), true, &mut fx);
                }
                self.waiting_event(*addr, &mut fx);
                Reply::Ok
            }
            Command::PlanLoad { addr, clip, seek, mix, n, replace, piece } => {
                self.lane(*addr)?;
                self.known(clip)?;
                // Before the song's start point is set by it: a refusal changes nothing (#364).
                let last = self.plan(*addr)?.len() + usize::from(!*replace);
                if *n < 1 || *n > last {
                    self.lane(*addr)?.tidy();
                    return Err(403);
                }
                let cue = self.entry(*addr, clip, *seek, *mix, *piece)?;
                if *replace {
                    let plan = self.plan(*addr)?;
                    let (place, at) = *n.checked_sub(1).and_then(|i| plan.get(i)).ok_or(403u16)?;
                    if at.is_none() {
                        return Err(403);
                    }
                    let cue = Cue { place: Some(place), ..cue };
                    let mut list = self.list(*addr)?;
                    if let Some(c) = list.iter_mut().find(|c| c.place == Some(place)) {
                        *c = cue;
                    } else if let Some(c) = self.lane(*addr)?.played.iter_mut().find(|c| c.place == Some(place)) {
                        *c = cue;
                    }
                    self.put_list(*addr, list, false, &mut fx);
                    self.lane(*addr)?.tidy();
                } else {
                    self.insert(*addr, vec![cue], *n, &mut fx)?;
                }
                self.waiting_event(*addr, &mut fx);
                Reply::Ok
            }
            Command::PlanMove { addr, from, to, count, into } => {
                let plan = self.plan(*addr)?;
                let moved = self.movable(*addr, &plan, *from, *count)?;
                if let Some(into) = into.filter(|i| i != addr) {
                    let len = self.plan(into)?.len();
                    if *to < 1 || *to > len + 1 {
                        self.lane(*addr)?.tidy();
                        return Err(403);
                    }
                    let mut cues = self.take(*addr, &moved);
                    // A song that ends early on its lane does so on the other too.
                    let ends = &self.lane(*addr)?.ends;
                    for c in &mut cues {
                        c.place = None;
                        if c.piece.length.is_none() {
                            c.piece.length = ends.get(&c.clip).and_then(|e| e.checked_sub(c.seek)).filter(|l| *l > 0);
                        }
                    }
                    self.taken(*addr, &mut fx);
                    self.insert(into, cues, *to, &mut fx)?;
                    self.waiting_event(into, &mut fx);
                } else {
                    let others: Vec<u32> = plan.iter().map(|(p, _)| *p).filter(|p| !moved.contains(p)).collect();
                    if *to < 1 || *to > others.len() + 1 {
                        self.lane(*addr)?.tidy();
                        return Err(403);
                    }
                    // The next one stays the next one; when it is what moves, the one after it is. What is put right
                    // before the next one is played before it, unless it has played: an edit chooses nothing.
                    let rest = self.lane(*addr)?.rest();
                    let waits = |p: &u32| plan.iter().any(|(q, at)| q == p && at.is_some_and(|i| i >= rest && i != usize::MAX));
                    let cue = self.list(*addr)?.get(rest).and_then(|c| c.place);
                    let next = cue.and_then(|c| others.iter().copied().find(|p| *p >= c && waits(p)));
                    let before = others.get(to - 1).copied();
                    // Twice as far apart, so that there is room between any two.
                    let k = u32::try_from(*count).unwrap_or(u32::MAX);
                    let p = before.unwrap_or_else(|| others.last().map_or(0, |l| l + 1));
                    let lane = self.lane(*addr)?;
                    for c in lane.cues() {
                        let q = c.place.expect("planned");
                        c.place = Some(match moved.iter().position(|m| *m == q) {
                            Some(i) => p + i as u32,
                            None if q >= p => q + k,
                            None => q,
                        });
                    }
                    if !lane.shuffle {
                        let next = if next == before && waits(&moved[0]) { Some(p) } else { next.map(|n| if n >= p { n + k } else { n }) };
                        self.follow_plan(*addr, next, *to == 1, &mut fx);
                    }
                }
                self.waiting_event(*addr, &mut fx);
                self.wrap(*addr, &mut fx);
                Reply::Ok
            }
            Command::PlanClear { addr, n, count } => {
                let plan = self.plan(*addr)?;
                let gone = self.movable(*addr, &plan, *n, *count)?;
                self.take(*addr, &gone);
                self.taken(*addr, &mut fx);
                self.wrap(*addr, &mut fx);
                Reply::Ok
            }
            // One step, so it cannot race with another screen or a song ending as CLEAR and LOADBG AT could.
            Command::Move { addr, from, to, count, into } => {
                let mut list = self.list(*addr)?;
                let into = into.unwrap_or(*addr);
                let len = if into == *addr { list.len().saturating_sub(*count) } else { self.list(into)?.len() };
                if *from < 1 || *count < 1 || from.checked_add(count - 1).is_none_or(|last| last > list.len()) || *to < 1 || *to > len + 1 {
                    return Err(403);
                }
                let mut moved: Vec<Cue> = list.drain(from - 1..from - 1 + count).collect();
                if into != *addr {
                    self.put_list(*addr, list, false, &mut fx);
                    list = self.list(into)?;
                    // A song that ends early on its lane does so on the other too.
                    let ends = &self.lane(*addr)?.ends;
                    for c in moved.iter_mut().filter(|c| c.piece.length.is_none()) {
                        c.piece.length = ends.get(&c.clip).and_then(|e| e.checked_sub(c.seek)).filter(|l| *l > 0);
                    }
                }
                for (i, c) in moved.into_iter().enumerate() {
                    list.insert(to - 1 + i, Cue { place: None, ..c }); // after the one before it, in a plan of another order
                }
                self.put_list(into, list, *to == 1, &mut fx);
                Reply::Ok
            }
            Command::Clear(Addr { channel: PFL, .. }, None) => {
                self.clear_pfl("CLEARED", now, &mut fx);
                Reply::Ok
            }
            Command::Clear(addr, None) => {
                if self.lane(*addr)?.fg.is_some() {
                    self.end(*addr, "CLEARED", 0, &mut fx);
                }
                // In the pause between two songs: nothing starts after it.
                self.undue(*addr, false, &mut fx);
                // The cue goes; what waits stays, its first now the cue.
                let mut list = self.list(*addr)?;
                if list.pop_front().is_some() {
                    self.put_list(*addr, list, false, &mut fx);
                }
                self.resume_covered(addr.channel, now, &mut fx);
                Reply::Ok
            }
            Command::Mixer { addr, prop, level, ms } => self.mixer(*addr, *prop, *level, *ms, &mut fx)?,
            Command::Master { level: None, .. } => Reply::One(format!("{:?}", self.main)),
            Command::Master { level: Some(level), ms } => {
                self.main = *level;
                fx.ev("MIXER", json!({"channel": "MASTER", "property": "VOLUME", "level": level, "duration": ms}));
                let all: Vec<u32> = self.arena().map(|(c, _)| *c).collect();
                fx.audio.extend(all.into_iter().map(|c| self.out_level(c, *ms)));
                Reply::Ok
            }
            Command::MuteChannel { channel, on } => {
                let ch = self.channels.get_mut(channel).ok_or(401u16)?;
                let Some(on) = *on else { return Ok((Reply::One(if ch.muted { "ON" } else { "OFF" }.into()), fx)) };
                if ch.muted != on {
                    ch.muted = on;
                    fx.ev("MIXER", json!({"channel": channel, "property": "MUTE", "on": on}));
                    fx.audio.push(self.out_level(*channel, MUTE_MS));
                }
                Reply::Ok
            }
            Command::Output { channel, output, op } => self.output_op(*channel, *output, *op, now, &mut fx)?,
            Command::Curve { channel, curve } => {
                let ch = self.channels.get_mut(channel).ok_or(401u16)?;
                let Some(curve) = curve else { return Ok((Reply::One(ch.curve.name().into()), fx)) };
                if ch.curve != *curve {
                    ch.curve = *curve;
                    fx.ev("MIXER", json!({"channel": channel, "property": "CURVE", "curve": curve.name()}));
                    fx.audio.push(Audio::Curve { channel: *channel, curve: *curve });
                    if self.main != 1.0 {
                        fx.audio.push(self.out_level(*channel, 0)); // its two gains are others now
                    }
                }
                Reply::Ok
            }
            Command::Loudness { channel, target } => {
                let ch = self.channels.get_mut(channel).ok_or(401u16)?;
                let Some(target) = *target else {
                    return Ok((Reply::One(ch.loudness.map_or("OFF".into(), |t| format!("{t:.1}"))), fx));
                };
                if ch.loudness != target {
                    ch.loudness = target;
                    // What was told ahead is told again, for its new level.
                    ch.lanes.values_mut().for_each(|l| l.ahead = None);
                    fx.ev("MIXER", json!({"channel": channel, "property": "LOUDNESS", "target": target}));
                    fx.audio.push(Audio::Loudness { channel: *channel, target });
                }
                Reply::Ok
            }
            Command::Gain { clip, db: None } => {
                self.known(clip)?;
                Reply::One(self.gains.get(clip).map_or("0.0".into(), |g| format!("{g:.1}")))
            }
            Command::Gain { clip, db: Some(db) } => {
                self.known(clip)?;
                let db = db.filter(|g| *g != 0.0);
                let was = match db {
                    Some(g) => self.gains.insert(clip.clone(), g),
                    None => self.gains.remove(clip),
                };
                if was != db {
                    fx.ev("GAIN", json!({"clip": clip, "db": db.unwrap_or(0.0)}));
                    fx.audio.push(Audio::Gain { clip: clip.clone(), db });
                }
                Reply::Ok
            }
            Command::Sponsor { clip, name: None } => {
                self.known(clip)?;
                Reply::One(json!({"sponsor": self.sponsors.get(clip)}).to_string())
            }
            Command::Sponsor { clip, name: Some(name) } => {
                self.known(clip)?;
                let was = match name {
                    Some(n) => self.sponsors.insert(clip.clone(), n.clone()),
                    None => self.sponsors.remove(clip),
                };
                if was != *name {
                    fx.ev("SPONSOR", json!({"clip": clip, "sponsor": name}));
                }
                Reply::Ok
            }
            Command::Levels { clip, points: None } => {
                self.known(clip)?;
                let all = self.levels.get(clip).into_iter().flatten();
                Reply::One(all.map(|(ms, db)| format!("{ms} {db:.1}")).collect::<Vec<_>>().join(" "))
            }
            Command::Levels { clip, points: Some(points) } => {
                let length = self.known(clip)?.length;
                // One past the song's end would never be reached.
                if points.iter().flatten().any(|(ms, _)| length > 0 && *ms > length) {
                    return Err(403);
                }
                let was = match points {
                    Some(p) => self.levels.insert(clip.clone(), p.clone()),
                    None => self.levels.remove(clip),
                };
                if was != *points {
                    let points = points.clone().unwrap_or_default();
                    fx.ev("LEVELS", json!({"clip": clip, "levels": points}));
                    fx.audio.push(Audio::Levels { clip: clip.clone(), points });
                }
                Reply::Ok
            }
            Command::Start { addr, clip, ms: None } => {
                let lane = self.lane(*addr)?;
                Reply::One(lane.starts.get(clip).copied().unwrap_or(0).to_string())
            }
            Command::Start { addr, clip, ms: Some(ms) } => {
                let end = self.lane(*addr)?.ends.get(clip).copied();
                let info = self.known(clip)?;
                if *ms >= end.unwrap_or(info.length).min(info.length).max(1) {
                    return Err(403);
                }
                self.set_start(*addr, clip, *ms, &mut fx);
                // The song's start point moves wherever it waits on this lane: cued, and in Up next.
                let lane = self.lane(*addr)?;
                let mut cued = false;
                if let Some(c) = lane.bg.as_mut().filter(|c| c.clip == *clip && c.seek != *ms && c.piece.length.is_none()) {
                    c.seek = *ms;
                    cued = true;
                }
                let mut waits = false;
                for c in lane.waiting.iter_mut().filter(|c| c.clip == *clip && c.seek != *ms && c.piece.length.is_none()) {
                    c.seek = *ms;
                    waits = true;
                }
                if cued {
                    self.cued(*addr, false, &mut fx);
                }
                if waits {
                    self.waiting_event(*addr, &mut fx);
                }
                Reply::Ok
            }
            Command::EndPoint { addr, clip, ms: None } => {
                let lane = self.lane(*addr)?;
                Reply::One(lane.ends.get(clip).map_or("NONE".into(), u64::to_string))
            }
            Command::EndPoint { addr, clip, ms: Some(ms) } => {
                let start = self.lane(*addr)?.starts.get(clip).copied().unwrap_or(0);
                let info = self.known(clip)?;
                // After the start point and before the file's end; NONE plays to the end.
                if ms.is_some_and(|ms| ms <= start || ms >= info.length) {
                    return Err(403);
                }
                self.set_end(*addr, clip, *ms, info.length, now, &mut fx);
                Reply::Ok
            }
            Command::Points { clip, start: None, end: None } => {
                self.known(clip)?;
                Reply::One(self.points.get(clip).copied().unwrap_or_default().json().to_string())
            }
            Command::Checked(clip) => {
                self.known(clip)?;
                self.checked(clip, &mut fx);
                Reply::Ok
            }
            Command::Points { clip, start, end } => {
                let length = self.known(clip)?.length;
                let was = self.points.get(clip).copied().unwrap_or_default();
                // At the start or the end is none; the in point comes before the out point, both inside the song.
                let start = start.unwrap_or(was.start).filter(|ms| *ms > 0);
                let end = end.unwrap_or(was.end).filter(|ms| length == 0 || *ms < length);
                if start.is_some_and(|s| length > 0 && s >= length) || end.is_some_and(|e| e <= start.unwrap_or(0)) {
                    return Err(403);
                }
                let now = Points { start, end };
                if now == Points::default() {
                    self.points.remove(clip);
                } else {
                    self.points.insert(clip.clone(), now);
                }
                self.checked(clip, &mut fx);
                if now != was {
                    let mut ev = now.json();
                    ev["clip"] = clip.clone().into();
                    fx.ev("POINTS", ev);
                }
                Reply::Ok
            }
            Command::Shuffle(addr) => {
                self.lane(*addr)?;
                self.rng ^= now.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
                self.shuffle_waiting(*addr, &mut fx);
                Reply::Ok
            }
            Command::Lane(op) => self.lane_op(op, now, &mut fx)?,
            Command::Cls(folder) => {
                let prefix = folder.as_deref().map(|f| format!("{}/", f.trim_end_matches('/')));
                Reply::List(
                    self.media
                        .iter()
                        .filter(|(c, _)| !streams(c) && prefix.as_deref().is_none_or(|p| c.starts_with(p)))
                        .map(|(c, i)| format!("{} {}", crate::line::quote(c), i.length))
                        .collect(),
                )
            }
            Command::MediaList => {
                // The files, and the venues' songs that are not among them.
                let here: BTreeSet<&String> = self.media.iter().filter(|(c, _)| !streams(c)).filter_map(|(_, i)| i.mark.as_ref()).collect();
                let files = self.media.iter().filter(|(c, _)| !streams(c));
                let venues = self.remotes.iter().filter(|(_, i)| i.mark.as_ref().is_none_or(|m| !here.contains(m)));
                Reply::List(files.chain(venues).map(|(c, i)| self.clip_json(c, i).to_string()).collect())
            }
            // None measured, or none there: an empty list. Spotify's songs are never measured.
            Command::MediaBeats(clip) => {
                let at = self.known(clip)?.beats.map(|g| g.beats.clone()).unwrap_or_default();
                Reply::One(json!({"clip": clip, "beats": at}).to_string())
            }
            Command::Cinf(clip) => Reply::One(self.clip_json(clip, &self.known(clip)?).to_string()),
            Command::Info(addr) => Reply::One(self.info(*addr, now)?.to_string()),
            // Session commands belong to the hub.
            _ => return Err(400),
        };
        Ok((reply, fx))
    }

    /// The clip as `CINF` and `MEDIA LIST` give it: with the Spotify track confirmed for it.
    fn clip_json(&self, clip: &str, info: &ClipInfo) -> Value {
        let mut v = info.json(clip);
        if let Some(t) = info.mark.as_ref().and_then(|m| self.matches.get(m)) {
            v["spotify"] = t.as_str().into();
        }
        if self.away(clip, info.mark.as_deref()) {
            v["away"] = true.into();
        }
        if self.check.contains(clip) {
            v["check"] = true.into();
        }
        v
    }

    /// The DJ has seen to a song's points: it is marked no more.
    fn checked(&mut self, clip: &str, fx: &mut Fx) {
        if self.check.remove(clip) {
            fx.ev("MEDIA", json!({"added": [clip], "removed": [], "renamed": []}));
        }
    }

    /// The next of SHUFFLE's random numbers (xorshift64).
    fn random(&mut self) -> u64 {
        let mut x = if self.rng == 0 { 0x2545_f491_4f6c_dd1d } else { self.rng };
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    /// A song's end point on a lane (None: to its end); `ENDPOINT` when it changed. A song of the lane playing now
    /// takes it at once: past it, it ends (fading) at the next tick.
    fn set_end(&mut self, a: Addr, clip: &str, ms: Option<u64>, file: u64, now: u64, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        let was = lane.ends.get(clip).copied();
        match ms {
            Some(ms) => lane.ends.insert(clip.to_string(), ms),
            None => lane.ends.remove(clip),
        };
        if let Some(f) = lane.fg.as_mut().filter(|f| f.clip == clip && !f.own()) {
            let (fading, length, since) = (f.fading, f.length, f.since);
            f.settle(now);
            f.since = f.since.max(since); // one that waits for its beat begins when it was to (#379)
            f.end = ms.filter(|e| *e < file && *e > f.start);
            // By the audio the length may be the file's real one: keep it when there is no end point.
            f.length = f.end.unwrap_or(file.max(f.length));
            // Its fade-out ran to the old end: up again, and `fade_outs` begins the new one when it is time.
            f.fading = fading && f.length == length;
            if fading && !f.fading {
                fx.audio.push(Audio::Resume { lane: a, fade_in: FADE });
            }
        }
        if was != ms {
            fx.ev("ENDPOINT", json!({"layer": a.to_string(), "clip": clip, "end": ms}));
        }
    }

    /// The lane's list: the cue, then what waits behind it (entries 1, 2, …).
    fn list(&mut self, a: Addr) -> Result<VecDeque<Cue>, u16> {
        let lane = self.lane(a)?;
        Ok(lane.bg.iter().chain(&lane.waiting).cloned().collect())
    }

    /// Put a lane's list back: its first is the cue. `LOADBG` when the cue changed (`take`: the operator chose
    /// it), `WAITING` when what waits did.
    fn put_list(&mut self, a: Addr, mut list: VecDeque<Cue>, take: bool, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        let bg = list.pop_front();
        let same = |x: &Option<Cue>, y: &Option<Cue>| {
            x.as_ref().map(|c| Cue { place: None, ..c.clone() }) == y.as_ref().map(|c| Cue { place: None, ..c.clone() })
        };
        let (cue_changed, waits_changed) = (!same(&lane.bg, &bg), lane.waiting != list);
        lane.bg = bg;
        lane.waiting = list;
        if cue_changed {
            self.cued(a, take, fx);
        }
        if waits_changed {
            self.waiting_event(a, fx);
        }
    }

    /// Take the cue to play it: the next one becomes the cue (`LOADBG`). With nothing after it the lane's cue is
    /// simply gone, as a background is in CasparCG once it plays: its `PLAY` says so.
    fn take_cue(&mut self, a: Addr, fx: &mut Fx) -> Cue {
        let mut list = self.list(a).expect("lane");
        let cue = list.pop_front().expect("cued");
        if list.is_empty() {
            self.lane(a).expect("lane").bg = None;
        } else {
            self.put_list(a, list, false, fx);
        }
        cue
    }

    /// The `LOADBG` event for what a lane has cued. A Spotify cue that the operator cued (`take`), or that moved
    /// up the lane while no other Spotify cue is hot, becomes the hot one: the audio edge holds it ready. The
    /// lane that was hot before hears that it no longer is.
    fn cued(&mut self, a: Addr, take: bool, fx: &mut Fx) {
        let bg = self.channels[&a.channel].lanes[&a.layer.expect("lane")].bg.clone();
        let mut cooled = None;
        if let Some(c) = bg.as_ref().filter(|c| self.streams_here(&c.clip)) {
            let free = self.hot.is_none_or(|h| h == a || !self.spotify_cue(h));
            if take || free {
                cooled = self.hot.replace(a).filter(|h| *h != a && self.spotify_cue(*h));
                fx.audio.push(Audio::Cue { lane: a, clip: c.clip.clone(), from: c.seek });
            }
        }
        self.loadbg_event(a, fx);
        if let Some(h) = cooled {
            self.loadbg_event(h, fx);
        }
    }

    fn loadbg_event(&self, a: Addr, fx: &mut Fx) {
        let lane = &self.channels[&a.channel].lanes[&a.layer.expect("lane")];
        match &lane.bg {
            Some(c) => {
                let mut body = json!({"layer": a.to_string(), "clip": c.clip, "seek": c.seek, "hot": !streams(&c.clip) || self.hot == Some(a)});
                c.piece_json(&mut body);
                self.mark(&mut body, &c.clip);
                fx.ev("LOADBG", body)
            }
            None => fx.ev("LOADBG", json!({"layer": a.to_string(), "clip": null})),
        }
    }

    /// Has lane `a` a Spotify cue?
    fn spotify_cue(&self, a: Addr) -> bool {
        self.channels.get(&a.channel).and_then(|c| c.lanes.get(&a.layer?)).and_then(|l| l.bg.as_ref()).is_some_and(|c| self.streams_here(&c.clip))
    }

    /// Would starting `clip` in lane `a` dip? Only one Spotify track can sound at a time, so a Spotify track that
    /// starts while another plays (in this lane too, when `here`) cannot mix with it: the other fades out over
    /// half the MIX, then the new one fades in over the other half.
    fn dips(&self, a: Addr, clip: &str, here: bool) -> bool {
        streams(clip)
            && self.arena().any(|(c, ch)| {
                ch.lanes.iter().any(|(n, l)| {
                    let other = Addr { channel: *c, layer: Some(*n) } != a;
                    (here || other) && l.fg.as_ref().is_some_and(|f| f.run == Run::Running && streams(&f.clip))
                })
            })
    }

    /// For a dip: a Spotify track playing on another channel ends, as covering does on this one.
    fn end_spotify_elsewhere(&mut self, a: Addr, fade: u64, fx: &mut Fx) {
        let others: Vec<Addr> = self
            .channels
            .iter()
            .filter(|(c, _)| **c != a.channel)
            .flat_map(|(c, ch)| {
                ch.lanes
                    .iter()
                    .filter(|(_, l)| l.fg.as_ref().is_some_and(|f| f.run == Run::Running && streams(&f.clip)))
                    .map(|(n, _)| Addr { channel: *c, layer: Some(*n) })
            })
            .collect();
        for o in others {
            self.end(o, "REPLACED", fade, fx);
        }
    }

    fn waiting_event(&self, a: Addr, fx: &mut Fx) {
        let lane = &self.channels[&a.channel].lanes[&a.layer.expect("lane")];
        fx.ev("WAITING", json!({"layer": a.to_string(), "waiting": self.waiting_json(&lane.waiting), "played": played_json(&lane.played)}));
    }

    /// Start `fg` in lane `a`: lanes below it are covered, lanes above it end (not when it plays alongside).
    /// With `dip`, the MIX is halved: the others fade out over one half, this one fades in over the other.
    fn start(&mut self, a: Addr, mut fg: Fg, mix: u64, dip: bool, now: u64, fx: &mut Fx) {
        let layer = a.layer.expect("lane");
        self.free_spotify(a, &fg.clip, fx); // one that starts by itself
        let mix = if dip { mix / 2 } else { mix };
        if !fg.alongside {
            self.cover(a, mix, dip, now, fx);
        }
        if dip {
            self.end_spotify_elsewhere(a, mix, fx);
        }
        let lane = self.lane(a).expect("lane");
        (lane.due, lane.ahead, lane.no_ahead) = (None, None, false);
        (lane.asked, lane.armed) = (false, None);
        if !fg.preview {
            lane.trial.clear();
        }
        fg.since = now;
        fg.run = Run::Running;
        let mut ev = json!({"layer": a.to_string(), "clip": fg.clip, "position": fg.pos, "length": fg.length});
        if dip {
            ev["mix"] = "dip".into();
        }
        if fg.alongside {
            ev["alongside"] = true.into();
        }
        if fg.preview {
            ev["preview"] = true.into();
        }
        if fg.once {
            ev["once"] = true.into();
        }
        fx.ev("PLAY", ev);
        fx.audio.push(Audio::Start { lane: a, clip: fg.clip.clone(), from: fg.pos, fade_in: mix });
        let lane = self.channels.get_mut(&a.channel).expect("channel").lanes.get_mut(&layer).expect("lane");
        let round = lane.shuffle && lane.looping && lane.entries() == 0 && !fg.preview && !fg.once;
        lane.fg = Some(fg);
        if round {
            self.rng ^= now.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            self.shuffle_round(a, fx);
        }
    }

    /// Before lane `a` sounds: end the lanes above it and cover the sounding lanes below it. Lanes playing
    /// alongside are left alone.
    fn cover(&mut self, a: Addr, mix: u64, dip: bool, now: u64, fx: &mut Fx) {
        let layer = a.layer.expect("lane");
        let ch = &self.channels[&a.channel];
        let others: Vec<(u32, bool, bool, bool)> = ch
            .lanes
            .iter()
            .rev()
            .filter(|(n, l)| **n != layer && l.fg.as_ref().is_some_and(|f| !f.alongside))
            .map(|(n, l)| (*n, l.fg.as_ref().is_some_and(Fg::sounding), l.resume, l.fg.as_ref().is_some_and(|f| streams(&f.clip))))
            .collect();
        // A lane in the pause between two songs is covered as one that sounds.
        let pauses: Vec<(u32, bool)> =
            ch.lanes.iter().filter(|(n, l)| **n != layer && l.due.is_some_and(|d| !d.alongside)).map(|(n, l)| (*n, l.resume)).collect();
        for (n, resume) in pauses {
            let other = Addr { channel: a.channel, layer: Some(n) };
            if n < layer && resume {
                self.lane(other).expect("lane").due = Some(Due { at: None, alongside: false });
            } else {
                self.undue(other, true, fx);
            }
        }
        for (n, sounding, resume, spotify) in others {
            let other = Addr { channel: a.channel, layer: Some(n) };
            if n > layer {
                self.end(other, "REPLACED", mix, fx);
            } else if sounding && resume {
                let fg = self.lane(other).expect("lane").fg.as_mut().expect("fg");
                // In a dip the Spotify track must be out of the way quickly: no longer than the dip's half.
                let fade = if dip && spotify { mix } else { mix.max(FADE) };
                fg.settle(now);
                let paused = fg.run == Run::Paused;
                fg.run = Run::Suspended { paused };
                if !paused {
                    fg.out = fade;
                    fx.audio.push(Audio::Pause { lane: other, fade });
                }
                fx.ev("SUSPEND", json!({"layer": other.to_string(), "clip": fg.clip, "position": fg.position(now)}));
            } else if sounding {
                self.end(other, "REPLACED", mix, fx);
            }
        }
    }

    /// Let a paused or suspended lane sound again, covering the rest as a start does.
    fn wake(&mut self, a: Addr, fade_in: u64, now: u64, fx: &mut Fx) {
        let clip = self.lane(a).expect("lane").fg.as_ref().expect("fg").clip.clone();
        self.free_spotify(a, &clip, fx);
        let dip = self.dips(a, &clip, false);
        self.wake_in(a, fade_in, dip, now, fx);
    }

    fn wake_in(&mut self, a: Addr, fade_in: u64, dip: bool, now: u64, fx: &mut Fx) {
        let clip = self.lane(a).expect("lane").fg.as_ref().expect("fg").clip.clone();
        self.free_spotify(a, &clip, fx);
        let fade_in = if dip { fade_in / 2 } else { fade_in };
        if !self.lane(a).expect("lane").fg.as_ref().expect("fg").alongside {
            self.cover(a, fade_in, dip, now, fx);
        }
        if dip {
            self.end_spotify_elsewhere(a, fade_in, fx);
        }
        let fg = self.lane(a).expect("lane").fg.as_mut().expect("fg");
        fg.settle(now);
        fg.run = Run::Running;
        fg.stopped = false;
        let sound = fg.sound_again(a, fade_in);
        let mut ev = json!({"layer": a.to_string(), "clip": fg.clip, "position": fg.pos});
        if dip {
            ev["mix"] = "dip".into();
        }
        if fg.alongside {
            ev["alongside"] = true.into();
        }
        fx.ev("RESUME", ev);
        fx.audio.push(sound);
    }

    /// End lane `a`'s song: to Played, except after CLEAR. The cue (the next song) is left as it is.
    fn end(&mut self, a: Addr, reason: &str, fade: u64, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        let Some(fg) = lane.fg.take() else { return };
        (lane.ahead, lane.no_ahead) = (None, false);
        let mut ev = json!({"layer": a.to_string(), "clip": fg.clip, "reason": reason});
        // It is heard a while yet: a screen shows it as long (#266).
        if fade > 0 && fg.run == Run::Running && !fg.preview {
            ev["fade"] = fade.into();
        }
        fx.ev("END", ev);
        fx.audio.push(Audio::Stop { lane: a, fade });
        // A preview leaves the lane as it was: not to Played, no LOOP round, the count of failures untouched.
        if reason != "FINISHED" {
            lane.trial.clear();
        }
        if reason == "CLEARED" || fg.preview {
            return;
        }
        // A song that sounded resets the count of failures in a row.
        lane.fails = if reason == "FAILED" { lane.fails + 1 } else { 0 };
        if fg.once {
            return; // the lane goes on where it was
        }
        // Played keeps where the song was cued from, not where it stopped.
        lane.played.insert(0, fg.played());
        // What was stopped, or replaced, is over: the songs that would have followed it by themselves go with it, and
        // the next press starts the one after them.
        if matches!(reason, "STOPPED" | "REPLACED") {
            self.skip_auto(a, fx);
        }
        // Another song than the one after it was chosen while it played: from here the plan goes on from that one.
        let lane = self.lane(a).expect("lane");
        if !lane.shuffle && lane.cues().iter().any(|c| c.place.is_some()) && !lane.bg.as_ref().is_some_and(|c| c.piece.auto) {
            lane.mark_places();
            let next = lane.bg.as_ref().and_then(|c| c.place);
            self.follow_plan(a, next, false, fx);
        }
        self.waiting_event(a, fx);
        self.wrap(a, fx);
    }

    /// The songs next in the list that would have followed by themselves (`AUTO`) go to Played: their mix is over.
    fn skip_auto(&mut self, a: Addr, fx: &mut Fx) {
        let mut list = self.list(a).expect("lane");
        let n = list.iter().take_while(|c| c.piece.auto).count();
        if n > 0 {
            for c in list.drain(..n) {
                self.lane(a).expect("lane").played.insert(0, c);
            }
            self.put_list(a, list, false, fx);
        }
    }

    /// The pause before the cue is called off; with `skip` the cue, and the AUTO songs after it, are over.
    fn undue(&mut self, a: Addr, skip: bool, fx: &mut Fx) {
        if self.lane(a).expect("lane").due.take().is_none() {
            return;
        }
        fx.ev("DELAY", json!({"layer": a.to_string(), "delay": null}));
        let lane = self.lane(a).expect("lane");
        if !lane.trial.is_empty() {
            lane.trial.clear(); // a preview's pause: the list has no part in it
            return;
        }
        if skip {
            self.skip_auto(a, fx);
            self.waiting_event(a, fx);
            self.wrap(a, fx);
        }
    }

    /// Tell the sound edge of the files that follow by themselves soon, and when that changes (another song is put first, an
    /// end point is moved).
    fn tell_ahead(&mut self, now: u64, fx: &mut Fx) {
        if !self.audio_timing {
            return;
        }
        let media = &self.media;
        for (c, ch) in self.channels.iter_mut() {
            for (n, l) in ch.lanes.iter_mut().filter(|(_, l)| !l.no_ahead) {
                let Some(f) = l.fg.as_ref().filter(|f| f.run == Run::Running && !streams(&f.clip) && f.heard_lately(now)) else {
                    continue;
                };
                // What plays, and its last moments: not before, as the list may change until then.
                let first = if l.trying() { l.trial.front() } else { l.bg.as_ref() };
                if l.ahead.is_none() && f.position(now) + AHEAD + l.mix.max(first.and_then(|b| b.mix).unwrap_or(0)) < f.length {
                    continue;
                }
                let next = first
                    .cloned()
                    .or_else(|| (l.looping && !f.preview).then(|| l.played.last().cloned().or_else(|| (!f.once).then(|| f.played()))).flatten());
                let next = next.filter(|b| !streams(&b.clip) && media.contains_key(&b.clip));
                let want = next.zip(Core::follow(l)).filter(|(_, (_, delay))| *delay == 0).map(|(b, (mix, _))| {
                    let fade = mix.min(f.length / 2);
                    Ahead { clip: b.clip, from: b.seek, at: f.end.or((fade > 0).then_some(f.length)), fade }
                });
                // Too late for the edge (the list changed in the crossfade): the clock starts it.
                let want = want.filter(|w| f.pos + now.saturating_sub(f.since) < f.length - w.fade + LATE);
                if want != l.ahead {
                    l.ahead = want.clone();
                    let (shape, from) = (l.next_shape(), fx.audio.len());
                    fx.audio.push(Audio::Next { lane: Addr { channel: *c, layer: Some(*n) }, next: want });
                    fx.shaped(from, shape);
                }
            }
        }
    }

    /// A song that is covered or paused plays on while it fades out: the one after it, told ahead, must not start in that (#376). It is
    /// told again when the lane goes on.
    fn call_off(&mut self, fx: &mut Fx) {
        for (c, ch) in self.channels.iter_mut() {
            for (n, l) in ch.lanes.iter_mut() {
                if l.fg.as_ref().is_some_and(|f| f.run != Run::Running && f.out > 0) && l.ahead.take().is_some() {
                    fx.audio.push(Audio::Next { lane: Addr { channel: *c, layer: Some(*n) }, next: None });
                }
            }
        }
    }

    /// The sound edge started lane `a`'s next song, as told ahead: the lane goes on, and the sound needs no telling.
    pub fn switched(&mut self, a: Addr, now: u64) -> Fx {
        self.settled(now, |c| Some(c.went_on(a, now)))
    }

    fn went_on(&mut self, a: Addr, now: u64) -> Fx {
        let mut fx = Fx::default();
        let Ok(lane) = self.lane(a) else { return fx };
        if !lane.fg.as_ref().is_some_and(|f| f.run == Run::Running) {
            return fx;
        }
        let told = lane.ahead.take();
        self.finish(a, told.as_ref().map_or(0, |t| t.fade), now, &mut fx);
        let fg = self.lane(a).expect("lane").fg.as_ref();
        // Where the list changed in the last moment the edge plays another song than the lane says: then it is told.
        if told.is_some_and(|t| fg.is_some_and(|f| f.clip == t.clip && f.start == t.from)) {
            fx.audio.retain(|x| !matches!(x, Audio::Start { lane, .. } | Audio::Stop { lane, .. } if *lane == a));
        }
        fx
    }

    /// The sound edge cannot start lane `a`'s next song by itself (its file does not open, or nothing plays there).
    pub fn no_ahead(&mut self, a: Addr) {
        if let Ok(lane) = self.lane(a) {
            (lane.ahead, lane.no_ahead) = (None, true);
        }
    }

    /// How lane `l` goes on by itself when its song ends: over how many ms of MIX, and after how long a pause; None when it
    /// does not. The next entry says it (AUTO), else the lane.
    fn follow(l: &Lane) -> Option<(u64, u64)> {
        if l.trying() {
            return match l.trial.front() {
                Some(c) if c.piece.auto => Some((c.mix.unwrap_or(0), c.piece.delay.unwrap_or(0))),
                Some(_) if l.goes_on() => Some((l.mix, 0)),
                _ => None,
            };
        }
        let next = match &l.bg {
            Some(c) => Some(c),
            // LOOP: the first one played comes round again, or the one playing.
            None if l.looping && l.waiting.is_empty() => l.played.last().or(l.fg.as_ref().and_then(|f| f.cue.as_ref())),
            None => None,
        };
        match next {
            Some(c) if c.piece.auto => Some((c.mix.unwrap_or(0), c.piece.delay.unwrap_or(0))),
            _ if Core::then(l).is_some() => None,
            _ if l.auto => Some((l.mix, 0)),
            _ => None,
        }
    }

    /// Songs as the mixes they are: whole mixes move, never a song out of one (#98).
    fn mixes(songs: impl IntoIterator<Item = Cue>) -> Vec<Vec<Cue>> {
        let mut mixes: Vec<Vec<Cue>> = Vec::new();
        for c in songs {
            match mixes.last_mut() {
                Some(m) if c.piece.auto => m.push(c),
                _ => mixes.push(vec![c]),
            }
        }
        mixes
    }

    fn shuffled(&mut self, mixes: &mut [Vec<Cue>]) {
        for i in (1..mixes.len()).rev() {
            let j = (self.random() % (i + 1) as u64) as usize;
            mixes.swap(i, j);
        }
    }

    /// The cue stays (the operator sees it as the next one), after what is left of the mix that plays; what waits behind it
    /// gets a new order.
    fn shuffle_waiting(&mut self, a: Addr, fx: &mut Fx) {
        let mut mixes = Core::mixes(self.list(a).expect("lane"));
        let rest = self.lane(a).expect("lane").fg.is_some() && mixes.first().is_some_and(|m| m[0].piece.auto);
        let first = 1 + usize::from(rest);
        if mixes.len() > first + 1 {
            self.shuffled(&mut mixes[first..]);
            let mut list: VecDeque<Cue> = mixes.into_iter().flatten().collect();
            // Without SHUFFLE on the lane it is the plan that gets a new order.
            if !self.lane(a).expect("lane").shuffle && list.iter().all(|c| c.place.is_some()) {
                let mut places: Vec<_> = list.iter().map(|c| c.place).collect();
                places.sort();
                list.iter_mut().zip(places).for_each(|(c, p)| c.place = p);
            }
            self.put_list(a, list, false, fx);
        }
    }

    /// The last song of a round starts, and the lane will start over: which song is first then is chosen now, as an AUTO
    /// lane tells the sound edge of it before this one ends. The others get their order in `wrap`.
    fn shuffle_round(&mut self, a: Addr, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        let mut mixes = Core::mixes(lane.played.iter().rev().cloned());
        // The mix that plays has its first songs in Played: they stay the last.
        let own = lane.fg.as_ref().and_then(|f| f.cue.as_ref()).is_some_and(|c| c.piece.auto);
        let n = mixes.len().saturating_sub(usize::from(own));
        if n > 1 {
            let j = (self.random() % n as u64) as usize;
            let first = mixes.remove(j);
            mixes.insert(0, first);
            self.lane(a).expect("lane").played = mixes.into_iter().flatten().rev().collect();
            self.waiting_event(a, fx);
        }
    }

    /// LOOP: once the lane's last song has ended and nothing waits, Played goes back to waiting in the order it
    /// played (first played, first again) and its first becomes the cue (`LOADBG`, `WAITING`). Nothing starts.
    fn wrap(&mut self, a: Addr, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        if !lane.looping || lane.fg.is_some() || lane.entries() > 0 || lane.played.is_empty() {
            return;
        }
        let mut list: VecDeque<Cue> = lane.played.drain(..).rev().collect();
        lane.bg = list.pop_front();
        lane.waiting = list;
        self.cued(a, false, fx);
        // Played is empty now: screens hear it even when nothing waits (a single song).
        self.waiting_event(a, fx);
        if self.lane(a).expect("lane").shuffle {
            self.shuffle_waiting(a, fx);
        } else {
            self.lane(a).expect("lane").tidy();
        }
    }

    /// After lanes were put in (a session, a game type): one set to SHUFFLE begins its round in a new order, its first song
    /// too, unless it was in the middle of one.
    pub(crate) fn begin_rounds(&mut self) {
        let lanes: Vec<Addr> = self.channels.iter().flat_map(|(c, ch)| ch.lanes.keys().map(move |n| Addr { channel: *c, layer: Some(*n) })).collect();
        for a in lanes {
            let lane = self.lane(a).expect("lane");
            let placed = lane.cues().iter().any(|c| c.place.is_some());
            if lane.shuffle && !placed {
                lane.mark_places();
                let mut mixes = Core::mixes(self.list(a).expect("lane"));
                self.shuffled(&mut mixes);
                let mut list: VecDeque<Cue> = mixes.into_iter().flatten().collect();
                let lane = self.lane(a).expect("lane");
                lane.bg = list.pop_front();
                lane.waiting = list;
            } else if placed && !lane.shuffle {
                lane.mark_places();
                let next = lane.bg.as_ref().and_then(|c| c.place);
                self.follow_plan(a, next, false, &mut Fx::default());
            }
        }
    }

    /// What lane `l` plays next on its own: the cue, or on a LOOP lane with nothing cued the song it starts over
    /// with (the first in Played, or the song playing when it is the only one).
    fn next_clip(l: &Lane) -> Option<&str> {
        if l.trying() {
            return l.trial.front().map(|c| c.clip.as_str());
        }
        match &l.bg {
            Some(c) => Some(&c.clip),
            None if l.looping && l.waiting.is_empty() => l.played.last().map(|c| c.clip.as_str()).or(l.fg.as_ref().map(|f| f.clip.as_str())),
            None => None,
        }
    }

    /// On an AUTO lane whose song ends (`reason`: it finished, or it failed): end it and start the next song,
    /// crossfading over `fade` (0: at the end). Cues whose file is missing are skipped (to Played, as failed
    /// ones). On a LOOP lane with nothing cued the song ending wraps the lane first (in `end`), and song 1 starts.
    /// After one full round of failures in a row on a LOOP lane, the lane stops with song 1 cued and a warning.
    /// With nothing left to start (a lane without LOOP at its end) the lane simply ends.
    fn advance(&mut self, a: Addr, reason: &str, fade: u64, now: u64, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        let alongside = lane.fg.as_ref().map_or(lane.due.is_some_and(|d| d.alongside), |f| f.alongside);
        let (first, lane_trying) = (Core::next_clip(lane).map(str::to_string), lane.trying());
        let dip = first.is_some_and(|c| self.media.contains_key(&c) && self.dips(a, &c, true));
        let trying = lane_trying;
        self.end(a, reason, if dip { fade / 2 } else { fade }, fx);
        if trying {
            // The next song of what is tried; one whose file is gone ends a mix, and an AUTO lane skips it.
            let lane = self.lane(a).expect("lane");
            let (auto, looping) = (lane.goes_on(), lane.looping);
            let mut next = None;
            while let Some(cue) = self.lane(a).expect("lane").trial.pop_front() {
                if let Some(info) = self.media.get(&cue.clip) {
                    next = Some((info.length, cue));
                } else if auto {
                    continue;
                }
                break;
            }
            if let Some((_, cue)) = next.as_ref().filter(|_| auto && looping) {
                let round = cue.clone();
                self.lane(a).expect("lane").trial.push_back(round);
            }
            match next {
                Some((length, cue)) => {
                    let mut fg = self.fg_of(a, cue, length, alongside);
                    fg.preview = true;
                    self.start(a, fg, fade, dip, now, fx);
                }
                None => {
                    self.lane(a).expect("lane").trial.clear();
                    self.resume_covered(a.channel, now, fx);
                }
            }
            return;
        }
        let then = self.lane(a).expect("lane").handing();
        if self.next_song(a, reason, fade, dip, alongside, then.is_some(), now, fx) || self.hand_over(a, reason, 0, now, fx) {
            return;
        }
        self.resume_covered(a.channel, now, fx);
    }

    /// Lane `a`, where nothing plays now, starts its next song that can be played. `mixed`: only one that follows by itself
    /// (`AUTO` on the entry). False when there is none.
    #[allow(clippy::too_many_arguments)]
    fn next_song(&mut self, a: Addr, reason: &str, fade: u64, dip: bool, alongside: bool, mixed: bool, now: u64, fx: &mut Fx) -> bool {
        loop {
            let lane = self.lane(a).expect("lane");
            if mixed && !lane.bg.as_ref().is_some_and(|c| c.piece.auto) {
                break;
            }
            if lane.looping && lane.fails > 0 && lane.fails >= lane.entries() + lane.played.len() {
                self.give_up(a, fx);
                break;
            }
            let Some(clip) = lane.bg.as_ref().map(|c| c.clip.clone()) else { break };
            let cue = self.take_cue(a, fx);
            let Ok(info) = self.clip(&clip) else {
                // Its file is missing: skipped, as a song that failed.
                self.lane(a).expect("lane").fails += 1;
                self.skipped(a, cue, fx);
                continue;
            };
            let fade = match reason {
                "FAILED" if cue.piece.auto => cue.mix.unwrap_or(0),
                "FAILED" => self.lane(a).expect("lane").mix,
                _ => fade,
            };
            let fg = self.fg_of(a, cue, info.length, alongside);
            self.start(a, fg, fade, dip, now, fx);
            return true;
        }
        false
    }

    /// The hand-over that is next for a lane (#220): none while a mix goes on, or something is tried.
    fn then(l: &Lane) -> Option<Then> {
        let tried = l.trying() || l.fg.as_ref().is_some_and(|f| f.preview);
        l.handing().filter(|_| !tried && !l.bg.as_ref().is_some_and(|c| c.piece.auto))
    }

    /// Lane `a` has something that a hand-over can bring in: the song it holds, or one in its list that can be played.
    fn has_song(&self, a: Addr) -> bool {
        let lane = self.channels.get(&a.channel).zip(a.layer).and_then(|(c, n)| c.lanes.get(&n));
        lane.is_some_and(|l| l.fg.is_some() || l.bg.iter().chain(&l.waiting).any(|c| self.clip(&c.clip).is_ok()))
    }

    /// Lane `a` ends (`reason`) and the lane it hands over to comes in, both over `fade`: with the song it had, where it was,
    /// or with its next one. One that plays already plays on. False, with a warning, when that lane has nothing to play;
    /// false too without a hand-over.
    fn hand_over(&mut self, a: Addr, reason: &str, fade: u64, now: u64, fx: &mut Fx) -> bool {
        let lane = self.lane(a).expect("lane");
        // Where the operator asks for it the rest of a mix is over.
        let Some(then) = (if reason == "STOPPED" { lane.then } else { Core::then(lane) }) else { return false };
        let alongside = lane.fg.as_ref().map_or(lane.due.is_some_and(|d| d.alongside), |f| f.alongside);
        let b = then.lane;
        if !self.has_song(b) {
            self.warn_no_song(a, b, fx);
            return false;
        }
        let to = self.lane(b).expect("lane");
        let runs = to.runs();
        let held = to.fg.as_ref().map(|f| f.clip.clone());
        let next: Vec<String> = to.bg.iter().chain(&to.waiting).map(|c| c.clip.clone()).collect();
        let clip = held.clone().or_else(|| next.into_iter().find(|c| self.clip(c).is_ok())).expect("a song");
        let dip = !runs && self.dips(b, &clip, false);
        let meet =
            self.meets(a, reason == "FINISHED", Some(if reason == "FINISHED" { SOON } else { PRESSED }), now).filter(|_| !runs && reason != "FAILED");
        let mut ev = json!({"layer": a.to_string(), "to": b.to_string(), "mix": fade});
        if let Some(Ok(m)) = &meet {
            (ev["mix"], ev["beat"]) = (m.fade.into(), true.into());
        } else if matches!(then.how, How::Beat(_)) {
            ev["mix"] = fade.min(then.ms()).into();
        }
        let fade = ev["mix"].as_u64().unwrap_or(fade);
        fx.ev("HANDOVER", ev);
        // How long until the other comes in.
        let wait = |c: &Core, m: &Meet| c.at(a).and_then(|l| l.fg.as_ref()).map_or(0, |f| m.at.saturating_sub(f.position(now)));
        let meet = meet.and_then(Result::ok).map(|m| (wait(self, &m), m));
        let sounds = fx.audio.len();
        if self.lane(a).expect("lane").fg.is_some() {
            self.end(a, reason, if dip { fade / 2 } else { fade }, fx);
        } else {
            self.undue(a, reason == "STOPPED", fx);
        }
        if runs {
            self.resume_covered(a.channel, now, fx);
            return true;
        }
        if held.is_some() {
            self.wake_in(b, fade, dip, now, fx);
        } else {
            self.lane(b).expect("lane").fails = 0;
            self.next_song(b, "FINISHED", fade, dip, alongside, false, now, fx);
        }
        if let Some((wait, meet)) = meet {
            self.come_in(a, b, wait, meet, now, (sounds, fx));
        }
        if a.channel != b.channel {
            self.resume_covered(a.channel, now, fx);
        }
        true
    }

    /// Lane `b` has just taken over from `a`: it does so where the two songs meet, in `wait` ms. `fx`: what is told since
    /// audio instruction `.0`.
    fn come_in(&mut self, a: Addr, b: Addr, wait: u64, meet: Meet, now: u64, (since, fx): (usize, &mut Fx)) {
        let Some(fg) = self.lane(b).ok().and_then(|l| l.fg.as_mut()) else { return };
        (fg.pos, fg.since, fg.bent) = (meet.from, now + wait, meet.own_from());
        let clip = fg.clip.clone();
        let of = json!(b.to_string());
        if let Some(e) = fx.events.iter_mut().rfind(|e| matches!(e.name, "PLAY" | "RESUME") && e.body["layer"] == of) {
            e.body["position"] = meet.from.into();
            if wait > 0 {
                e.body.insert("in".into(), wait.into()); // it is told a moment before it starts
            }
        }
        let mut i = 0;
        fx.audio.retain(|x| {
            i += 1;
            i <= since || !matches!(x, Audio::Stop { lane, .. } | Audio::Start { lane, .. } | Audio::Resume { lane, .. } if *lane == a || *lane == b)
        });
        fx.audio.push(Audio::Match { lane: b, clip, after: a, wait, meet });
    }

    pub fn at(&self, a: Addr) -> Option<&Lane> {
        self.channels.get(&a.channel)?.lanes.get(&a.layer?)
    }

    /// Where lane `a`'s song goes over into that of the lane it hands over to, with `THEN … BEAT`: at its out point (`end`), or as
    /// soon as it can, but not within `soon` ms; `soon` None: as it will be, from its beginning, also while it does not play. None:
    /// that is not asked for, or one of the songs is not known.
    fn meets(&self, a: Addr, end: bool, soon: Option<u64>, now: u64) -> Option<Result<Meet, &'static str>> {
        let l = self.at(a)?;
        let Some(Then { lane: b, how: How::Beat(n) }) = l.handing() else { return None };
        let fg = l.fg.as_ref().filter(|f| !f.preview);
        let to = self.at(b)?;
        let held = to.fg.as_ref().filter(|f| !f.preview);
        let next = to.bg.iter().chain(&to.waiting).find(|c| self.clip(&c.clip).is_ok());
        let (goes, comes) = (fg.map(|f| &f.clip).or(l.bg.as_ref().map(|c| &c.clip))?, held.map(|f| &f.clip).or(next.map(|c| &c.clip))?);
        if self.streams_here(goes) || self.streams_here(comes) {
            return Some(Err("SPOTIFY"));
        }
        let (ia, ib) = (self.file(goes)?, self.file(comes)?);
        let (Some(ga), Some(gb)) = (&ia.beats, &ib.beats) else { return Some(Err("NO BEATS")) };
        // Paused, or fading out already: nothing to go over from.
        let plays = fg.filter(|f| f.run == Run::Running && !f.fading);
        if soon.is_some() && plays.is_none() {
            return Some(Err("NO BEATS"));
        }
        let earliest = soon.zip(plays).map_or(0, |(s, f)| (f.position(now) + s).max(f.bent));
        let own = l.bg.as_ref().and_then(|c| c.piece.length.map(|n| c.seek + n));
        let out = fg.map_or_else(|| own.or(l.ends.get(goes).copied()).unwrap_or(ia.length).min(ia.length), |f| f.length);
        let from = held.map_or_else(|| next.map_or(0, |c| c.seek), |f| f.position(now));
        let stop = held.map(|f| f.length).or(next.and_then(|c| c.piece.length.map(|n| c.seek + n))).or(to.ends.get(comes).copied());
        let goes = grid::Goes { grid: ga, out, earliest, at_end: end };
        let comes = grid::Comes { grid: gb, from, end: stop.unwrap_or(ib.length) };
        let met = grid::meet(goes, comes, n as usize);
        Some(met.map_err(|why| if why == Apart::Tempo { "TEMPO" } else { "NO BEATS" }))
    }

    /// `MATCH` for every lane whose hand-over is now another than was told: on the beat, or why not. What is told is what will
    /// happen at its out point.
    fn tell_matches(&mut self, now: u64, fx: &mut Fx) {
        let lanes = self.channels.iter().flat_map(|(c, ch)| ch.lanes.iter().map(|(n, l)| (Addr { channel: *c, layer: Some(*n) }, l)));
        let is = lanes.filter(|(_, l)| l.matched.is_some() || matches!(l.handing(), Some(Then { how: How::Beat(_), .. })));
        let will = |a: Addr| self.meets(a, true, None, now).map(|m| m.err().unwrap_or("ON"));
        let is: Vec<(Addr, Option<&'static str>)> = is.map(|(a, l)| (a, will(a), l.matched)).filter(|x| x.1 != x.2).map(|x| (x.0, x.1)).collect();
        for (a, m) in is {
            self.lane(a).expect("lane").matched = m;
            fx.ev("BEATS", json!({"layer": a.to_string(), "match": m}));
        }
    }

    /// The song that a press on another lane than `but` takes over from: what is heard on the bus, and not beside it.
    fn over_on(&self, channel: u32, but: Option<Addr>, now: u64) -> Option<(Addr, &Fg)> {
        let lanes = self.channels.get(&channel)?.lanes.iter().rev().map(|(n, l)| (Addr { channel, layer: Some(*n) }, l));
        let mut heard = lanes.filter_map(|(a, l)| Some((a, l.fg.as_ref()?))).filter(|(a, _)| Some(*a) != but);
        heard.find(|(_, f)| f.run == Run::Running && !f.alongside && f.waits(now) == 0)
    }

    /// As [`Core::over_on`], when it can go over on the beat.
    fn going(&self, channel: u32, but: Addr, now: u64) -> Option<Going> {
        let (lane, f) = self.over_on(channel, Some(but), now).filter(|(_, f)| !f.fading && !f.preview)?;
        let at = f.position(now);
        Some(Going { lane, clip: f.clip.clone(), at, out: f.length, earliest: (at + PRESSED).max(f.bent) })
    }

    /// Where `g` goes over into `clip`, which plays from `from` to `end`; None when their beats do not fit.
    fn joins(&self, g: &Going, (clip, from, end): (&str, u64, Option<u64>), beats: u64) -> Option<Meet> {
        if self.streams_here(&g.clip) || self.streams_here(clip) {
            return None;
        }
        let (ia, ib) = (self.file(&g.clip)?, self.file(clip)?);
        let goes = grid::Goes { grid: ia.beats.as_ref()?, out: g.out, earliest: g.earliest, at_end: false };
        let comes = grid::Comes { grid: ib.beats.as_ref()?, from, end: end.unwrap_or(ib.length) };
        grid::meet(goes, comes, beats as usize).ok()
    }

    /// `PLAY` with a transition (#419). It plays no part when nothing is heard on the bus.
    fn go_over(&mut self, cmd: &Command, uses: Uses, now: u64) -> Result<(Reply, Fx), u16> {
        let mut plain = cmd.clone();
        let Command::Play { addr, clip, mix, transition, .. } = &mut plain else { return Err(500) };
        *transition = None;
        let a = *addr;
        let t = match uses {
            Uses::Armed => self.transition,
            Uses::This(t) => t,
        };
        let same = clip.is_none().then_some(a); // by its name also over the lane's own song
        let new = clip.is_some() || !self.lane(a)?.runs();
        let Some(ms) = t.ms().filter(|_| new && self.over_on(a.channel, same, now).is_some()) else {
            return self.command(&plain, now);
        };
        *mix = Some(ms);
        let alone = self.at(a).is_some_and(|l| l.with.is_empty());
        let beats = if let Transition::Beat { beats, .. } = t { alone.then_some(beats) } else { None };
        let from = beats.and_then(|n| Some((self.going(a.channel, a, now)?, n)));
        let (reply, mut fx) = self.command(&plain, now)?;
        let Some(fg) = self.lane(a)?.fg.as_mut() else { return Ok((reply, fx)) };
        fg.back = Some(ms);
        let comes = (fg.clip.clone(), fg.pos, fg.length);
        if let Some((g, n)) = from {
            if let Some(meet) = self.joins(&g, (&comes.0, comes.1, Some(comes.2)), n) {
                self.join(&g, a, meet, now, &mut fx);
            }
        }
        Ok((reply, fx))
    }

    /// Lane `b` was just started over `g`: it comes in where the two songs meet. A song that is covered so is started again when
    /// it comes back, as its voice goes with the crossfade.
    fn join(&mut self, g: &Going, b: Addr, meet: Meet, now: u64, fx: &mut Fx) {
        let wait = meet.at.saturating_sub(g.at);
        let over = wait + meet.fade;
        let mut back = None;
        if let Some(f) = self.lane(g.lane).ok().and_then(|l| l.fg.as_mut()).filter(|f| matches!(f.run, Run::Suspended { .. })) {
            (f.out, f.lost) = (over, true);
            back = Some(f.position(now));
        }
        let of = json!(g.lane.to_string());
        for e in fx.events.iter_mut().filter(|e| e.body.get("layer") == Some(&of)) {
            match (e.name, back) {
                ("SUSPEND", Some(p)) => e.body["position"] = p.into(),
                ("END", _) if e.body.contains_key("fade") => e.body["fade"] = over.into(),
                _ => {}
            }
        }
        let (fade, lane) = (meet.fade, g.lane);
        fx.audio.retain(|x| !matches!(x, Audio::Pause { lane, .. } if *lane == g.lane));
        self.come_in(lane, b, wait, meet, now, (0, fx));
        if let Some(f) = self.lane(b).ok().and_then(|l| l.fg.as_mut()) {
            f.back = Some(fade);
        }
    }

    pub fn transition_json(&self) -> Value {
        let mut v = self.transition.json();
        if matches!(self.transition, Transition::Beat { .. }) {
            v["lanes"] = self.meets.iter().map(|a| a.to_string()).collect::<Vec<_>>().into();
        }
        v
    }

    /// The lanes whose press would now meet what plays on the beat.
    fn would_meet(&self, now: u64) -> Vec<Addr> {
        let Transition::Beat { beats, .. } = self.transition else { return Vec::new() };
        let mut out = Vec::new();
        for (c, ch) in self.arena() {
            for (n, l) in ch.lanes.iter().filter(|(_, l)| l.with.is_empty() && !l.runs()) {
                let a = Addr { channel: *c, layer: Some(*n) };
                let next = l.bg.iter().chain(&l.waiting).find(|x| self.clip(&x.clip).is_ok());
                let comes = match (&l.fg, next) {
                    (Some(f), _) => Some((f.clip.as_str(), f.position(now), Some(f.length))),
                    (_, Some(x)) => Some((x.clip.as_str(), x.seek, x.piece.length.map(|n| x.seek + n).or(l.ends.get(&x.clip).copied()))),
                    _ => None,
                };
                if comes.is_some_and(|x| self.going(*c, a, now).is_some_and(|g| self.joins(&g, x, beats).is_some())) {
                    out.push(a);
                }
            }
        }
        out
    }

    /// `TRANSITION` when a press of other lanes than was told would go over on the beat: looked at when something happens, and
    /// each second.
    fn tell_meets(&mut self, now: u64, fx: &mut Fx) {
        let moved = |e: &Event| matches!(e.name, "PLAY" | "RESUME" | "PAUSE" | "SUSPEND" | "SEEK" | "END" | "LOADBG" | "BEATS" | "LANE");
        if !matches!(self.transition, Transition::Beat { .. }) || now < self.looked + 1_000 && !fx.events.iter().any(moved) {
            return;
        }
        self.looked = now;
        let is = self.would_meet(now);
        if is != self.meets {
            self.meets = is;
            fx.ev("TRANSITION", self.transition_json());
        }
    }

    fn warn_no_song(&mut self, a: Addr, b: Addr, fx: &mut Fx) {
        let name = |c: &mut Core, a: Addr| c.lane(a).map(|l| l.name.clone()).unwrap_or_default();
        fx.warnings.push(msg!("lane.nothing_to_go_to", lane = name(self, a), to = name(self, b)));
    }

    /// Lane `a` was started by a press: the lane it hands over to is made ready, and nothing of it is heard yet.
    fn make_ready(&mut self, a: Addr, fx: &mut Fx) {
        let Some(then) = self.lane(a).ok().and_then(|l| l.then) else { return };
        let b = then.lane;
        if !self.has_song(b) {
            self.warn_no_song(a, b, fx);
        } else if self.lane(b).is_ok_and(|l| l.fg.is_none()) && self.spotify_cue(b) && self.hot != Some(b) {
            self.cued(b, true, fx);
        }
    }

    /// Can a press start lane `a`: 404 without a song, or when the files of all its songs are gone.
    fn startable(&mut self, a: Addr) -> Result<(), u16> {
        if self.lane(a)?.fg.is_none() {
            let clip = self.next_up(a).ok_or(404u16)?;
            self.clip(&clip)?;
        }
        Ok(())
    }

    /// The song a press of lane `a` starts: the first whose file is there (#217), on a LOOP lane also from the start again.
    fn next_up(&self, a: Addr) -> Option<String> {
        let lane = self.at(a)?;
        lane.bg.as_ref()?; // cleared: nothing starts, whatever it played before
        let again = lane.played.iter().rev().filter(|_| lane.looping);
        lane.bg.iter().chain(&lane.waiting).chain(again).map(|c| &c.clip).find(|c| !self.gone(c)).cloned()
    }

    /// The cue of lane `a` cannot be played: to Played, and the next one is cued (RP-60).
    fn skip_cue(&mut self, a: Addr, fx: &mut Fx) {
        let cue = self.take_cue(a, fx);
        self.skipped(a, cue, fx);
    }

    fn skipped(&mut self, a: Addr, cue: Cue, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        lane.played.insert(0, cue);
        if lane.bg.is_none() {
            self.loadbg_event(a, fx); // it was the last: nothing is cued now
        }
        self.waiting_event(a, fx);
        self.wrap(a, fx);
    }

    /// A song by its name on lane `a`, in the place of the one it plays; what is prepared on the lane stays.
    #[allow(clippy::too_many_arguments)]
    fn play_named(&mut self, a: Addr, clip: &str, seek: u64, mix: u64, (alongside, preview): (bool, bool), now: u64, fx: &mut Fx) -> Result<(), u16> {
        let length = self.clip(clip)?.length;
        self.lane(a)?;
        let fg = self.fg(a, clip.to_string(), length, seek, alongside, preview);
        self.play_fg(a, fg, mix, now, fx);
        Ok(())
    }

    /// `fg` on lane `a`, which is there, in the place of the song it plays.
    fn play_fg(&mut self, a: Addr, fg: Fg, mix: u64, now: u64, fx: &mut Fx) {
        self.free_spotify(a, &fg.clip, fx);
        let dip = self.dips(a, &fg.clip, true);
        let lane = self.lane(a).expect("lane");
        lane.fails = 0;
        if lane.fg.is_some() {
            self.end(a, "REPLACED", if dip { mix / 2 } else { mix }, fx);
        }
        self.start(a, fg, mix, dip, now, fx);
    }

    /// `PLAY ch-layer`: the song it holds goes on, or its cue starts.
    fn press(&mut self, a: Addr, mix: Option<u64>, alongside: bool, now: u64, fx: &mut Fx) -> Result<(), u16> {
        // With no file left to play it is 404 and the song stays cued, so it plays once its file is back.
        self.startable(a)?;
        let lane = self.lane(a)?;
        if let Some(fg) = &mut lane.fg {
            fg.alongside |= alongside;
            self.wake(a, mix.unwrap_or(FADE), now, fx);
            return Ok(());
        }
        lane.fails = 0; // a press tries a whole round again
        let name = lane.name.clone();
        let mut gone = Vec::new();
        while let Some(clip) = self.lane(a)?.bg.as_ref().map(|c| c.clip.clone()).filter(|c| self.gone(c)) {
            self.skip_cue(a, fx);
            gone.push(clip);
        }
        match &gone[..] {
            [] => {}
            [one] => fx.warnings.push(msg!("lane.skipped_one", lane = name, song = one.rsplit('/').next().unwrap_or(one))),
            more => fx.warnings.push(msg!("lane.skipped_many", lane = name, count = more.len())),
        }
        let clip = self.lane(a)?.bg.as_ref().ok_or(404u16)?.clip.clone();
        let info = self.clip(&clip)?;
        self.free_spotify(a, &clip, fx);
        let cue = self.take_cue(a, fx);
        let dip = self.dips(a, &cue.clip, false);
        let own = cue.mix.filter(|_| !cue.piece.auto); // not the join to a song that was skipped
        let fg = self.fg_of(a, cue, info.length, alongside);
        self.start(a, fg, mix.or(own).unwrap_or(0), dip, now, fx);
        Ok(())
    }

    /// A press of lane `a` with the lanes it starts too (`WITH`, #220), all at once. Those that share a channel play
    /// alongside one another; one that plays already plays on; the one it hands over to is only made ready. One without a
    /// song is said, and the others play.
    fn press_all(&mut self, a: Addr, mix: Option<u64>, now: u64, fx: &mut Fx) -> Result<(), u16> {
        let own = self.startable(a);
        let lane = self.lane(a)?;
        let (then, name) = (lane.then.map(|t| t.lane), lane.name.clone());
        let with: Vec<Addr> = lane.with.clone().into_iter().filter(|w| Some(*w) != then).collect();
        let (on, others): (Vec<Addr>, Vec<Addr>) = with.into_iter().partition(|w| self.lane(*w).is_ok_and(|l| l.runs()));
        if on.is_empty() && !others.iter().any(|w| self.startable(*w).is_ok()) {
            own?;
        }
        // A song one of them holds is not ended by another that starts first.
        let mut holds: Vec<(Addr, bool)> = Vec::new();
        for w in &others {
            if let Some(fg) = &mut self.lane(*w)?.fg {
                holds.push((*w, fg.alongside));
                fg.alongside = true;
            }
        }
        let mut channels: Vec<u32> = on.iter().map(|w| w.channel).collect();
        if own.is_ok() {
            // What plays already is not covered by the song it belongs with.
            for w in on.iter().filter(|w| w.channel == a.channel) {
                let fg = self.lane(*w)?.fg.as_mut().expect("fg");
                if !fg.alongside {
                    fg.alongside = true;
                    let mut ev = json!({"layer": w.to_string(), "clip": fg.clip, "position": fg.position(now), "alongside": true});
                    if fg.waits(now) > 0 {
                        ev["in"] = fg.waits(now).into();
                    }
                    fx.ev("RESUME", ev);
                }
            }
            self.press(a, mix, false, now, fx)?;
            channels.push(a.channel);
        }
        let mut spotify = self.sounds_spotify(a);
        for w in others {
            let can = self.startable(w).is_ok();
            let lane = self.lane(w)?;
            if let (Some(fg), Some((_, was))) = (&mut lane.fg, holds.iter().find(|(h, _)| *h == w)) {
                fg.alongside = *was;
            }
            let called = lane.name.clone();
            let clip = lane.fg.as_ref().map(|f| f.clip.clone());
            let clip = clip.or_else(|| self.next_up(w));
            if !can {
                fx.warnings.push(msg!("lane.with_no_song", lane = called, with = name.clone()));
            } else if spotify && clip.is_some_and(|c| streams(&c)) {
                fx.warnings.push(msg!("lane.with_spotify", lane = called, with = name.clone()));
            } else {
                self.press(w, mix, channels.contains(&w.channel), now, fx)?;
                channels.push(w.channel);
                spotify |= self.sounds_spotify(w);
            }
        }
        self.make_ready(a, fx);
        Ok(())
    }

    fn sounds_spotify(&mut self, a: Addr) -> bool {
        self.lane(a).is_ok_and(|l| l.fg.as_ref().is_some_and(|f| f.run == Run::Running && streams(&f.clip)))
    }

    /// Hand-overs and lists of lanes that name a lane that is not there (any more) go. Gives the lanes that changed.
    pub(crate) fn drop_links(&mut self) -> Vec<Addr> {
        let there: Vec<Addr> = self.arena().flat_map(|(c, ch)| ch.lanes.keys().map(|n| Addr { channel: *c, layer: Some(*n) })).collect();
        let mut changed = Vec::new();
        for a in &there {
            let lane = self.lane(*a).expect("lane");
            let was = (lane.then, lane.with.len());
            lane.then = lane.then.filter(|t| t.lane != *a && there.contains(&t.lane));
            lane.armed = lane.armed.filter(|t| t.lane != *a && there.contains(&t.lane));
            lane.with.retain(|w| w != a && there.contains(w));
            if was != (lane.then, lane.with.len()) {
                changed.push(*a);
            }
        }
        changed
    }

    /// A LOOP lane whose songs all failed, a whole round in a row: it stops with song 1 cued (what played this
    /// round goes back in front), and the operator is told in plain words.
    fn give_up(&mut self, a: Addr, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        lane.fails = 0;
        let name = lane.name.clone();
        if !lane.played.is_empty() {
            let mut list: VecDeque<Cue> = lane.played.drain(..).rev().collect();
            list.extend(lane.bg.take());
            list.extend(lane.waiting.drain(..));
            lane.bg = list.pop_front();
            lane.waiting = list;
            self.cued(a, false, fx);
            self.waiting_event(a, fx);
        }
        fx.warnings.push(msg!("lane.none_playable", lane = name));
    }

    /// Once nothing on the channel sounds (lanes playing alongside do not count, nor songs a STOP holds), the highest
    /// suspended lane comes back. One that a STOP held while it was covered comes back silent, and the next one too.
    fn resume_covered(&mut self, channel: u32, now: u64, fx: &mut Fx) {
        self.resume_over(channel, FADE, now, fx);
    }

    fn resume_over(&mut self, channel: u32, fade_in: u64, now: u64, fx: &mut Fx) {
        while self.resume_top(channel, fade_in, now, fx) {}
    }

    /// One step of [`Core::resume_covered`]: true when the lane that came back is silent, so that another one may.
    fn resume_top(&mut self, channel: u32, fade_in: u64, now: u64, fx: &mut Fx) -> bool {
        let Some(ch) = self.channels.get(&channel) else { return false };
        let busy = |l: &Lane| {
            l.fg.as_ref().is_some_and(|f| f.sounding() && !f.alongside && !f.stopped) || l.due.is_some_and(|d| d.at.is_some() && !d.alongside)
        };
        if ch.lanes.values().any(busy) {
            return false;
        }
        let held = ch.lanes.iter().rev().find(|(_, l)| l.due.is_some_and(|d| d.at.is_none())).map(|(n, _)| *n);
        let top = ch.lanes.iter().rev().find(|(_, l)| matches!(l.fg.as_ref().map(|f| f.run), Some(Run::Suspended { .. }))).map(|(n, _)| *n);
        if let Some(n) = held.filter(|h| top.is_none_or(|t| t < *h)) {
            self.lane(Addr { channel, layer: Some(n) }).expect("lane").due = Some(Due { at: Some(now), alongside: false });
        } else if let Some(n) = top {
            let a = Addr { channel, layer: Some(n) };
            let fg = self.lane(a).expect("lane").fg.as_mut().expect("fg");
            let Run::Suspended { paused } = fg.run else { unreachable!() };
            fg.settle(now);
            fg.run = if paused { Run::Paused } else { Run::Running };
            let mut ev = json!({"layer": a.to_string(), "clip": fg.clip, "position": fg.position(now)});
            if paused {
                ev["paused"] = true.into();
            }
            fx.ev("RESUME", ev);
            if !paused {
                fx.audio.push(fg.sound_again(a, fade_in));
            }
            return paused && fg.stopped;
        }
        false
    }

    /// A lane below `n` waits, covered, and is heard again when `n` ends.
    fn covers(ch: &Channel, n: u32) -> bool {
        let below = ch
            .lanes
            .iter()
            .rev()
            .filter(|(m, _)| **m != n)
            .find_map(|(_, l)| Some(l.fg.as_ref()?.run).filter(|r| matches!(r, Run::Suspended { .. })));
        below == Some(Run::Suspended { paused: false })
    }

    /// Songs whose `FADE` begins by `now`: the sound goes down as for a pause, so that STOP, PAUSE and RESUME act on it
    /// as on any song, and it ends at its end. Not when the next song takes over: then its MIX says how.
    fn fade_outs(&mut self, now: u64, fx: &mut Fx) {
        let lanes = self.channels.iter().flat_map(|(c, ch)| ch.lanes.iter().map(|(n, l)| (Addr { channel: *c, layer: Some(*n) }, l)));
        let handing: Vec<Addr> = lanes.filter(|(_, l)| Core::then(l).is_some_and(|t| self.has_song(t.lane))).map(|(a, _)| a).collect();
        let media = &self.media;
        for (c, ch) in self.channels.iter_mut() {
            for (n, l) in ch.lanes.iter_mut().filter(|(n, _)| !handing.contains(&Addr { channel: *c, layer: Some(**n) })) {
                let over = Core::follow(l).is_some_and(|(_, delay)| delay == 0) && Core::next_clip(l).is_some_and(|b| media.contains_key(b));
                let Some(f) = l.fg.as_mut().filter(|f| f.run == Run::Running && !f.fading && !over) else { continue };
                let left = f.length.saturating_sub(f.position(now));
                if f.waits(now) == 0 && f.fade_out().is_some_and(|fade| left > 0 && left <= fade) {
                    f.fading = true;
                    fx.audio.push(Audio::FadeOut { lane: Addr { channel: *c, layer: Some(*n) }, fade: left });
                }
            }
        }
    }

    /// Songs that reached their end by `now`; on an AUTO lane with a cue, the end of the song less its MIX
    /// (at most half the song), where the next one starts.
    pub fn tick(&mut self, now: u64) -> Fx {
        let mut fx = self.settled(now, |c| Some(c.clock(now)));
        if let Some(c) = self.coming.clone().filter(|c| c.until <= now) {
            fx.and(self.no_sound_of(c.lane, &c.clip, now));
        }
        fx
    }

    fn clock(&mut self, now: u64) -> Fx {
        let mut fx = Fx::default();
        self.tell_ahead(now, &mut fx);
        self.fade_outs(now, &mut fx);
        let (media, timing) = (&self.media, self.audio_timing);
        let core = &*self;
        let met = |a: Addr| core.meets(a, true, Some(SOON), now).and_then(Result::ok).map(|m| m.at.saturating_sub(LEAD));
        let done: Vec<(Addr, u64)> = self
            .channels
            .iter()
            .flat_map(|(c, ch)| {
                ch.lanes.iter().filter_map(move |(n, l)| {
                    let f = l.fg.as_ref().filter(|f| f.run == Run::Running)?;
                    let next = Core::follow(l).filter(|_| Core::next_clip(l).is_some_and(|b| media.contains_key(b)));
                    let next = next.or_else(|| Core::then(l).filter(|t| core.has_song(t.lane)).map(|t| (t.ms(), 0)));
                    // What it came in over with a crossfade comes back over it.
                    let next = next.or_else(|| f.back.filter(|_| Core::covers(ch, *n)).map(|ms| (ms, 0)));
                    let fade = next.map_or(0, |(mix, _)| mix.min(f.length / 2));
                    // On the beat it begins where the songs meet.
                    let on_beat = Core::then(l).and_then(|_| met(Addr { channel: *c, layer: Some(*n) }));
                    let fade = on_beat.map_or(fade, |at| f.length.saturating_sub(at).max(1));
                    // Into a pause it ends as with nothing after it.
                    let next = next.is_some_and(|(_, delay)| delay == 0);
                    // Before an end point the song fades out, as it stops mid-song. Not when the next one takes over:
                    // then the MIX says how, and 0 is a cut (#91).
                    let own = f.fade_out().filter(|_| !next); // begun in `fade_outs`: the song is there until it is silent
                    let fade = if own.is_some() {
                        0
                    } else if f.end.is_some() && !next {
                        fade.max(END_FADE.min(f.length.saturating_sub(f.from) / 2))
                    } else {
                        fade
                    };
                    // By the audio, a file ends when its sound has run out (`ended`); a Spotify track by its position.
                    let wait = timing && fade == 0 && f.end.is_none() && !f.fading && !streams(&f.clip) && now.saturating_sub(f.since) < HEARD_STALE;
                    let wait = wait || l.ahead.is_some() && f.heard_lately(now) && f.pos + now.saturating_sub(f.since) < f.length - fade + LATE;
                    (!wait && f.position(now) >= f.length - fade).then_some((Addr { channel: *c, layer: Some(*n) }, fade))
                })
            })
            .collect();
        for (a, fade) in done {
            self.finish(a, fade, now, &mut fx);
        }
        let due: Vec<(Addr, bool)> = self
            .channels
            .iter()
            .flat_map(|(c, ch)| {
                ch.lanes.iter().filter_map(move |(n, l)| {
                    let next = l.trying() || l.bg.as_ref().is_some_and(|b| b.piece.auto);
                    (l.due?.at.is_some_and(|at| at <= now) || !next).then_some((Addr { channel: *c, layer: Some(*n) }, next))
                })
            })
            .collect();
        for (a, next) in due {
            if next {
                self.advance(a, "FINISHED", 0, now, &mut fx);
            } else {
                // The song it waited for was taken out of the list.
                if !self.hand_over(a, "FINISHED", 0, now, &mut fx) {
                    self.undue(a, false, &mut fx);
                    self.resume_covered(a.channel, now, &mut fx);
                }
            }
        }
        fx
    }

    /// Lane `a`'s song finished: on an AUTO lane the cue starts (crossfading over `fade`), else the lane ends
    /// (fading over `fade`: before an end point). After a preview only what is left of its round or mix follows.
    fn finish(&mut self, a: Addr, fade: u64, now: u64, fx: &mut Fx) {
        let lane = self.lane(a).expect("lane");
        let follow = Core::follow(lane);
        // Within a mix each song has its own MIX: that is smooth.
        let (shape, from) = (lane.next_shape(), fx.audio.len());
        if let Some((_, delay)) = follow.filter(|(_, d)| *d > 0) {
            let alongside = lane.fg.as_ref().is_some_and(|f| f.alongside);
            self.end(a, "FINISHED", fade, fx);
            // The pause counts from the end point, where the fade out is over.
            self.lane(a).expect("lane").due = Some(Due { at: Some(now + fade + delay), alongside });
            fx.ev("DELAY", json!({"layer": a.to_string(), "delay": fade + delay}));
        } else if follow.is_some() {
            self.advance(a, "FINISHED", fade, now, fx);
        } else if !self.hand_over(a, "FINISHED", fade, now, fx) {
            let back = self.lane(a).expect("lane").fg.as_ref().is_some_and(|f| f.back.is_some()) && fade > 0;
            self.end(a, "FINISHED", fade, fx);
            self.lane(a).expect("lane").trial.clear(); // AUTO was turned off while it was tried
            self.resume_over(a.channel, if back { fade } else { FADE }, now, fx);
        }
        fx.shaped(from, shape);
    }

    /// The sound edge heard lane `a`'s song at `ms` (the samples it played; a Spotify track's slow start does not
    /// count), and its real length when the file says. Only with [`Core::audio_timing`], and while it plays.
    pub fn heard(&mut self, a: Addr, ms: u64, length: Option<u64>, now: u64) {
        let timing = self.audio_timing;
        let Ok(lane) = self.lane(a) else { return };
        if let Some(f) = lane.fg.as_mut().filter(|f| timing && f.run == Run::Running && f.since <= now) {
            // An end point before the file's real end stays where the song stops.
            let real = length.filter(|l| *l > 0);
            f.length = match (f.end, real) {
                (Some(e), Some(l)) if e < l => e,
                (_, Some(l)) => l,
                (_, None) => f.length,
            };
            f.pos = ms.min(f.length);
            f.since = now;
        }
    }

    /// The sound of lane `a`'s song ran out: it finished (on an AUTO lane the cue starts at once). Only with
    /// [`Core::audio_timing`], and while it plays.
    pub fn ended(&mut self, a: Addr, now: u64) -> Fx {
        self.settled(now, |c| Some(c.over(a, now)))
    }

    fn over(&mut self, a: Addr, now: u64) -> Fx {
        let mut fx = Fx::default();
        if self.audio_timing && self.lane(a).is_ok_and(|l| l.fg.as_ref().is_some_and(|f| f.run == Run::Running)) {
            self.finish(a, 0, now, &mut fx);
        }
        fx
    }

    /// Whether the song `own` is Spotify's track `clip`.
    pub fn plays_track(&self, own: &str, clip: &str) -> bool {
        own == clip || self.track_of(own) == clip
    }

    /// The song in a lane failed to play (from the audio engine): it ends. On an AUTO lane where it was playing
    /// the next one starts (see [`Core::advance`]); otherwise the next is cued but not started.
    pub fn failed(&mut self, a: Addr, now: u64) -> Fx {
        self.settled(now, |c| Some(c.unplayed(a, now)))
    }

    fn unplayed(&mut self, a: Addr, now: u64) -> Fx {
        let mut fx = Fx::default();
        let Ok(lane) = self.lane(a) else { return fx };
        match lane.fg.as_ref().map(|f| f.run) {
            Some(Run::Running) if Core::follow(lane).is_some() && !lane.fg.as_ref().is_some_and(|f| f.preview) => {
                self.advance(a, "FAILED", 0, now, &mut fx)
            }
            // Not to one that has just failed itself: two lanes could go round and round.
            Some(Run::Running)
                if Core::then(lane).is_some_and(|t| self.lane(t.lane).is_ok_and(|l| l.fails == 0))
                    && self.hand_over(a, "FAILED", 0, now, &mut fx) => {}
            Some(_) => {
                self.end(a, "FAILED", 0, &mut fx);
                self.resume_covered(a.channel, now, &mut fx);
            }
            None => {}
        }
        fx
    }

    /// A Spotify track could not play (Spotify said so after it started): the lanes playing it fail.
    pub fn spotify_failed(&mut self, clip: &str, now: u64) -> Fx {
        let lanes: Vec<Addr> = self
            .channels
            .iter()
            .flat_map(|(c, ch)| {
                ch.lanes
                    .iter()
                    .filter(|(_, l)| l.fg.as_ref().is_some_and(|f| self.plays_track(&f.clip, clip) && f.sounding()))
                    .map(|(n, _)| Addr { channel: *c, layer: Some(*n) })
            })
            .collect();
        let mut fx = Fx::default();
        if let Some(c) = self.coming.clone().filter(|c| self.plays_track(&c.clip, clip)) {
            fx.and(self.no_sound_of(c.lane, &c.clip, now));
        }
        for a in lanes {
            let f = self.failed(a, now);
            fx.events.extend(f.events);
            fx.audio.extend(f.audio);
            fx.warnings.extend(f.warnings);
        }
        fx
    }

    /// The channel's outputs from the setup, before any edge says how they are.
    pub fn set_outputs(&mut self, channel: u32, outputs: Vec<OutputState>) {
        if let Some(ch) = self.channels.get_mut(&channel) {
            ch.outputs = outputs;
        }
    }

    /// Output `n` (from 1) of a channel changed (from the audio edge): `OUTPUT` when it is news. `name` is the
    /// device's description, when the edge found it. A channel with no outputs set up gets them as they come.
    pub fn set_output(&mut self, channel: u32, n: usize, state: &str, error: Option<Message>, name: Option<&str>, now: u64) -> Fx {
        let mut fx = Fx::default();
        let was = self.output_up(channel);
        let Some(ch) = self.channels.get_mut(&channel) else { return fx };
        if n == 0 {
            return fx;
        }
        while ch.outputs.len() < n {
            ch.outputs.push(OutputState::new("default", false));
        }
        let o = &mut ch.outputs[n - 1];
        let new = OutputState {
            name: name.unwrap_or(&o.name).into(),
            muted: o.muted,
            state: state.into(),
            error,
            network: o.network,
            dropouts: o.dropouts,
        };
        if *o != new {
            *o = new;
            fx.ev("OUTPUT", outputs_json(channel, ch));
        }
        // What waits for its beat is started with the rest as the sound is back (`replay`): it plays from now, and that is told (#379).
        if !was && self.output_up(channel) {
            for (n, l) in self.channels.get_mut(&channel).into_iter().flat_map(|c| c.lanes.iter_mut()) {
                if let Some(f) = l.fg.as_mut().filter(|f| f.waits(now) > 0) {
                    f.since = now;
                    let layer = Addr { channel, layer: Some(*n) }.to_string();
                    fx.ev("SEEK", json!({"layer": layer, "clip": f.clip, "position": f.pos, "length": f.length}));
                }
            }
        }
        if channel == PFL {
            fx.and(self.pfl_lost(now));
        }
        fx
    }

    /// Output `n` of a channel had more gaps in its sound (from the audio edge).
    pub fn dropouts(&mut self, channel: u32, n: usize, more: u32) -> Fx {
        let mut fx = Fx::default();
        if let Some(ch) = self.channels.get_mut(&channel) {
            if let Some(o) = n.checked_sub(1).and_then(|i| ch.outputs.get_mut(i)) {
                o.dropouts = o.dropouts.saturating_add(more);
                fx.ev("OUTPUT", outputs_json(channel, ch));
            }
        }
        fx
    }

    /// `who` talks to the arena (#158), on `channel` or the first one: the music of every channel goes down to `duck`, unless it
    /// is lower already. One at a time: Err is who talks now, or nobody when there is no such channel.
    pub fn talk_start(&mut self, who: &str, channel: Option<u32>, duck: f64) -> Result<Fx, Option<String>> {
        if let Some(t) = &self.talk {
            return Err(Some(t.who.clone()));
        }
        let channel = match channel {
            Some(c) if self.arena().any(|(x, _)| *x == c) => c,
            None => *self.arena().next().ok_or(None)?.0,
            Some(_) => return Err(None),
        };
        let mut fx = Fx::default();
        let mut ducked = Vec::new();
        for (c, was) in self.arena().map(|(c, ch)| (*c, ch.duck)).collect::<Vec<_>>() {
            if was > duck {
                self.mixer(Addr { channel: c, layer: None }, MixerProp::Duck, Some(duck), 300, &mut fx).expect("a channel");
                ducked.push((c, was, duck));
            }
        }
        fx.ev("TALK", json!({"screen": who, "channel": channel}));
        fx.audio.push(Audio::Talk { channel: Some(channel) });
        self.talk = Some(Talk { who: who.into(), channel, ducked });
        Ok(fx)
    }

    /// `who` no longer talks: the music comes back to where it was, but not where someone has set it since.
    pub fn talk_end(&mut self, who: &str) -> Fx {
        let mut fx = Fx::default();
        let Some(t) = self.talk.take_if(|t| t.who == who) else { return fx };
        for (c, was, duck) in t.ducked {
            if self.channels.get(&c).is_some_and(|ch| ch.duck == duck) {
                self.mixer(Addr { channel: c, layer: None }, MixerProp::Duck, Some(was), 800, &mut fx).expect("a channel");
            }
        }
        fx.ev("TALK", json!({"screen": null, "channel": t.channel}));
        fx.audio.push(Audio::Talk { channel: None });
        fx
    }

    /// The channel's duck as it is to be after a restart: nobody talks then.
    pub fn duck_kept(&self, channel: u32) -> f64 {
        let now = self.channels.get(&channel).map_or(1.0, |c| c.duck);
        self.talk.iter().flat_map(|t| &t.ducked).find(|(c, _, duck)| *c == channel && *duck == now).map_or(now, |(_, was, _)| *was)
    }

    /// The channel has an output that is `ok`, muted or not: its voices play on.
    pub fn output_up(&self, channel: u32) -> bool {
        self.channels.get(&channel).is_some_and(|c| c.outputs.iter().any(|o| o.state == "ok"))
    }

    /// `MIXER ch OUTPUT …` and `MIXER ch TEST`.
    fn output_op(&mut self, channel: u32, n: Option<usize>, op: OutputOp, now: u64, fx: &mut Fx) -> Result<Reply, u16> {
        let ch = self.channels.get_mut(&channel).ok_or(401u16)?;
        if let Some(n) = n {
            if n == 0 || n > ch.outputs.len() {
                return Err(403);
            }
        }
        let on = |b: bool| if b { "ON" } else { "OFF" };
        match (op, n) {
            (OutputOp::List, _) => Ok(Reply::List(
                ch.outputs
                    .iter()
                    .enumerate()
                    .map(|(i, o)| format!("{} {} {} MUTE {}", i + 1, crate::line::quote(&o.name), o.state, on(o.muted)))
                    .collect(),
            )),
            (OutputOp::Mute(None), Some(n)) => Ok(Reply::One(on(ch.outputs[n - 1].muted).into())),
            (OutputOp::Mute(Some(muted)), Some(n)) => {
                if ch.outputs[n - 1].muted != muted {
                    ch.outputs[n - 1].muted = muted;
                    fx.ev("OUTPUT", outputs_json(channel, ch));
                    fx.audio.push(Audio::Mute { channel, output: n, muted });
                    if channel == PFL {
                        fx.and(self.pfl_lost(now));
                    }
                }
                Ok(Reply::Ok)
            }
            (OutputOp::Test, output) => {
                // The tone is for checking the cable before the game, never over a song.
                if ch.lanes.values().any(|l| l.fg.as_ref().is_some_and(|f| f.run == Run::Running)) {
                    return Err(403);
                }
                fx.audio.push(Audio::Test { channel, output });
                Ok(Reply::Ok)
            }
            (OutputOp::Mute(_), None) => Err(402),
        }
    }

    /// What the audio engine needs to sound as the core says, after it lost its output: the playing lanes from
    /// where they are now, and the paused ones paused there. Covered lanes stay silent, and are started when their turn comes.
    pub fn replay(&mut self, channel: u32, now: u64) -> Vec<Audio> {
        for l in self.channels.get_mut(&channel).into_iter().flat_map(|c| c.lanes.values_mut()) {
            (l.ahead, l.no_ahead) = (None, false);
            // It comes back at its full level: its fade out begins anew.
            if let Some(f) = &mut l.fg {
                (f.pos, f.out, f.since, f.fading) = (f.position(now), 0, now, false);
                f.lost = !f.sounding();
            }
        }
        let Some(ch) = self.channels.get(&channel) else { return Vec::new() };
        let mut audio = Vec::new();
        for (n, l) in &ch.lanes {
            let Some(fg) = l.fg.as_ref().filter(|f| f.sounding()) else { continue };
            let lane = Addr { channel, layer: Some(*n) };
            let paused = fg.run == Run::Paused;
            audio.push(Audio::Start { lane, clip: fg.clip.clone(), from: fg.position(now), fade_in: if paused { 0 } else { FADE } });
            if paused {
                audio.push(Audio::Pause { lane, fade: 0 });
            }
        }
        audio
    }

    /// The lanes playing now and where they are, for `TIME` events.
    pub fn running(&self, now: u64) -> Vec<(Addr, u64)> {
        self.channels
            .iter()
            .flat_map(|(c, ch)| {
                ch.lanes.iter().filter_map(move |(n, l)| {
                    l.fg.as_ref().filter(|f| f.run == Run::Running).map(|f| (Addr { channel: *c, layer: Some(*n) }, f.position(now)))
                })
            })
            .collect()
    }

    /// What the sound has as the channel's master volume: its own and the master over all, whose gains multiply (#322); 0 when
    /// it is muted.
    pub fn out_level(&self, channel: u32, ms: u64) -> Audio {
        let ch = &self.channels[&channel];
        let level = if ch.muted {
            0.0
        } else if channel == PFL || self.main == 1.0 {
            ch.master
        } else {
            ch.curve.level(ch.curve.gain(ch.master) * ch.curve.gain(self.main))
        };
        Audio::Level { target: Addr { channel, layer: None }, prop: MixerProp::MasterVolume, level, ms }
    }

    fn mixer(&mut self, a: Addr, prop: MixerProp, level: Option<f64>, ms: u64, fx: &mut Fx) -> Result<Reply, u16> {
        let now_level = match prop {
            MixerProp::Volume => &mut self.lane(a)?.volume,
            MixerProp::Duck => &mut self.channels.get_mut(&a.channel).ok_or(401u16)?.duck,
            MixerProp::MasterVolume => &mut self.channels.get_mut(&a.channel).ok_or(401u16)?.master,
            MixerProp::Blend if self.in_arena(a.channel) => return Err(403),
            MixerProp::Blend => &mut self.channels.get_mut(&a.channel).ok_or(401u16)?.blend,
        };
        let Some(level) = level else { return Ok(Reply::One(format!("{:?}", *now_level))) };
        *now_level = level;
        let property = match prop {
            MixerProp::Duck => "DUCK",
            MixerProp::Volume => "VOLUME",
            MixerProp::MasterVolume => "MASTERVOLUME",
            MixerProp::Blend => "BLEND",
        };
        let mut body = json!({"channel": number(a.channel)});
        if a.layer.is_some() {
            body["layer"] = a.to_string().into();
        }
        body["property"] = property.into();
        body["level"] = level.into();
        body["duration"] = ms.into();
        fx.ev("MIXER", body);
        fx.audio.push(if prop == MixerProp::MasterVolume { self.out_level(a.channel, ms) } else { Audio::Level { target: a, prop, level, ms } });
        Ok(Reply::Ok)
    }

    /// The lanes that lane `a` is to hand over to and to start with it are others, and there.
    fn linked(&mut self, a: Addr, look: &crate::line::LaneLook) -> Result<(), u16> {
        for to in look.then.flatten().map(|t| t.lane).into_iter().chain(look.with.iter().flatten().copied()) {
            if to == a {
                return Err(403);
            }
            self.lane(to)?;
        }
        Ok(())
    }

    fn lane_event(a: Addr, l: &Lane, fx: &mut Fx) {
        let mut v =
            json!({"layer": a.to_string(), "name": l.name, "resume": l.resume, "auto": l.auto, "mix": l.mix, "loop": l.looping, "volume": l.volume});
        l.look_json(&mut v);
        fx.ev("LANE", v);
    }

    /// The hand-overs as the automation has them (#335), the lanes that are not in it have none.
    pub fn hand_overs(&mut self, are: &BTreeMap<Addr, Then>, now: u64) -> Fx {
        self.settled(now, |c| {
            let mut fx = Fx::default();
            for (n, ch) in c.channels.iter_mut() {
                for (layer, l) in ch.lanes.iter_mut() {
                    let a = Addr { channel: *n, layer: Some(*layer) };
                    let then = are.get(&a).copied();
                    if l.then != then {
                        l.then = then;
                        Core::lane_event(a, l, &mut fx);
                    }
                }
            }
            Some(fx)
        })
    }

    /// The songs whose end the automation has not been asked of, with how long is left: once each, about a minute ahead, as it
    /// takes that long to go over at the most. Those of `ends` whatever is left, as they end now.
    pub fn to_ask(&mut self, now: u64, ends: impl Fn(Addr, &str) -> bool) -> Vec<(Addr, String, u64)> {
        let mut out = Vec::new();
        for (n, ch) in self.channels.iter_mut().filter(|(n, _)| **n != PFL) {
            for (layer, l) in ch.lanes.iter_mut().filter(|(_, l)| !l.asked) {
                let a = Addr { channel: *n, layer: Some(*layer) };
                let Some(f) = l.fg.as_ref().filter(|f| f.run == Run::Running && !f.preview) else { continue };
                let left = f.length.saturating_sub(f.position(now));
                if ends(a, &f.clip) || left <= ASK + l.then.map_or(0, |t| t.ms()).max(crate::gametype::MAX_MIX) {
                    out.push((a, f.clip.clone(), left));
                    (l.asked, l.armed) = (true, None);
                }
            }
        }
        out
    }

    /// When lane `a`'s song ends, `then` takes over. False: another said so before.
    pub fn arm(&mut self, a: Addr, then: Then) -> Result<bool, u16> {
        self.lane(then.lane)?;
        let lane = self.lane(a)?;
        if then.lane == a || !lane.asked {
            return Err(403);
        }
        let first = lane.armed.is_none();
        lane.armed = lane.armed.or(Some(then));
        Ok(first)
    }

    /// The automation is another: it is asked again.
    pub fn ask_again(&mut self) {
        for l in self.channels.values_mut().flat_map(|c| c.lanes.values_mut()) {
            (l.asked, l.armed) = (false, None);
        }
    }

    fn lane_op(&mut self, op: &LaneOp, now: u64, fx: &mut Fx) -> Result<Reply, u16> {
        let lane_event = Core::lane_event;
        let on = |b: bool| if b { "ON" } else { "OFF" };
        // The headphones' player is no lane.
        if let LaneOp::Add { addr, .. } | LaneOp::Remove(addr) | LaneOp::Move(addr, _) | LaneOp::Set { addr, .. } = op {
            if addr.channel == PFL {
                return Err(403);
            }
        }
        match op {
            LaneOp::List(channel) => {
                if let Some(c) = channel {
                    self.channels.get(c).ok_or(401u16)?;
                }
                let mut lines = Vec::new();
                for (c, ch) in self.channels.iter().filter(|(c, _)| channel.map_or(**c != PFL, |w| w == **c)) {
                    for (n, l) in &ch.lanes {
                        let mut line = format!(
                            "{c}-{n} {} RESUME {} AUTO {} MIX {}{} LOOP {}",
                            crate::line::quote(&l.name),
                            on(l.resume),
                            on(l.auto),
                            l.mix,
                            if l.shape == Shape::Smooth { String::new() } else { format!(" {}", l.shape.name()) },
                            on(l.looping)
                        );
                        // The look only when set, so a plain lane's line stays as it was.
                        if let Some(c) = &l.color {
                            line += &format!(" COLOR {c}");
                        }
                        if let Some(i) = &l.icon {
                            line += &format!(" ICON {}", crate::line::quote(i));
                        }
                        if l.shuffle {
                            line += " SHUFFLE ON";
                        }
                        if l.hold {
                            line += " HOLD ON";
                        }
                        if let Some(t) = &l.then {
                            line += &match t.how {
                                How::Mix(ms) => format!(" THEN {} MIX {ms}", t.lane),
                                How::Beat(n) => format!(" THEN {} BEAT {n}", t.lane),
                            };
                        }
                        if !l.with.is_empty() {
                            line += " WITH";
                            l.with.iter().for_each(|w| line += &format!(" {w}"));
                        }
                        lines.push(line);
                    }
                }
                Ok(Reply::List(lines))
            }
            LaneOp::Add { addr, name, resume, auto, mix, looping, look } => {
                let name = Core::lane_name(name)?;
                let layer = addr.layer.expect("a lane");
                let ch = self.channels.get(&addr.channel).ok_or(401u16)?;
                if layer == 0 || ch.lanes.contains_key(&layer) {
                    return Err(403);
                }
                self.linked(*addr, look)?;
                let mut l =
                    Lane { auto: *auto, mix: mix.unwrap_or(if *auto { AUTO_MIX } else { 0 }), looping: *looping, ..Lane::new(&name, *resume) };
                l.set_look(look);
                lane_event(*addr, &l, fx);
                self.channels.get_mut(&addr.channel).ok_or(401u16)?.lanes.insert(layer, l);
                // The sound edge may still have the volume of a lane that was here before.
                fx.audio.push(Audio::Level { target: *addr, prop: MixerProp::Volume, level: 1.0, ms: 0 });
                fx.audio.extend(self.tell_ear());
                Ok(Reply::Ok)
            }
            LaneOp::Remove(addr) => {
                self.lane(*addr)?;
                if self.playing().contains(addr) {
                    return Err(403);
                }
                if self.held(*addr) {
                    self.end(*addr, "STOPPED", 0, fx);
                }
                self.set_pfl(*addr, false, fx);
                self.channels.get_mut(&addr.channel).expect("channel").lanes.remove(&addr.layer.expect("a lane"));
                fx.audio.extend(self.tell_ear());
                if self.hot == Some(*addr) {
                    self.hot = None;
                }
                fx.ev("LANE", json!({"layer": addr.to_string(), "removed": true}));
                for a in self.drop_links() {
                    lane_event(a, self.lane(a)?, fx);
                }
                self.resume_covered(addr.channel, now, fx);
                Ok(Reply::Ok)
            }
            // The hub gives the screens the whole state after it: the lane goes with its songs, its points and its level.
            LaneOp::Move(from, to) => {
                self.lane(*from)?;
                let there = self.channels.get(&to.channel).filter(|_| to.channel != PFL).ok_or(401u16)?;
                let (layer, taken) = (to.layer.expect("a lane"), |n: u32| there.lanes.contains_key(&n));
                if from == to {
                    return Ok(Reply::Ok);
                }
                if layer == 0 || taken(layer) || self.playing().contains(from) {
                    return Err(403);
                }
                if self.held(*from) {
                    self.end(*from, "STOPPED", 0, fx);
                }
                let pfl = self.pfl.contains(from);
                self.set_pfl(*from, false, fx);
                let lane = self.channels.get_mut(&from.channel).expect("channel").lanes.remove(&from.layer.expect("a lane")).expect("lane");
                fx.audio.push(Audio::Level { target: *to, prop: MixerProp::Volume, level: lane.volume, ms: 0 });
                self.channels.get_mut(&to.channel).expect("channel").lanes.insert(layer, lane);
                self.set_pfl(*to, pfl, fx);
                if self.hot == Some(*from) {
                    self.hot = Some(*to);
                }
                for l in self.channels.values_mut().flat_map(|ch| ch.lanes.values_mut()) {
                    for t in [&mut l.then, &mut l.armed].into_iter().flatten().filter(|t| t.lane == *from) {
                        t.lane = *to;
                    }
                    l.with.iter_mut().filter(|w| **w == *from).for_each(|w| *w = *to);
                }
                Ok(Reply::Ok)
            }
            LaneOp::Set { addr, name, resume, auto, mix, looping, look } => {
                let name = name.as_deref().map(Core::lane_name).transpose()?;
                self.lane(*addr)?;
                self.linked(*addr, look)?;
                let lane = self.lane(*addr)?;
                let looks = |l: &Lane| {
                    let more = (l.then, l.with.clone(), l.shape);
                    (l.name.clone(), l.resume, l.auto, l.mix, l.looping, l.color.clone(), l.icon.clone(), l.shuffle, l.hold, more)
                };
                let before = looks(lane);
                lane.set_look(look);
                if let Some(n) = name {
                    lane.name = n;
                }
                if let Some(r) = resume {
                    lane.resume = *r;
                }
                if let Some(x) = auto {
                    lane.auto = *x;
                }
                if let Some(m) = mix {
                    lane.mix = *m;
                }
                if let Some(x) = looping {
                    lane.looping = *x;
                }
                if looks(lane) != before {
                    lane_event(*addr, lane, fx);
                }
                // SHUFFLE turned on: what waits comes in a random order from now; the plan stays. Off: the plan goes on from
                // the next song.
                if lane.shuffle && !before.7 {
                    lane.mark_places();
                    self.shuffle_waiting(*addr, fx);
                    self.waiting_event(*addr, fx);
                    self.loadbg_event(*addr, fx);
                } else if before.7 && !lane.shuffle {
                    lane.mark_places();
                    let next = lane.bg.iter().chain(&lane.waiting).nth(lane.rest()).and_then(|c| c.place);
                    self.follow_plan(*addr, next, false, fx);
                    self.waiting_event(*addr, fx);
                    self.loadbg_event(*addr, fx);
                }
                // LOOP turned on for a lane that has played everything: it starts over now.
                self.wrap(*addr, fx);
                Ok(Reply::Ok)
            }
        }
    }

    fn lane_json(&self, a: Addr, l: &Lane, now: u64) -> Value {
        let fg = |want: bool| {
            l.fg.as_ref().filter(|f| f.sounding() == want).map(|f| {
                let mut v = json!({"clip": f.clip, "position": f.position(now), "length": f.length, "paused": f.run != Run::Running});
                if f.waits(now) > 0 {
                    v["in"] = f.waits(now).into(); // as in PLAY: it is at `position` until then
                }
                if f.alongside {
                    v["alongside"] = true.into();
                }
                if f.preview {
                    v["preview"] = true.into();
                }
                if f.once {
                    v["once"] = true.into();
                }
                if let Some(c) = &f.cue {
                    c.piece_json(&mut v); // so that a screen can show the whole mix (#98)
                }
                v
            })
        };
        let mut v = json!({
            "name": l.name,
            "resume": l.resume,
            "auto": l.auto,
            "mix": l.mix,
            "loop": l.looping,
            "volume": l.volume,
            "foreground": fg(true),
            "suspended": fg(false),
            "background": l.bg.as_ref().map(|c| {
                let mut b = json!({"clip": c.clip, "seek": c.seek, "length": self.known(&c.clip).ok().map(|i| i.length), "hot": !streams(&c.clip) || self.hot == Some(a)});
                c.piece_json(&mut b);
                self.mark(&mut b, &c.clip);
                b
            }),
            "waiting": self.waiting_json(&l.waiting),
            "played": played_json(&l.played),
            "starts": l.starts,
            "ends": l.ends,
        });
        v["time"] = self.time_json(l, now);
        if let Some(d) = l.due {
            v["delay"] = d.at.map(|at| at.saturating_sub(now)).into();
        }
        if let Some(c) = self.coming.as_ref().filter(|c| c.lane == a) {
            v["coming"] = c.clip.as_str().into(); // a press waits for it to sound (#418)
        }
        l.look_json(&mut v);
        v
    }

    /// Some lane has this song.
    pub fn on_a_lane(&self, clip: &str) -> bool {
        let of = |l: &Lane| l.bg.iter().chain(&l.waiting).chain(&l.played).any(|c| c.clip == clip) || l.fg.as_ref().is_some_and(|f| f.clip == clip);
        self.channels.values().any(|ch| ch.lanes.values().any(of))
    }

    /// How long a lane is and how much of it is left (#135), ms. `total`: every song of its plan with the part it plays,
    /// crossfades counted once and pauses added, in the plan's order, so that SHUFFLE does not change it. `left`: from where
    /// it is, or from its next press when it does not play; null on a lane that loops. `"about": true` when a song's length
    /// is not known. A song whose file is gone does not play, and is not counted.
    fn time_json(&self, l: &Lane, now: u64) -> Value {
        // A song's part: how long it plays, and where in the song it ends; None when its file is gone.
        let mut about = false;
        let mut part = |c: &Cue| {
            let file = self.known(&c.clip).ok().map(|i| i.length);
            let end = c.piece.length.map(|n| c.seek + n).or(l.ends.get(&c.clip).copied());
            let end = end.map(|e| file.map_or(e, |f| e.min(f))).or(file);
            if self.gone(&c.clip) {
                return None;
            }
            about |= end.is_none();
            let end = end.unwrap_or(c.seek + LENGTH_GUESS);
            Some((end.saturating_sub(c.seek), end))
        };
        // Adds the song `c` after one that has `was` left to play and ends there: over its crossfade, or after its pause.
        let add = |sum: u64, was: Option<(u64, u64)>, c: &Cue, plays: u64| {
            let (mix, delay) = match was {
                Some(_) if c.piece.auto => (c.mix.unwrap_or(0), c.piece.delay.unwrap_or(0)),
                Some(_) if l.auto => (l.mix, 0),
                _ => (0, 0),
            };
            let fade = if delay > 0 { 0 } else { was.map_or(0, |(left, end)| mix.min(end / 2).min(left)) };
            sum + delay + plays - fade.min(plays)
        };
        let fg = l.fg.as_ref().filter(|f| !f.preview);
        let next = || l.bg.iter().chain(&l.waiting);

        let mut plan: Vec<Cue> = l.played.iter().rev().cloned().chain(fg.filter(|f| !f.once).map(Fg::played)).chain(next().cloned()).collect();
        if plan.iter().all(|c| c.place.is_some()) {
            plan.sort_by_key(|c| c.place);
        }
        let (mut total, mut was) = (0, None);
        for c in &plan {
            if let Some(p) = part(c) {
                (total, was) = (add(total, was, c, p.0), Some(p));
            }
        }

        let mut was = fg.map(|f| (f.length.saturating_sub(f.position(now)), f.length));
        let mut left = was.map_or(0, |w| w.0);
        // In the pause before the next song: what is left of it.
        if let (None, Some(d), Some(c)) = (fg, l.due, &l.bg) {
            left = d.at.map_or(c.piece.delay.unwrap_or(0), |at| at.saturating_sub(now));
        }
        for c in next() {
            if let Some(p) = part(c) {
                (left, was) = (add(left, was, c, p.0), Some(p));
            }
        }
        let mut v = json!({"total": total, "left": (!l.looping).then_some(left)});
        if about {
            v["about"] = true.into();
        }
        v
    }

    fn channel_json(&self, c: u32, ch: &Channel, now: u64) -> Value {
        let layers: Map<String, Value> =
            ch.lanes.iter().map(|(n, l)| (n.to_string(), self.lane_json(Addr { channel: c, layer: Some(*n) }, l, now))).collect();
        let mut v = json!({"mastervolume": ch.master, "duck": ch.duck, "curve": ch.curve.name(), "loudness": ch.loudness, "layers": layers});
        if c != PFL {
            let name = ch.name.clone().map(Message::from).unwrap_or_else(|| msg!("channel.unnamed", channel = c));
            name.put("name", v.as_object_mut().expect("an object"));
            v["muted"] = ch.muted.into();
        }
        if !ch.outputs.is_empty() {
            let o = outputs_json(c, ch);
            v["output"] = output_brief(&o);
            v["outputs"] = o["outputs"].clone();
        }
        v
    }

    /// Whether a clip cannot play for want of its file: it went away, or this server never had it (a session or a game type
    /// from another computer). A streaming track has no file.
    fn gone(&self, clip: &str) -> bool {
        self.missing.contains(clip)
            || self.reading.is_none() && !is_spotify(clip) && !self.media.contains_key(clip) && !self.remotes.contains_key(clip)
    }

    /// `"missing": true` on a cue whose file is gone, `"unmatched": true` on a venue's song that cannot be heard here; nothing otherwise, so the usual JSON stays as it was.
    fn mark(&self, body: &mut Value, clip: &str) {
        if self.gone(clip) {
            body["missing"] = true.into();
        } else if self.remotes.contains_key(clip) && !self.media.contains_key(clip) {
            body["unmatched"] = true.into(); // a venue's song with no Spotify track to hear it by
        }
    }

    fn waiting_json(&self, q: &VecDeque<Cue>) -> Value {
        q.iter()
            .map(|c| {
                let mut b = json!({"clip": c.clip, "seek": c.seek});
                c.piece_json(&mut b);
                self.mark(&mut b, &c.clip);
                b
            })
            .collect()
    }

    /// The media scanner saw the folder change: the index follows, a `MEDIA` event tells the screens, and lanes
    /// holding a clip that was renamed, went missing or came back send `LOADBG` and `WAITING` again.
    pub fn media_changed(&mut self, ch: &MediaChange) -> Fx {
        let mut fx = Fx::default();
        if ch.is_empty() {
            return fx;
        }
        media_event(ch, &mut fx);
        self.take_in(ch, false, &mut fx);
        fx
    }

    /// The first look at the media folder is over: what it found, and the songs in the lanes that are not there are missing.
    pub fn media_read(&mut self, ch: &MediaChange) -> Fx {
        self.reading = None;
        let mut fx = Fx::default();
        fx.ev("READING", json!({"read": null}));
        if !ch.is_empty() {
            media_event(ch, &mut fx);
        }
        self.take_in(ch, true, &mut fx);
        fx
    }

    /// The index follows the folder, and the screens of the lanes with those songs hear of it; `first`: also of those not there.
    fn take_in(&mut self, ch: &MediaChange, first: bool, fx: &mut Fx) {
        let mut touched = BTreeSet::new();
        for (old, new) in &ch.renamed {
            self.rename_clip(old, new);
            fx.audio.push(Audio::Rename { clip: old.clone(), to: new.clone() });
            touched.insert(new.clone());
        }
        for (clip, info) in &ch.added {
            self.renamed.remove(clip); // a file has that name now
            let new = self.media.insert(clip.clone(), info.clone()).is_none();
            if self.missing.remove(clip) || new {
                touched.insert(clip.clone());
            }
        }
        for clip in &ch.removed {
            self.clip_missing(clip);
            touched.insert(clip.clone());
        }
        self.tell_lanes(|c| touched.contains(&c.clip) || first && self.gone(&c.clip), fx);
    }

    /// `LOADBG` and `WAITING` again for the lanes with a song that is news.
    fn tell_lanes(&self, news: impl Fn(&Cue) -> bool, fx: &mut Fx) {
        for (c, ch) in &self.channels {
            for (n, l) in &ch.lanes {
                let a = Addr { channel: *c, layer: Some(*n) };
                if l.bg.as_ref().is_some_and(&news) {
                    self.loadbg_event(a, fx);
                }
                if l.waiting.iter().chain(&l.played).any(&news) {
                    self.waiting_event(a, fx);
                }
            }
        }
    }

    /// A file was renamed or moved: the clip takes the new name, and so does every lane that holds it (playing,
    /// cued, waiting or played). A clip that was missing is found again.
    pub fn rename_clip(&mut self, old: &str, new: &str) {
        if let Some(info) = self.media.remove(old) {
            self.media.insert(new.into(), info);
        }
        self.renamed.values_mut().filter(|n| *n == old).for_each(|n| *n = new.into());
        self.renamed.insert(old.into(), new.into());
        self.renamed.remove(new);
        if let Some(g) = self.gains.remove(old) {
            self.gains.insert(new.into(), g);
        }
        if let Some(l) = self.levels.remove(old) {
            self.levels.insert(new.into(), l);
        }
        if self.check.remove(old) {
            self.check.insert(new.into());
        }
        if self.missing.remove(old) {
            self.missing.remove(new);
        }
        // The song's in and out points go with it.
        if let Some(p) = self.points.remove(old) {
            self.points.insert(new.into(), p);
        }
        if let Some(s) = self.sponsors.remove(old) {
            self.sponsors.insert(new.into(), s);
        }
        let follow = |clip: &mut String| {
            if clip == old {
                *clip = new.into();
            }
        };
        for l in self.channels.values_mut().flat_map(|c| c.lanes.values_mut()) {
            if let Some(f) = &mut l.fg {
                follow(&mut f.clip);
            }
            for q in l.bg.iter_mut().chain(&mut l.waiting).chain(&mut l.played).chain(&mut l.trial) {
                follow(&mut q.clip);
            }
            // The start point goes with the song.
            if let Some(ms) = l.starts.remove(old) {
                l.starts.insert(new.into(), ms);
            }
            if let Some(ms) = l.ends.remove(old) {
                l.ends.insert(new.into(), ms);
            }
        }
    }

    /// What the song saved as `clip` is called now, when its file was renamed since and no other has the name.
    pub fn renamed(&self, clip: &str) -> Option<&String> {
        self.renamed.get(clip).filter(|_| !self.media.contains_key(clip))
    }

    /// A file is gone: the clip leaves the index (CLS, CINF), and lanes that hold it report it missing. Playing
    /// it answers 404; a song already playing is left to the audio engine.
    pub fn clip_missing(&mut self, clip: &str) {
        if self.media.remove(clip).is_some() {
            self.missing.insert(clip.into());
        }
    }

    /// The headphones: their outputs, level and blend, the lanes and the channels that are in them, and their player as a lane's JSON.
    fn pfl_json(&self, now: u64) -> Option<Value> {
        let ch = self.channels.get(&PFL)?;
        let mut all = self.channel_json(PFL, ch, now);
        let mut v = json!({"mastervolume": ch.master, "blend": ch.blend, "lanes": self.pfl.iter().map(Addr::to_string).collect::<Vec<_>>(), "channels": self.pfl_channels});
        v["player"] = all["layers"]["1"].take();
        for k in ["output", "outputs"] {
            if !all[k].is_null() {
                v[k] = all[k].take();
            }
        }
        Some(v)
    }

    /// The state for SUBSCRIBE and INFO: everything, a channel or a lane.
    pub fn info(&self, a: Option<Addr>, now: u64) -> Result<Value, u16> {
        match a {
            None => {
                let chans: Map<String, Value> = self.arena().map(|(c, ch)| (c.to_string(), self.channel_json(*c, ch, now))).collect();
                {
                    let points: Map<String, Value> = self.points.iter().map(|(c, p)| (c.clone(), p.json())).collect();
                    let mut v = json!({"channels": chans, "master": {"volume": self.main}, "points": points, "gains": self.gains, "levels": self.levels, "sponsors": self.sponsors});
                    if let Some(pfl) = self.pfl_json(now) {
                        v["pfl"] = pfl;
                    }
                    if let Some(t) = &self.talk {
                        v["talking"] = json!({"screen": t.who, "channel": t.channel});
                    }
                    if !self.venues.lists.is_empty() {
                        v["venues"] = self.venues.json().into();
                    }
                    v["transition"] = self.transition_json();
                    if let Some(s) = &self.sport {
                        v["sport"] = s.clone().into();
                    }
                    if let Some((n, of)) = self.measured {
                        v["loudness"] = json!({"measured": n, "of": of});
                    }
                    if let Some((n, of)) = self.reading {
                        v["reading"] = json!({"read": n, "of": of});
                    }
                    Ok(v)
                }
            }
            Some(Addr { channel: PFL, .. }) => self.pfl_json(now).ok_or(401),
            Some(Addr { channel, layer: None }) => {
                let ch = self.channels.get(&channel).ok_or(401u16)?;
                Ok(self.channel_json(channel, ch, now))
            }
            Some(a @ Addr { channel, layer: Some(l) }) => {
                let lane = self.channels.get(&channel).and_then(|c| c.lanes.get(&l)).ok_or(401u16)?;
                Ok(self.lane_json(a, lane, now))
            }
        }
    }
}

/// The body of `OUTPUT`: each output, and the channel as a whole in `output` and `error` (as before #58): `ok`
/// while an unmuted output is `ok` (the channel is heard), else the state of its unmuted outputs (`lost` before
/// `missing` before `off`), or `muted` when every output is muted.
fn outputs_json(channel: u32, ch: &Channel) -> Value {
    let outputs: Vec<Value> = ch
        .outputs
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let mut v = json!({"output": i + 1, "name": o.name, "state": o.state, "muted": o.muted, "error": null});
            put_error(&o.error, &mut v);
            if o.network {
                v["network"] = true.into();
            }
            if o.dropouts > 0 {
                v["dropouts"] = o.dropouts.into();
            }
            v
        })
        .collect();
    let heard: Vec<&OutputState> = ch.outputs.iter().filter(|o| !o.muted).collect();
    let rank = |s: &str| ["ok", "lost", "missing", "off"].iter().position(|x| *x == s).unwrap_or(4);
    let (state, error) = match heard.iter().min_by_key(|o| rank(&o.state)) {
        None => ("muted".to_string(), None),
        Some(o) if o.state == "ok" => ("ok".into(), None),
        Some(o) => {
            let error =
                o.error.as_ref().map(|e| if ch.outputs.len() > 1 { msg!("output.which", name = o.name.clone(), why = e.clone()) } else { e.clone() });
            (o.state.clone(), error)
        }
    };
    let mut v = json!({"channel": number(channel), "output": state, "error": null, "outputs": outputs});
    put_error(&error, &mut v);
    v
}

/// A channel's output in the state, from what `OUTPUT` says of it: how it is, and why with the message's ID.
pub fn output_brief(o: &Value) -> Value {
    let mut v = json!({"state": o["output"], "error": o["error"]});
    for k in ["error_id", "error_values"].iter().filter(|k| !o[**k].is_null()) {
        v[*k] = o[*k].clone();
    }
    v
}

fn put_error(e: &Option<Message>, to: &mut Value) {
    if let (Some(e), Some(to)) = (e, to.as_object_mut()) {
        e.put("error", to);
    }
}

/// A channel in an event: its number, or the headphones' name.
fn number(channel: u32) -> Value {
    if channel == PFL { "PFL".into() } else { channel.into() }
}

fn media_event(ch: &MediaChange, fx: &mut Fx) {
    fx.ev(
        "MEDIA",
        json!({
            "added": ch.added.iter().map(|(c, _)| c).collect::<Vec<_>>(),
            "removed": ch.removed,
            "renamed": ch.renamed.iter().map(|(from, to)| json!({"from": from, "to": to})).collect::<Vec<_>>(),
        }),
    );
}

fn played_json(h: &[Cue]) -> Value {
    h.iter()
        .map(|c| {
            let mut v = json!({"clip": c.clip});
            c.piece_json(&mut v);
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> Core {
        let mut c = crate::script::standard();
        for (n, len) in [("goals/a", 100_000), ("goals/b", 90_000), ("pause/p", 200_000)] {
            c.media.insert(n.into(), ClipInfo { length: len, title: None, artist: None, art: None, ..Default::default() });
        }
        c
    }
    fn at(layer: u32) -> Addr {
        Addr { channel: 1, layer: Some(layer) }
    }
    fn names(fx: &Fx) -> Vec<&str> {
        fx.events.iter().map(|e| e.name).collect()
    }
    fn play(clip: &str, layer: u32) -> Command {
        Command::Play { addr: at(layer), clip: Some(clip.into()), seek: None, mix: None, preview: false, once: false, shape: None, transition: None }
    }
    fn press(layer: u32) -> Command {
        Command::Play { addr: at(layer), clip: None, seek: None, mix: None, preview: false, once: false, shape: None, transition: None }
    }
    fn load(clip: &str, layer: u32) -> Command {
        Command::LoadBg { addr: at(layer), clip: clip.into(), seek: None, mix: None, at: None, replace: false, piece: Default::default() }
    }
    fn stop(layer: u32, mix: u64) -> Command {
        Command::Stop { addr: at(layer), mix: Some(mix), shape: None }
    }
    fn set_auto(layer: u32, auto: bool, mix: Option<u64>) -> Command {
        Command::Lane(LaneOp::Set { addr: at(layer), name: None, resume: None, auto: Some(auto), mix, looping: None, look: Default::default() })
    }
    fn set_loop(layer: u32, on: bool) -> Command {
        Command::Lane(LaneOp::Set { addr: at(layer), name: None, resume: None, auto: None, mix: None, looping: Some(on), look: Default::default() })
    }
    /// The lane's list: the cue, then the waiting ones.
    fn list(c: &Core, layer: u32) -> Vec<String> {
        let l = &c.channels[&1].lanes[&layer];
        l.bg.iter().chain(&l.waiting).map(|q| q.clip.clone()).collect()
    }

    /// Requirements: RP-152.
    #[test]
    fn gaps_of_an_output_are_counted() {
        let mut c = core();
        c.set_outputs(1, vec![OutputState::new("usb", false), OutputState::new("jack", true)]);
        assert!(outputs_json(1, &c.channels[&1])["outputs"][0].get("dropouts").is_none());
        assert_eq!(c.dropouts(1, 1, 1).events[0].body["outputs"][0]["dropouts"], 1);
        c.dropouts(1, 1, 2);
        c.set_output(1, 1, "lost", None, None, 0);
        let v = outputs_json(1, &c.channels[&1]);
        assert_eq!((&v["outputs"][0]["dropouts"], v["outputs"][1].get("dropouts")), (&json!(3), None), "kept when it is lost");
        assert!(c.dropouts(1, 9, 1).events.is_empty() && c.dropouts(1, 0, 1).events.is_empty());
    }

    /// Requirements: RP-02, RP-03.
    #[test]
    fn a_goal_covers_the_pause_music_and_it_comes_back() {
        let mut c = core();
        c.apply(&play("pause/p", 20), 0).unwrap();
        let (_, fx) = c.apply(&play("goals/a", 60), 5_000).unwrap();
        assert_eq!(names(&fx), ["SUSPEND", "PLAY"]);
        assert!(fx.audio.contains(&Audio::Pause { lane: at(20), fade: FADE }));
        let fx = c.tick(105_000);
        assert_eq!(names(&fx), ["END", "WAITING", "RESUME"]);
        assert_eq!(fx.events[2].body["position"], 5_000 + FADE, "the break music comes back where it fell silent");
        assert_eq!(c.running(106_000), [(at(20), 6_000 + FADE)]);
    }

    /// Requirements: RP-02.
    #[test]
    fn starting_a_lower_lane_ends_the_ones_above() {
        let mut c = core();
        c.apply(&play("goals/a", 60), 0).unwrap();
        let (_, fx) = c.apply(&play("pause/p", 20), 1_000).unwrap();
        assert_eq!(names(&fx), ["END", "WAITING", "PLAY"]);
        assert_eq!(fx.events[0].body["reason"], "REPLACED");
    }

    /// Requirements: RP-02.
    #[test]
    fn lanes_that_end_when_covered_act_as_equals() {
        let mut c = core();
        c.apply(&play("goals/a", 40), 0).unwrap();
        let (_, fx) = c.apply(&play("goals/b", 60), 1_000).unwrap();
        assert_eq!(names(&fx), ["END", "WAITING", "PLAY"], "the penalty song ends under the goal song");
        assert!(c.running(2_000).iter().all(|(a, _)| a.layer == Some(60)));
    }

    /// Requirements: RP-05.
    #[test]
    fn stop_music_bottom_up_over_a_goal_resumes_nothing() {
        let mut c = core();
        c.apply(&play("pause/p", 20), 0).unwrap();
        c.apply(&play("goals/a", 60), 1_000).unwrap();
        // The screen's Stop music: each sounding or covered lane, lowest layer first.
        let (_, fx) = c.apply(&stop(20, 800), 2_000).unwrap();
        assert_eq!(
            names(&fx),
            ["END", "WAITING", "LOADBG", "WAITING"],
            "the covered break music goes (its LOOP cues it again); the goal song plays on"
        );
        let (_, fx) = c.apply(&stop(60, 800), 2_000).unwrap();
        assert_eq!(names(&fx), ["END", "WAITING"], "nothing comes back");
        assert!(c.running(3_000).is_empty());
        // Top down, the covered lane would come back for a moment: why the order matters.
        let mut c = core();
        c.apply(&play("pause/p", 20), 0).unwrap();
        c.apply(&play("goals/a", 60), 1_000).unwrap();
        assert!(names(&c.apply(&stop(60, 800), 2_000).unwrap().1).contains(&"RESUME"));
    }

    /// Requirements: RP-148.
    #[test]
    fn the_last_stop_hurries_what_fades_out() {
        let hush = |fx: &Fx| fx.audio.iter().find_map(|a| if let Audio::Hush { fade } = a { Some(*fade) } else { None });
        let mut c = core();
        c.apply(&play("pause/p", 20), 0).unwrap();
        c.apply(&play("goals/a", 60), 1_000).unwrap();
        assert_eq!(hush(&c.apply(&stop(20, 0), 2_000).unwrap().1), None, "the goal song plays on");
        assert_eq!(hush(&c.apply(&stop(60, 800), 2_000).unwrap().1), Some(800));
        let (_, fx) = c.apply(&stop(20, 0), 2_100).unwrap();
        assert_eq!(hush(&fx), Some(0), "Stop now while nothing but the fade is heard");
        assert_eq!(names(&fx), ["HUSH"], "the shortcut that shows the fading song is told");
        assert!(c.apply(&stop(20, 0), 2_200).unwrap().1.events.is_empty(), "nothing is heard any more: nothing to tell");
        // The covered song comes back: something plays.
        c.apply(&play("pause/p", 20), 3_000).unwrap();
        c.apply(&play("goals/a", 60), 4_000).unwrap();
        assert_eq!(hush(&c.apply(&stop(60, 0), 5_000).unwrap().1), None);
        c.apply(&stop(20, 5_000), 6_000).unwrap();
        // A sound effect let go of leaves the song's long fade alone; Stop now does not.
        run(&mut c, "LANE MOVE 1-40 2-40", 6_050).unwrap();
        assert_eq!(hush(&run(&mut c, "STOP 2-40 MIX 800", 6_100).unwrap()), None);
        assert_eq!(hush(&run(&mut c, "STOP 2-40 MIX 0", 6_100).unwrap()), Some(0));
    }

    /// Requirements: RP-13.
    #[test]
    fn a_lane_moves_to_another_group_with_all_it_holds() {
        let mut c = core();
        let to = Addr { channel: 2, layer: Some(40) };
        for l in
            ["LOADBG 1-40 goals/a", "LOADBG 1-40 goals/b", "MIXER 1-40 VOLUME 0.5", "LANE SET 1-60 THEN 1-40 MIX 2000", "LANE SET 1-20 WITH 1-40"]
        {
            run(&mut c, l, 0).unwrap();
        }
        run(&mut c, "PLAY 1-40", 0).unwrap();
        assert_eq!(run(&mut c, "LANE MOVE 1-40 2-40", 0).unwrap_err(), 403, "not while it plays");
        run(&mut c, "STOP 1-40", 0).unwrap();
        let fx = run(&mut c, "LANE MOVE 1-40 2-40", 1_000).unwrap();
        assert!(fx.audio.contains(&Audio::Level { target: to, prop: MixerProp::Volume, level: 0.5, ms: 0 }));
        assert_eq!(c.lane(at(40)).unwrap_err(), 401);
        let l = c.lane(to).unwrap();
        assert_eq!((l.name.as_str(), l.bg.as_ref().unwrap().clip.as_str(), l.played.len(), l.volume), ("Penalty", "goals/b", 1, 0.5));
        assert_eq!(c.lane(at(60)).unwrap().then.unwrap().lane, to, "who hands over to it still does");
        assert_eq!(c.lane(at(20)).unwrap().with, [to]);
        assert_eq!(run(&mut c, "LANE MOVE 2-40 1-60", 0).unwrap_err(), 403, "the place is taken");
        assert_eq!(run(&mut c, "LANE MOVE 2-40 9-10", 0).unwrap_err(), 401, "no such channel");
        // the two groups play together
        run(&mut c, "LOADBG 1-60 goals/a", 2_000).unwrap();
        run(&mut c, "PLAY 1-60", 2_000).unwrap();
        run(&mut c, "PLAY 2-40", 2_000).unwrap();
        assert_eq!(c.running(2_000).len(), 2);
        assert_eq!(c.info(None, 0).unwrap()["channels"]["2"]["name"], "Channel 2", "one without a name of its own");
    }

    /// Requirements: RP-06.
    #[test]
    fn loadbg_adds_to_the_lane_in_order_and_at_n() {
        let mut c = core();
        let (_, fx) = c.apply(&load("goals/a", 60), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG"], "the first is the cue");
        let (_, fx) = c.apply(&load("goals/b", 60), 0).unwrap();
        assert_eq!(names(&fx), ["WAITING"], "the next waits behind it");
        assert_eq!(fx.events[0].body["waiting"], json!([{"clip": "goals/b", "seek": 0}]));
        c.apply(&load("pause/p", 60), 0).unwrap();
        assert_eq!(list(&c, 60), ["goals/a", "goals/b", "pause/p"]);
        let at_n = |clip: &str, n, replace| Command::LoadBg {
            addr: at(60),
            clip: clip.into(),
            seek: None,
            mix: None,
            at: Some(n),
            replace,
            piece: Default::default(),
        };
        c.apply(&at_n("pause/p", 2, false), 0).unwrap();
        assert_eq!(list(&c, 60), ["goals/a", "pause/p", "goals/b", "pause/p"]);
        let (_, fx) = c.apply(&at_n("goals/b", 1, false), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG", "WAITING"], "AT 1 is a new cue");
        assert_eq!(list(&c, 60), ["goals/b", "goals/a", "pause/p", "goals/b", "pause/p"]);
        c.apply(&at_n("goals/a", 6, false), 0).unwrap();
        assert_eq!(c.apply(&at_n("goals/a", 8, false), 0).unwrap_err(), 403, "past one after the end");
        assert_eq!(c.apply(&at_n("goals/a", 0, false), 0).unwrap_err(), 403);
        // REPLACE takes the place of the cue, as LOADBG does in CasparCG; with AT, of entry n.
        let replace =
            Command::LoadBg { addr: at(60), clip: "pause/p".into(), seek: None, mix: None, at: None, replace: true, piece: Default::default() };
        let (_, fx) = c.apply(&replace, 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG"]);
        assert_eq!(list(&c, 60), ["pause/p", "goals/a", "pause/p", "goals/b", "pause/p", "goals/a"]);
        c.apply(&at_n("goals/b", 2, true), 0).unwrap();
        assert_eq!(list(&c, 60)[..3], ["pause/p", "goals/b", "pause/p"]);
        assert_eq!(c.apply(&at_n("goals/b", 7, true), 0).unwrap_err(), 403, "no entry 7 to replace");
        assert_eq!(c.apply(&load("nope", 60), 0).unwrap_err(), 404);
        // A move is CLEAR n and LOADBG AT m.
        c.apply(&Command::Clear(at(60), Some(4)), 0).unwrap();
        c.apply(&at_n("goals/b", 1, false), 0).unwrap();
        assert_eq!(list(&c, 60), ["goals/b", "pause/p", "goals/b", "pause/p", "pause/p", "goals/a"]);
    }

    /// Requirements: RP-08.
    #[test]
    fn clear_n_removes_entry_n() {
        let mut c = core();
        for clip in ["goals/a", "goals/b", "pause/p"] {
            c.apply(&load(clip, 60), 0).unwrap();
        }
        let (_, fx) = c.apply(&Command::Clear(at(60), Some(2)), 0).unwrap();
        assert_eq!(names(&fx), ["WAITING"]);
        assert_eq!(list(&c, 60), ["goals/a", "pause/p"]);
        let (_, fx) = c.apply(&Command::Clear(at(60), Some(1)), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG", "WAITING"], "the next moves up to the cue");
        assert_eq!(fx.events[0].body["clip"], "pause/p");
        assert_eq!(c.apply(&Command::Clear(at(60), Some(2)), 0).unwrap_err(), 403);
        assert_eq!(c.apply(&Command::Clear(at(60), Some(0)), 0).unwrap_err(), 403);
        let (_, fx) = c.apply(&Command::Clear(at(60), Some(1)), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG"]);
        assert_eq!(fx.events[0].body["clip"], Value::Null);
        // It leaves a playing song alone.
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/b", 60), 0).unwrap();
        c.apply(&press(60), 0).unwrap();
        c.apply(&Command::Clear(at(60), Some(1)), 0).unwrap();
        assert_eq!(c.running(1_000), [(at(60), 1_000)]);
        assert!(list(&c, 60).is_empty());
    }

    /// Requirements: RP-09.
    #[test]
    fn move_takes_an_entry_elsewhere_in_one_step() {
        let mut c = core();
        for clip in ["goals/a", "goals/b", "pause/p"] {
            c.apply(&load(clip, 60), 0).unwrap();
        }
        let mv = |from, to| Command::Move { addr: at(60), from, to, count: 1, into: None };
        let (_, fx) = c.apply(&mv(3, 1), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG", "WAITING"], "to 1: the next one played");
        assert_eq!(fx.events[0].body["clip"], "pause/p");
        assert_eq!(list(&c, 60), ["pause/p", "goals/a", "goals/b"]);
        c.apply(&mv(1, 3), 0).unwrap();
        assert_eq!(list(&c, 60), ["goals/a", "goals/b", "pause/p"], "the cue moved away; the next moves up");
        let (_, fx) = c.apply(&mv(2, 3), 0).unwrap();
        assert_eq!(names(&fx), ["WAITING"]);
        assert!(c.apply(&mv(2, 2), 0).unwrap().1.events.is_empty(), "no news");
        for (from, to) in [(0, 1), (4, 1), (1, 4), (1, 0)] {
            assert_eq!(c.apply(&mv(from, to), 0).unwrap_err(), 403, "{from} {to}");
        }
        assert_eq!(c.apply(&Command::Move { addr: Addr { channel: 1, layer: Some(99) }, from: 1, to: 1, count: 1, into: None }, 0).unwrap_err(), 401);
    }

    /// Requirements: RP-08.
    #[test]
    fn clear_drops_the_song_and_the_cue_and_the_next_moves_up() {
        let mut c = core();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/b", 60), 0).unwrap();
        let (_, fx) = c.apply(&Command::Clear(at(60), None), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG", "WAITING"]);
        assert_eq!(fx.events[0].body["clip"], "goals/b");
        assert_eq!(list(&c, 60), ["goals/b"]);
        assert!(c.channels[&1].lanes[&60].played.is_empty(), "a cleared song is not Played");
    }

    /// Requirements: RP-07.
    #[test]
    fn playing_the_cue_cues_the_next() {
        let mut c = core();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/b", 60), 0).unwrap();
        let (_, fx) = c.apply(&press(60), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG", "WAITING", "PLAY"]);
        assert_eq!(fx.events[0].body["clip"], "goals/b");
        assert_eq!(list(&c, 60), ["goals/b"]);
        assert!(c.apply(&press(60), 1_000).unwrap().1.events.is_empty(), "a double tap starts nothing");
    }

    /// Requirements: RP-10.
    #[test]
    fn auto_off_is_one_press_one_clip() {
        let mut c = core();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/b", 60), 0).unwrap();
        c.apply(&press(60), 0).unwrap();
        let fx = c.tick(100_000);
        assert_eq!(names(&fx), ["END", "WAITING"]);
        assert!(c.running(100_000).is_empty(), "the next waits for a press");
        c.apply(&press(60), 200_000).unwrap();
        assert_eq!(c.running(201_000), [(at(60), 1_000)]);
        assert_eq!(c.channels[&1].lanes[&60].fg.as_ref().unwrap().clip, "goals/b");
    }

    /// Requirements: RP-10.
    #[test]
    fn auto_on_with_mix_0_is_gapless() {
        let mut c = core();
        c.apply(&set_loop(20, false), 0).unwrap();
        let (_, fx) = c.apply(&set_auto(20, true, Some(0)), 0).unwrap();
        assert_eq!(fx.events[0].body["auto"], true);
        assert_eq!(fx.events[0].body["mix"], 0);
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        assert!(c.tick(99_999).events.is_empty());
        let fx = c.tick(100_000);
        assert_eq!(names(&fx), ["END", "WAITING", "PLAY"], "nothing after it: the cue is simply gone");
        assert_eq!(fx.events[0].body["reason"], "FINISHED");
        assert_eq!(fx.events[2].body["clip"], "goals/b");
        assert_eq!(fx.audio, [Audio::Stop { lane: at(20), fade: 0 }, Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: 0 }]);
        assert_eq!(c.running(101_000), [(at(20), 1_000)]);
        // The last one ends, and the lane is empty.
        let fx = c.tick(190_000);
        assert_eq!(names(&fx), ["END", "WAITING"]);
        assert!(c.running(190_000).is_empty());
    }

    /// Requirements: RP-10.
    #[test]
    fn auto_on_with_mix_n_crossfades() {
        let mut c = core();
        assert!(c.channels[&1].lanes[&10].auto && c.channels[&1].lanes[&20].auto, "Intermission and Break music are AUTO");
        assert_eq!(c.channels[&1].lanes[&20].mix, AUTO_MIX);
        assert!(!c.channels[&1].lanes[&60].auto && !c.channels[&2].lanes[&10].auto);
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        assert!(c.tick(100_000 - AUTO_MIX - 1).events.is_empty());
        c.apply(&load("pause/p", 20), 0).unwrap();
        let fx = c.tick(100_000 - AUTO_MIX);
        assert_eq!(names(&fx), ["END", "WAITING", "LOADBG", "WAITING", "PLAY"]);
        assert_eq!(fx.events[2].body["clip"], "pause/p", "the next one is the cue");
        assert_eq!(
            fx.audio,
            [Audio::Stop { lane: at(20), fade: AUTO_MIX }, Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: AUTO_MIX }]
        );
    }

    /// Requirements: RP-11.
    #[test]
    fn stop_skips_to_the_next_song_and_never_starts_it() {
        let mut c = core();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        // A tap on the playing pad, or Stop music: the same STOP with MIX 800, on an AUTO lane.
        let (_, fx) = c.apply(&stop(20, 800), 5_000).unwrap();
        assert_eq!(names(&fx), ["END", "WAITING"]);
        assert_eq!(fx.events[0].body["reason"], "STOPPED");
        assert_eq!(fx.events[0].body["fade"], 800, "how long it is heard yet (#266)");
        assert_eq!(fx.audio, [Audio::Stop { lane: at(20), fade: 800 }, Audio::Hush { fade: 800 }]);
        assert!(c.running(5_000).is_empty(), "silence: STOP never starts the next");
        assert!(c.tick(500_000).events.is_empty());
        assert_eq!(list(&c, 20), ["goals/b"], "the next song is the cue");
        assert_eq!(c.channels[&1].lanes[&20].played[0].clip, "goals/a");
        c.apply(&press(20), 600_000).unwrap();
        assert_eq!(c.channels[&1].lanes[&20].fg.as_ref().unwrap().clip, "goals/b", "the next press plays the next song");
        // STOP of a lane with nothing playing changes nothing.
        assert!(c.apply(&stop(60, 0), 0).unwrap().1.events.is_empty());
    }

    /// Requirements: RP-07.
    #[test]
    fn a_preset_play_with_a_clip_keeps_the_cue() {
        let mut c = core();
        let pad = Addr { channel: 2, layer: Some(10) };
        c.apply(
            &Command::LoadBg { addr: pad, clip: "goals/b".into(), seek: None, mix: None, at: None, replace: false, piece: Default::default() },
            0,
        )
        .unwrap();
        let (_, fx) = c
            .apply(
                &Command::Play {
                    addr: pad,
                    clip: Some("goals/a".into()),
                    seek: None,
                    mix: None,
                    preview: false,
                    once: false,
                    shape: None,
                    transition: None,
                },
                0,
            )
            .unwrap();
        assert_eq!(names(&fx), ["PLAY"], "the cue is not touched");
        c.tick(100_000);
        let l = &c.channels[&2].lanes[&10];
        assert_eq!(l.bg.as_ref().unwrap().clip, "goals/b");
        assert_eq!(l.played[0].clip, "goals/a");
    }

    /// Requirements: RP-41.
    #[test]
    fn a_renamed_clip_is_followed_by_the_lanes() {
        let mut c = core();
        c.apply(&play("goals/b", 60), 0).unwrap();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&Command::Start { addr: at(60), clip: "goals/a".into(), ms: Some(5_000) }, 0).unwrap();
        let fx = c.media_changed(&MediaChange { renamed: vec![("goals/a".into(), "goals/new".into())], ..Default::default() });
        assert_eq!(names(&fx), ["MEDIA", "LOADBG", "WAITING"]);
        assert_eq!(fx.events[0].body["renamed"], json!([{"from": "goals/a", "to": "goals/new"}]));
        let lane = &c.channels[&1].lanes[&60];
        assert_eq!(lane.bg.as_ref().unwrap().clip, "goals/new");
        assert_eq!(lane.waiting[0].clip, "goals/new");
        assert!(c.media.contains_key("goals/new") && !c.media.contains_key("goals/a"));
        assert_eq!(lane.starts, BTreeMap::from([("goals/new".to_string(), 5_000)]), "the start point goes with the song");
        // The playing song follows too, and goes to Played under its new name.
        c.rename_clip("goals/b", "goals/b2");
        c.tick(90_000);
        assert_eq!(c.channels[&1].lanes[&60].played[0].clip, "goals/b2");
    }

    /// The points of a song's level (#133): kept in order, told once, and they go with a renamed file.
    /// Requirements: RP-145.
    #[test]
    fn a_songs_level_points_are_kept_with_the_song() {
        let mut c = core();
        let set = |p: Option<Anchors>| Command::Levels { clip: "goals/a".into(), points: Some(p) };
        let (_, fx) = c.apply(&set(Some(vec![(0, 0.0), (9_000, -6.5)])), 0).unwrap();
        assert_eq!(names(&fx), ["LEVELS"]);
        assert_eq!(fx.events[0].body["levels"], json!([[0, 0.0], [9_000, -6.5]]));
        assert_eq!(fx.audio, [Audio::Levels { clip: "goals/a".into(), points: vec![(0, 0.0), (9_000, -6.5)] }]);
        assert!(c.apply(&set(Some(vec![(0, 0.0), (9_000, -6.5)])), 0).unwrap().1.events.is_empty(), "the same again is no news");
        assert_eq!(c.apply(&set(Some(vec![(900_000_000, 0.0)])), 0).err(), Some(403), "past its end");
        c.rename_clip("goals/a", "goals/new");
        assert_eq!(c.levels.keys().collect::<Vec<_>>(), ["goals/new"]);
    }

    /// Requirements: RP-145.
    #[test]
    fn a_level_goes_in_a_straight_line_between_two_points() {
        let all = anchors(vec![(4_000, -10.0), (2_000, 2.04)]).unwrap();
        assert_eq!(all, [(2_000, 2.0), (4_000, -10.0)]);
        for (ms, db) in [(0, 2.0), (2_000, 2.0), (3_000, -4.0), (4_000, -10.0), (60_000, -10.0)] {
            assert_eq!(anchored(&all, ms), db, "at {ms}");
        }
        assert_eq!(anchored(&[], 5), 0.0);
        assert_eq!(anchors(vec![(1, 0.0), (1, 1.0)]), None, "two at one place");
        assert_eq!(anchors(vec![(1, 31.0)]), None);
        assert_eq!(anchors((0..33).map(|i| (i, 0.0)).collect()), None, "too many");
    }

    /// Requirements: RP-41.
    #[test]
    fn a_missing_clip_stays_cued_answers_404_and_comes_back() {
        let mut c = core();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/a", 60), 0).unwrap();
        let fx = c.media_changed(&MediaChange { removed: vec!["goals/a".into()], ..Default::default() });
        assert_eq!(names(&fx), ["MEDIA", "LOADBG", "WAITING"]);
        assert_eq!(fx.events[1].body["missing"], true);
        assert_eq!(fx.events[2].body["waiting"][0]["missing"], true);
        assert_eq!(
            c.apply(
                &Command::Play { addr: at(60), clip: None, seek: None, mix: None, preview: false, once: false, shape: None, transition: None },
                0
            )
            .unwrap_err(),
            404
        );
        assert_eq!(c.apply(&play("goals/a", 50), 0).unwrap_err(), 404);
        assert_eq!(c.apply(&Command::Cinf("goals/a".into()), 0).unwrap_err(), 404);
        assert!(c.channels[&1].lanes[&60].bg.is_some(), "the cue stays");
        // Found again under a new name: no longer missing, and it plays.
        let info = ClipInfo { length: 100_000, title: None, artist: None, art: None, ..Default::default() };
        c.media_changed(&MediaChange {
            added: vec![("goals/a2".into(), info)],
            renamed: vec![("goals/a".into(), "goals/a2".into())],
            ..Default::default()
        });
        assert!(c.missing.is_empty());
        let info = c.info(Some(at(60)), 0).unwrap();
        assert_eq!(info["background"], json!({"clip": "goals/a2", "seek": 0, "length": 100_000, "hot": true}));
        c.apply(&Command::Play { addr: at(60), clip: None, seek: None, mix: None, preview: false, once: false, shape: None, transition: None }, 0)
            .unwrap();
        assert_eq!(c.running(1_000), [(at(60), 1_000)]);
    }

    /// Requirements: RP-41 (#217): a press goes past the songs whose files are gone, and says so.
    #[test]
    fn a_press_skips_songs_whose_files_are_gone() {
        let mut c = core();
        c.media.insert("goals/c".into(), ClipInfo { length: 50_000, title: None, artist: None, art: None, ..Default::default() });
        for clip in ["goals/a", "goals/b", "goals/c"] {
            c.apply(&load(clip, 60), 0).unwrap();
        }
        c.media_changed(&MediaChange { removed: vec!["goals/a".into(), "goals/b".into()], ..Default::default() });
        let (_, fx) = c.apply(&press(60), 0).unwrap();
        assert_eq!(fx.events.iter().find(|e| e.name == "PLAY").unwrap().body["clip"], "goals/c");
        assert_eq!(fx.warnings, ["Home goal skipped 2 songs that are not in the music folder"]);
        assert_eq!(c.channels[&1].lanes[&60].played.iter().map(|c| c.clip.as_str()).collect::<Vec<_>>(), ["goals/b", "goals/a"]);
        // Only songs that are gone are left: 404, and they stay cued.
        c.tick(60_000);
        c.apply(&load("goals/c", 60), 60_000).unwrap();
        c.media_changed(&MediaChange { removed: vec!["goals/c".into()], ..Default::default() });
        assert_eq!(c.apply(&press(60), 60_000).unwrap_err(), 404);
        assert_eq!(list(&c, 60), ["goals/c"]);
        // On a LOOP lane the round starts again.
        c.media.insert("goals/a".into(), ClipInfo { length: 50_000, title: None, artist: None, art: None, ..Default::default() });
        c.missing.remove("goals/a");
        c.apply(&set_loop(60, true), 60_000).unwrap();
        let (_, fx) = c.apply(&press(60), 60_000).unwrap();
        assert_eq!(fx.warnings, ["Home goal skipped c: it is not in the music folder"]);
        assert_eq!(c.channels[&1].lanes[&60].fg.as_ref().map(|f| f.clip.as_str()), Some("goals/a"));
    }

    /// Requirements: RP-41 (#217): a lane that starts with another and was cleared has no song, though it plays its songs over again:
    /// the other starts, and the screens are told.
    #[test]
    fn a_cleared_loop_lane_does_not_stop_the_press_it_goes_with() {
        let mut c = core();
        c.apply(&set_loop(20, false), 0).unwrap();
        c.apply(&play("pause/p", 20), 0).unwrap();
        c.tick(3_600_000);
        let now = 3_600_000;
        let lane = c.lane(at(20)).unwrap();
        lane.looping = true;
        assert!(lane.fg.is_none() && lane.bg.is_none() && !lane.played.is_empty(), "as a CLEAR leaves it");
        c.lane(at(60)).unwrap().with = vec![at(20)];
        c.apply(&load("goals/a", 60), now).unwrap();
        let (_, fx) = c.apply(&press(60), now).unwrap();
        assert!(names(&fx).contains(&"PLAY"), "{:?}", names(&fx));
        assert_eq!(fx.warnings.len(), 1, "it says that the other has no song: {:?}", fx.warnings);
        assert_eq!(c.running(now), [(at(60), 0)]);
    }

    /// A song's own level (#92): set, read, NONE back to 0 dB, to the audio edge, renamed with its file; a song unknown is 404.
    /// Requirements: RP-108.
    #[test]
    fn a_song_has_its_own_level() {
        let mut c = core();
        let gain = |clip: &str, db| Command::Gain { clip: clip.into(), db };
        assert_eq!(c.apply(&gain("goals/a", None), 0).unwrap().0, Reply::One("0.0".into()));
        let (_, fx) = c.apply(&gain("goals/a", Some(Some(-4.5))), 0).unwrap();
        assert_eq!(names(&fx), ["GAIN"]);
        assert_eq!(fx.events[0].body, *json!({"clip": "goals/a", "db": -4.5}).as_object().unwrap());
        assert_eq!(fx.audio, [Audio::Gain { clip: "goals/a".into(), db: Some(-4.5) }]);
        assert_eq!(c.apply(&gain("goals/a", None), 0).unwrap().0, Reply::One("-4.5".into()));
        assert!(c.apply(&gain("goals/a", Some(Some(-4.5))), 0).unwrap().1.events.is_empty(), "no news");
        assert_eq!(c.info(None, 0).unwrap()["gains"], json!({"goals/a": -4.5}));
        c.rename_clip("goals/a", "goals/a2");
        assert_eq!(c.apply(&gain("goals/a2", None), 0).unwrap().0, Reply::One("-4.5".into()));
        let (_, fx) = c.apply(&gain("goals/a2", Some(None)), 0).unwrap();
        assert_eq!(fx.audio, [Audio::Gain { clip: "goals/a2".into(), db: None }]);
        assert_eq!(c.info(None, 0).unwrap()["gains"], json!({}));
        // 0 dB is as NONE
        assert!(c.apply(&gain("goals/a2", Some(Some(0.0))), 0).unwrap().1.events.is_empty());
        assert_eq!(c.apply(&gain("nope", Some(Some(2.0))), 0).unwrap_err(), 404);
    }

    /// Requirements: RP-105.
    #[test]
    fn the_loudness_is_a_channel_setting() {
        let mut c = core();
        let set = |t| Command::Loudness { channel: 1, target: t };
        assert_eq!(c.apply(&set(None), 0).unwrap().0, Reply::One("OFF".into()), "off by default");
        let (_, fx) = c.apply(&set(Some(Some(-14.0))), 0).unwrap();
        assert_eq!(fx.events[0].body, *json!({"channel": 1, "property": "LOUDNESS", "target": -14.0}).as_object().unwrap());
        assert_eq!(fx.audio, [Audio::Loudness { channel: 1, target: Some(-14.0) }]);
        assert_eq!(c.apply(&set(None), 0).unwrap().0, Reply::One("-14.0".into()));
        assert!(c.apply(&set(Some(Some(-14.0))), 0).unwrap().1.events.is_empty(), "no news");
        let info = c.info(None, 0).unwrap();
        assert_eq!((&info["channels"]["1"]["loudness"], &info["channels"]["2"]["loudness"]), (&json!(-14.0), &json!(null)), "per channel");
        assert_eq!(info.get("loudness"), None, "nothing measures");
        c.measured = Some((3, 5));
        assert_eq!(c.info(None, 0).unwrap()["loudness"], json!({"measured": 3, "of": 5}));
        assert_eq!(c.apply(&Command::Loudness { channel: 9, target: None }, 0).unwrap_err(), 401);
    }

    /// Requirements: RP-144.
    #[test]
    fn a_lanes_shape_goes_with_its_fades() {
        let mut c = core();
        let shape = |shape| crate::line::LaneLook { shape: Some(shape), ..Default::default() };
        let set = LaneOp::Set { addr: at(20), name: None, resume: None, auto: None, mix: None, looping: None, look: shape(Shape::Cut) };
        c.apply(&Command::Lane(set), 0).unwrap();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        let of = |fx: &Fx| fx.audio.first().cloned().zip(fx.audio.last().cloned());
        let cut = Some((Audio::Shape(Shape::Cut), Audio::Shape(Shape::Smooth)));
        assert_eq!(of(&c.apply(&press(20), 0).unwrap().1), cut);
        assert_eq!(of(&c.tick(100_000 - AUTO_MIX)), cut, "what follows by itself");
        // For this one alone, and another lane has its own.
        let (_, fx) = c.apply(&Command::Stop { addr: at(20), mix: Some(800), shape: Some(Shape::Linear) }, 100_000).unwrap();
        assert_eq!(
            fx.audio,
            [Audio::Shape(Shape::Linear), Audio::Stop { lane: at(20), fade: 800 }, Audio::Hush { fade: 800 }, Audio::Shape(Shape::Smooth)]
        );
        let (_, fx) = c.apply(&play("goals/a", 60), 101_000).unwrap();
        assert!(!fx.audio.iter().any(|a| matches!(a, Audio::Shape(_))));
    }

    /// Requirements: RP-20.
    // RP-155: the master over all channels, and a channel's mute: the gains multiply, whatever the curve; the headphones have none of it.
    #[test]
    fn the_master_is_over_all_channels_and_a_mute_silences_one() {
        let mut c = Core::with_channels([1, 2]);
        c.add_pfl(0.0);
        let levels = |fx: &Fx| -> Vec<(u32, f64)> {
            let of = |a: &Audio| match a {
                Audio::Level { target, prop: MixerProp::MasterVolume, level, .. } => Some((target.channel, (level * 1000.0).round() / 1000.0)),
                _ => None,
            };
            fx.audio.iter().filter_map(of).collect()
        };
        let volume = |channel, l| Command::Mixer { addr: Addr { channel, layer: None }, prop: MixerProp::MasterVolume, level: Some(l), ms: 0 };
        c.apply(&volume(1, 0.8), 0).unwrap();
        c.apply(&Command::Curve { channel: 2, curve: Some(Curve::Log) }, 0).unwrap();
        c.apply(&volume(2, 0.9), 0).unwrap();
        let (_, fx) = c.apply(&Command::Master { level: Some(0.5), ms: 0 }, 0).unwrap();
        // LOG is even in dB: 6 dB and 30 dB down are 36 dB down
        assert_eq!(levels(&fx), [(1, 0.4), (2, 0.4)]);
        assert_eq!(c.channels[&1].master, 0.8, "its own level stays");
        assert_eq!(levels(&c.apply(&volume(PFL, 0.7), 0).unwrap().1), [(PFL, 0.7)]);
        let mute = |on| Command::MuteChannel { channel: 1, on };
        assert_eq!(levels(&c.apply(&mute(Some(true)), 0).unwrap().1), [(1, 0.0)]);
        assert!(c.apply(&mute(Some(true)), 0).unwrap().1.events.is_empty(), "nothing changed");
        assert_eq!(levels(&c.apply(&volume(1, 1.0), 0).unwrap().1), [(1, 0.0)], "still muted");
        assert_eq!(levels(&c.apply(&mute(Some(false)), 0).unwrap().1), [(1, 0.5)]);
        assert_eq!(levels(&c.apply(&Command::Curve { channel: 1, curve: Some(Curve::Linear) }, 0).unwrap().1), [(1, 0.5)]);
        let v = c.info(None, 0).unwrap();
        assert_eq!((&v["master"]["volume"], &v["channels"]["1"]["muted"]), (&json!(0.5), &json!(false)));
        assert_eq!(c.apply(&Command::MuteChannel { channel: 9, on: None }, 0).unwrap_err(), 401);
    }

    #[test]
    fn the_curve_is_a_channel_setting() {
        let mut c = core();
        let curve = |curve| Command::Curve { channel: 1, curve };
        assert_eq!(c.apply(&curve(None), 0).unwrap().0, Reply::One("SQUARE".into()), "SQUARE by default");
        let (_, fx) = c.apply(&curve(Some(Curve::Log)), 0).unwrap();
        assert_eq!(fx.events[0].body, *json!({"channel": 1, "property": "CURVE", "curve": "LOG"}).as_object().unwrap());
        assert_eq!(fx.audio, [Audio::Curve { channel: 1, curve: Curve::Log }]);
        assert_eq!(c.apply(&curve(None), 0).unwrap().0, Reply::One("LOG".into()));
        assert!(c.apply(&curve(Some(Curve::Log)), 0).unwrap().1.events.is_empty(), "no news");
        assert_eq!(c.info(None, 0).unwrap()["channels"]["1"]["curve"], "LOG");
        assert_eq!(c.info(None, 0).unwrap()["channels"]["2"]["curve"], "SQUARE", "per channel");
        assert_eq!(c.apply(&Command::Curve { channel: 9, curve: None }, 0).unwrap_err(), 401);
    }

    /// Requirements: RP-20.
    #[test]
    fn the_curves_map_levels_to_gain() {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        for cv in [Curve::Linear, Curve::Square, Curve::Log] {
            assert_eq!(cv.gain(0.0), 0.0, "{cv:?}: 0 is silence");
            assert!(close(cv.gain(1.0), 1.0), "{cv:?}: 1 is as recorded");
        }
        assert!(close(Curve::Linear.gain(0.5), 0.5) && close(Curve::Linear.gain(2.0), 2.0));
        assert!(close(Curve::Square.gain(0.5), 0.25) && close(Curve::Square.gain(2.0), 4.0));
        assert!(close(Curve::Log.gain(0.5), 10f64.powf(-1.5)), "-30 dB");
        assert!(close(Curve::Log.gain(0.9), 10f64.powf(-0.3)), "-6 dB");
        assert!(close(Curve::Log.gain(0.001), 10f64.powf(-2.997)), "just above 0 is about -60 dB");
        assert!(close(Curve::Log.gain(1.5), 2.25) && close(Curve::Log.gain(2.0), 4.0), "above 1 as SQUARE");
        let mut last = -1.0;
        for i in 0..=200 {
            let g = Curve::Log.gain(i as f64 / 100.0);
            assert!(g > last, "LOG rises all the way, at {i}");
            last = g;
        }
    }

    /// Requirements: RP-42.
    #[test]
    fn the_output_is_news_once_and_replays_what_should_sound() {
        let mut c = core();
        assert_eq!(names(&c.set_output(1, 1, "ok", None, None, 0)), ["OUTPUT"]);
        assert!(c.set_output(1, 1, "ok", None, None, 0).events.is_empty(), "no news");
        assert_eq!(c.info(Some(Addr { channel: 1, layer: None }), 0).unwrap()["output"], json!({"state": "ok", "error": null}));
        c.apply(&play("pause/p", 20), 0).unwrap();
        c.apply(&play("goals/a", 60), 1_000).unwrap();
        c.apply(&Command::Pause(at(60)), 3_000).unwrap();
        assert_eq!(
            c.replay(1, 9_000),
            [Audio::Start { lane: at(60), clip: "goals/a".into(), from: 2_000, fade_in: 0 }, Audio::Pause { lane: at(60), fade: 0 }],
            "the suspended break music stays silent"
        );
    }

    fn output_event(fx: &Fx) -> Value {
        Value::Object(fx.events.iter().find(|e| e.name == "OUTPUT").expect("OUTPUT").body.clone())
    }

    /// Requirements: RP-106.
    #[test]
    fn a_song_has_its_own_points_and_takes_them_to_every_lane() {
        let mut c = core();
        let points = |start, end| Command::Points { clip: "goals/a".into(), start, end };
        let read = |c: &mut Core| match c.apply(&points(None, None), 0).unwrap().0 {
            Reply::One(s) => serde_json::from_str::<Value>(&s).unwrap(),
            r => panic!("{r:?}"),
        };
        assert_eq!(read(&mut c), json!({"in": null, "out": null}), "none at first");
        let (_, fx) = c.apply(&points(Some(Some(5_000)), Some(Some(40_000))), 0).unwrap();
        assert_eq!(names(&fx), ["POINTS"]);
        assert_eq!(fx.events[0].body, *json!({"clip": "goals/a", "in": 5_000, "out": 40_000}).as_object().unwrap());
        assert!(c.apply(&points(Some(Some(5_000)), None), 0).unwrap().1.events.is_empty(), "no news");
        assert_eq!(c.info(None, 0).unwrap()["points"], json!({"goals/a": {"in": 5_000, "out": 40_000}}));
        // the in point before the out point, inside the song; an unknown song is not found
        assert_eq!(c.apply(&points(Some(Some(40_000)), None), 0).err(), Some(403));
        assert_eq!(c.apply(&points(None, Some(Some(4_000))), 0).err(), Some(403));
        assert_eq!(c.apply(&points(Some(Some(100_000)), Some(None)), 0).err(), Some(403));
        assert_eq!(c.apply(&Command::Points { clip: "goals/x".into(), start: None, end: None }, 0).err(), Some(404));
        // added to any lane, the song has them as a part of its own
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/a", 50), 0).unwrap();
        for layer in [60, 50] {
            let cue = c.channels[&1].lanes[&layer].bg.clone().unwrap();
            assert_eq!((cue.seek, cue.piece.length), (5_000, Some(35_000)), "on {layer}");
        }
        // there it is changed for that place alone: given again, or replaced, it keeps what it is given
        let replace = Command::LoadBg {
            addr: at(60),
            clip: "goals/a".into(),
            seek: Some(1_000),
            mix: None,
            at: Some(1),
            replace: true,
            piece: Piece { length: Some(2_000), ..Default::default() },
        };
        c.apply(&replace, 0).unwrap();
        let cue = c.channels[&1].lanes[&60].bg.clone().unwrap();
        assert_eq!((cue.seek, cue.piece.length), (1_000, Some(2_000)));
        let plain =
            Command::LoadBg { addr: at(60), clip: "goals/a".into(), seek: None, mix: None, at: Some(1), replace: true, piece: Default::default() };
        c.apply(&plain, 0).unwrap();
        assert_eq!(c.channels[&1].lanes[&60].bg.as_ref().unwrap().piece.length, None, "a replaced entry takes no points");
        // the points change later: the songs in the lanes keep theirs
        c.apply(&points(Some(None), Some(None)), 0).unwrap();
        assert_eq!(read(&mut c), json!({"in": null, "out": null}));
        assert_eq!(c.channels[&1].lanes[&50].bg.as_ref().unwrap().seek, 5_000);
        assert_eq!(c.info(None, 0).unwrap()["points"], json!({}));
        // an in point alone: the song starts there and plays to its end
        c.apply(&points(Some(Some(2_000)), None), 0).unwrap();
        c.apply(&load("goals/a", 40), 0).unwrap();
        let cue = c.channels[&1].lanes[&40].bg.clone().unwrap();
        assert_eq!((cue.seek, cue.piece.length), (2_000, None));
        // the points go with a file that is renamed
        c.rename_clip("goals/a", "goals/a2");
        assert_eq!(c.points.get("goals/a2"), Some(&Points { start: Some(2_000), end: None }));
    }

    /// Requirements: RP-90.
    #[test]
    fn a_song_goes_on_from_another_place() {
        let mut c = core();
        let seek = |ms| Command::Seek { addr: at(60), ms };
        assert_eq!(c.apply(&seek(1_000), 0).unwrap_err(), 403, "nothing plays");
        c.apply(&Command::Start { addr: at(60), clip: "goals/a".into(), ms: Some(5_000) }, 0).unwrap();
        c.apply(&Command::EndPoint { addr: at(60), clip: "goals/a".into(), ms: Some(Some(40_000)) }, 0).unwrap();
        let play = Command::Play {
            addr: at(60),
            clip: Some("goals/a".into()),
            seek: None,
            mix: None,
            preview: false,
            once: false,
            shape: None,
            transition: None,
        };
        c.apply(&play, 0).unwrap();
        let (_, fx) = c.apply(&seek(20_000), 1_000).unwrap();
        assert_eq!(fx.events[0].name, "SEEK");
        assert_eq!(Value::Object(fx.events[0].body.clone()), json!({"layer": "1-60", "clip": "goals/a", "position": 20_000, "length": 40_000}));
        assert_eq!(fx.audio, [Audio::Start { lane: at(60), clip: "goals/a".into(), from: 20_000, fade_in: 0 }]);
        let info = c.info(Some(at(60)), 3_000).unwrap();
        assert_eq!((&info["foreground"]["position"], &info["starts"]["goals/a"]), (&json!(22_000), &json!(5_000)), "the start point stays");
        // Past the end point it plays on; past the song's end it does not go.
        c.apply(&seek(50_000), 3_000).unwrap();
        assert!(c.tick(4_000).events.is_empty());
        assert_eq!(c.apply(&seek(100_000), 4_000).unwrap_err(), 403);
        // Paused it moves and stays paused.
        c.apply(&Command::Pause(at(60)), 4_000).unwrap();
        let (_, fx) = c.apply(&seek(7_000), 5_000).unwrap();
        assert_eq!(fx.audio[1], Audio::Pause { lane: at(60), fade: 0 });
        let fg = c.info(Some(at(60)), 9_000).unwrap()["foreground"].clone();
        assert_eq!((&fg["position"], &fg["paused"]), (&json!(7_000), &json!(true)));
    }

    /// Requirements: RP-90.
    #[test]
    fn a_preview_from_another_place_leaves_the_start_point() {
        let mut c = core();
        c.apply(&Command::Start { addr: at(60), clip: "goals/a".into(), ms: Some(5_000) }, 0).unwrap();
        c.apply(&Command::EndPoint { addr: at(60), clip: "goals/a".into(), ms: Some(Some(40_000)) }, 0).unwrap();
        let from = |ms| Command::Play {
            addr: at(60),
            clip: Some("goals/a".into()),
            seek: Some(ms),
            mix: None,
            preview: true,
            once: false,
            shape: None,
            transition: None,
        };
        let (_, fx) = c.apply(&from(50_000), 0).unwrap();
        assert_eq!(fx.events[0].body["position"], 50_000);
        assert_eq!(c.info(Some(at(60)), 0).unwrap()["starts"]["goals/a"], 5_000);
        assert_eq!(c.apply(&from(100_000), 0).unwrap_err(), 403);
    }

    /// Requirements: RP-72, RP-74.
    #[test]
    fn each_output_has_its_state_and_the_channel_is_heard_while_an_unmuted_one_is_ok() {
        let mut c = core();
        c.set_outputs(1, vec![OutputState::new("Scarlett 2i2", false), OutputState::new("default", true)]);
        let fx = c.set_output(1, 1, "ok", None, Some("Scarlett 2i2 USB"), 0);
        assert_eq!(
            output_event(&fx),
            json!({"channel": 1, "output": "ok", "error": null, "outputs": [
                {"output": 1, "name": "Scarlett 2i2 USB", "state": "ok", "muted": false, "error": null},
                {"output": 2, "name": "default", "state": "missing", "muted": true, "error": null},
            ]})
        );
        c.set_output(1, 2, "ok", None, Some("System default (Built-in)"), 0);
        // The Scarlett is lost: the channel is not heard (its standby is muted), and nothing unmutes it.
        let fx = c.set_output(1, 1, "lost", Some("The sound output stopped: unplugged".into()), None, 0);
        let ev = output_event(&fx);
        assert_eq!((&ev["output"], &ev["error"]), (&json!("lost"), &json!("Scarlett 2i2 USB: The sound output stopped: unplugged")));
        assert_eq!(ev["outputs"][1]["muted"], true, "the standby stays muted");
        assert!(fx.audio.is_empty(), "nothing moves by itself");
        assert!(c.output_up(1), "its voices play on, silent, on the standby");
        let info = c.info(Some(Addr { channel: 1, layer: None }), 0).unwrap();
        assert_eq!(info["output"]["state"], "lost");
        assert_eq!(info["outputs"][0]["state"], "lost");
        // A screen unmutes the standby: the channel is heard again.
        let (_, fx) = c.apply(&Command::Output { channel: 1, output: Some(2), op: OutputOp::Mute(Some(false)) }, 0).unwrap();
        assert_eq!(output_event(&fx)["output"], "ok");
        assert_eq!(fx.audio, [Audio::Mute { channel: 1, output: 2, muted: false }]);
        let (_, fx) = c.apply(&Command::Output { channel: 1, output: Some(2), op: OutputOp::Mute(Some(false)) }, 0).unwrap();
        assert!(fx.events.is_empty() && fx.audio.is_empty(), "no news");
        // Every output muted: the channel is muted.
        c.apply(&Command::Output { channel: 1, output: Some(1), op: OutputOp::Mute(Some(true)) }, 0).unwrap();
        c.apply(&Command::Output { channel: 1, output: Some(2), op: OutputOp::Mute(Some(true)) }, 0).unwrap();
        assert_eq!(c.info(Some(Addr { channel: 1, layer: None }), 0).unwrap()["output"]["state"], "muted");
        c.set_output(1, 2, "lost", None, None, 0);
        assert!(!c.output_up(1), "no output left");
    }

    /// Requirements: RP-73, RP-75.
    #[test]
    fn the_outputs_are_listed_muted_and_tested_by_command() {
        let mut c = core();
        c.set_outputs(1, vec![OutputState::new("Scarlett 2i2", false), OutputState::new("default", true)]);
        let out = |output, op| Command::Output { channel: 1, output, op };
        let (r, _) = c.apply(&out(None, OutputOp::List), 0).unwrap();
        assert_eq!(r, Reply::List(vec![r#"1 "Scarlett 2i2" missing MUTE OFF"#.into(), "2 default missing MUTE ON".into()]));
        assert_eq!(c.apply(&out(Some(2), OutputOp::Mute(None)), 0).unwrap().0, Reply::One("ON".into()));
        assert_eq!(c.apply(&out(Some(3), OutputOp::Mute(Some(true))), 0).unwrap_err(), 403);
        assert_eq!(c.apply(&out(Some(0), OutputOp::Mute(None)), 0).unwrap_err(), 403);
        assert_eq!(c.apply(&Command::Output { channel: 9, output: None, op: OutputOp::List }, 0).unwrap_err(), 401);
        let (_, fx) = c.apply(&out(None, OutputOp::Test), 0).unwrap();
        assert_eq!(fx.audio, [Audio::Test { channel: 1, output: None }]);
        // Not while the channel plays; a paused song is no sound.
        c.apply(&play("goals/a", 60), 0).unwrap();
        assert_eq!(c.apply(&out(Some(1), OutputOp::Test), 0).unwrap_err(), 403);
        c.apply(&Command::Pause(at(60)), 0).unwrap();
        assert_eq!(c.apply(&out(Some(2), OutputOp::Test), 0).unwrap().1.audio, [Audio::Test { channel: 1, output: Some(2) }]);
    }

    /// Requirements: RP-15.
    #[test]
    fn a_start_point_is_per_song_per_lane_and_defaults_from_the_last_one() {
        let mut c = core();
        let load_at = |layer, seek| Command::LoadBg {
            addr: at(layer),
            clip: "goals/a".into(),
            seek,
            mix: None,
            at: None,
            replace: false,
            piece: Default::default(),
        };
        let (_, fx) = c.apply(&load_at(60, Some(24_000)), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG"], "the cue says the start point");
        c.apply(&Command::Clear(at(60), None), 0).unwrap();
        let (_, fx) = c.apply(&load_at(60, None), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG"]);
        assert_eq!(fx.events[0].body["seek"], 24_000, "from the last one used on this lane");
        c.apply(&load_at(50, None), 0).unwrap();
        assert_eq!(c.channels[&1].lanes[&50].bg.as_ref().unwrap().seek, 0, "another lane has its own");
        c.apply(&load_at(60, None), 0).unwrap();
        assert_eq!(c.channels[&1].lanes[&60].waiting[0].seek, 24_000);
        // START moves it, and the song where it waits on the lane.
        let start = |ms| Command::Start { addr: at(60), clip: "goals/a".into(), ms };
        let (_, fx) = c.apply(&start(Some(30_000)), 0).unwrap();
        assert_eq!(names(&fx), ["START", "LOADBG", "WAITING"]);
        assert_eq!(c.apply(&start(None), 0).unwrap().0, Reply::One("30000".into()));
        assert_eq!(c.apply(&start(Some(100_000)), 0).unwrap_err(), 403, "past the end");
        assert_eq!(c.apply(&Command::Start { addr: at(60), clip: "nope".into(), ms: Some(1) }, 0).unwrap_err(), 404);
        // PLAY with a clip and no SEEK starts there too.
        c.apply(
            &Command::Play {
                addr: at(60),
                clip: Some("goals/a".into()),
                seek: None,
                mix: None,
                preview: false,
                once: false,
                shape: None,
                transition: None,
            },
            0,
        )
        .unwrap();
        assert_eq!(c.running(1_000), [(at(60), 31_000)]);
        assert_eq!(c.info(Some(at(60)), 0).unwrap()["starts"], json!({"goals/a": 30_000}));
    }

    /// Requirements: RP-01.
    #[test]
    fn lanes_are_added_set_and_removed() {
        let mut c = core();
        let add =
            LaneOp::Add { addr: at(35), name: "Face-off".into(), resume: true, auto: false, mix: None, looping: false, look: Default::default() };
        let (_, fx) = c.apply(&Command::Lane(add.clone()), 0).unwrap();
        assert_eq!(
            fx.events[0].body,
            *json!({"layer": "1-35", "name": "Face-off", "resume": true, "auto": false, "mix": 0, "loop": false, "volume": 1.0}).as_object().unwrap()
        );
        assert_eq!(c.apply(&Command::Lane(add), 0).unwrap_err(), 403, "taken");
        let bad = LaneOp::Add {
            addr: Addr { channel: 9, layer: Some(1) },
            name: "X".into(),
            resume: false,
            auto: false,
            mix: None,
            looping: false,
            look: Default::default(),
        };
        assert_eq!(c.apply(&Command::Lane(bad), 0).unwrap_err(), 401);
        let (r, _) = c.apply(&Command::Lane(LaneOp::List(Some(1))), 0).unwrap();
        let Reply::List(lines) = r else { panic!() };
        assert_eq!(lines[3], r#"1-35 Face-off RESUME ON AUTO OFF MIX 0 LOOP OFF"#);
        assert_eq!(lines[1], r#"1-20 "Break music" RESUME ON AUTO ON MIX 2000 LOOP ON"#);
        let set = LaneOp::Set {
            addr: at(35),
            name: Some("Big save".into()),
            resume: Some(false),
            auto: None,
            mix: None,
            looping: None,
            look: Default::default(),
        };
        let (_, fx) = c.apply(&Command::Lane(set.clone()), 0).unwrap();
        assert_eq!(names(&fx), ["LANE"]);
        assert!(c.apply(&Command::Lane(set), 0).unwrap().1.events.is_empty(), "no news");
        let blank =
            LaneOp::Set { addr: at(35), name: Some("  ".into()), resume: None, auto: None, mix: None, looping: None, look: Default::default() };
        assert_eq!(c.apply(&Command::Lane(blank), 0).unwrap_err(), 403);
        c.apply(&play("goals/a", 35), 0).unwrap();
        assert_eq!(c.apply(&Command::Lane(LaneOp::Remove(at(35))), 0).unwrap_err(), 403, "not while playing");
        c.apply(&Command::Stop { addr: at(35), mix: None, shape: None }, 0).unwrap();
        let (_, fx) = c.apply(&Command::Lane(LaneOp::Remove(at(35))), 0).unwrap();
        assert_eq!(fx.events[0].body, *json!({"layer": "1-35", "removed": true}).as_object().unwrap());
        assert_eq!(c.apply(&Command::Lane(LaneOp::Remove(at(35))), 0).unwrap_err(), 401);
    }

    /// Requirements: RP-17.
    #[test]
    fn a_failed_song_on_an_auto_off_lane_cues_the_next_without_starting_it() {
        let mut c = core();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/b", 60), 0).unwrap();
        c.apply(&press(60), 0).unwrap();
        let fx = c.failed(at(60), 500);
        assert_eq!(names(&fx), ["END", "WAITING"]);
        assert_eq!(fx.events[0].body["reason"], "FAILED");
        assert!(c.running(600).is_empty());
        assert_eq!(list(&c, 60), ["goals/b"]);
    }

    /// Requirements: RP-60.
    #[test]
    fn an_auto_lane_skips_a_failed_song_with_its_mix() {
        let mut c = core();
        c.apply(&set_loop(20, false), 0).unwrap();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        let fx = c.failed(at(20), 500);
        assert_eq!(names(&fx), ["END", "WAITING", "PLAY"]);
        assert_eq!(fx.events[2].body["clip"], "goals/b");
        assert_eq!(
            fx.audio,
            [Audio::Stop { lane: at(20), fade: 0 }, Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: AUTO_MIX }]
        );
        // Without LOOP, the last one failing ends the lane: nothing is left to skip to.
        let fx = c.failed(at(20), 1_000);
        assert_eq!(names(&fx), ["END", "WAITING"]);
        assert!(c.running(2_000).is_empty() && fx.warnings.is_empty());
    }

    /// Requirements: RP-60.
    #[test]
    fn an_auto_lane_skips_a_cue_whose_file_is_missing() {
        let mut c = core();
        c.apply(&set_loop(20, false), 0).unwrap();
        c.media.insert("goals/c".into(), ClipInfo { length: 50_000, title: None, artist: None, art: None, ..Default::default() });
        for clip in ["goals/a", "goals/b", "goals/c"] {
            c.apply(&load(clip, 20), 0).unwrap();
        }
        c.apply(&press(20), 0).unwrap();
        c.clip_missing("goals/b");
        // a finishes at its end (no crossfade into a missing song); b is skipped, c starts.
        let fx = c.tick(100_000);
        assert_eq!(names(&fx), ["END", "WAITING", "LOADBG", "WAITING", "WAITING", "PLAY"]);
        assert_eq!(fx.events[2].body["clip"], "goals/c", "b is taken off the lane: c is the cue");
        assert_eq!(fx.events[5].body["clip"], "goals/c");
        assert_eq!(c.channels[&1].lanes[&20].played[0].clip, "goals/b", "the skipped song is in Played");
    }

    /// Requirements: RP-61.
    #[test]
    fn a_loop_lane_whose_songs_all_fail_stops_after_one_round_with_a_warning() {
        let mut c = core();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        assert_eq!(names(&c.failed(at(20), 100)).last(), Some(&"PLAY"), "a fails: b starts");
        let fx = c.failed(at(20), 200);
        assert!(c.running(300).is_empty(), "b fails too: a whole round, so the lane stops");
        assert_eq!(fx.warnings, ["Break music stopped: none of its songs can be played"]);
        assert_eq!(list(&c, 20), ["goals/a", "goals/b"], "song 1 cued");
        assert!(c.channels[&1].lanes[&20].played.is_empty());
        // A press tries a whole round again.
        c.apply(&press(20), 1_000).unwrap();
        assert_eq!(names(&c.failed(at(20), 1_100)).last(), Some(&"PLAY"));
    }

    /// Requirements: RP-61.
    #[test]
    fn one_good_song_among_failing_ones_keeps_a_loop_lane_going() {
        let mut c = core();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        let mut now = 0;
        for _ in 0..3 {
            // a fails, b plays to its end and wraps into a, which fails again …
            now += 100;
            let fx = c.failed(at(20), now);
            assert!(fx.warnings.is_empty());
            assert_eq!(c.channels[&1].lanes[&20].fg.as_ref().unwrap().clip, "goals/b");
            now += 90_000 - AUTO_MIX;
            c.tick(now);
            assert_eq!(c.channels[&1].lanes[&20].fg.as_ref().unwrap().clip, "goals/a", "b played: the count starts again");
        }
    }

    /// Requirements: RP-61.
    #[test]
    fn a_loop_lane_whose_middle_round_fails_stops_with_song_1_cued() {
        let mut c = core();
        c.media.insert("goals/c".into(), ClipInfo { length: 50_000, title: None, artist: None, art: None, ..Default::default() });
        for clip in ["goals/a", "goals/b", "goals/c"] {
            c.apply(&load(clip, 20), 0).unwrap();
        }
        c.apply(&press(20), 0).unwrap();
        c.tick(100_000 - AUTO_MIX); // a played; b starts
        c.failed(at(20), 100_000); // b
        c.failed(at(20), 100_100); // c, then the wrap: a
        let fx = c.failed(at(20), 100_200); // a: b, c and a failed in a row
        assert_eq!(fx.warnings.len(), 1);
        assert!(c.running(100_300).is_empty());
        assert_eq!(list(&c, 20), ["goals/a", "goals/b", "goals/c"]);
    }

    const SA: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
    const SB: &str = "spotify:track:7ouMYWpwJ422jRcDASZB7P";

    /// A core that takes the songs' timing from the audio, as with `--sound`.
    fn audio_core() -> Core {
        Core { audio_timing: true, ..core() }
    }

    /// Requirements: RP-83.
    #[test]
    fn a_preview_covers_as_a_play_does_and_leaves_the_lane_as_it_was() {
        let mut c = core();
        c.apply(&play("pause/p", 20), 0).unwrap();
        c.apply(&load("goals/b", 60), 0).unwrap();
        let preview = Command::Play {
            addr: at(60),
            clip: Some("goals/a".into()),
            seek: None,
            mix: None,
            preview: true,
            once: false,
            shape: None,
            transition: None,
        };
        let (_, fx) = c.apply(&preview, 5_000).unwrap();
        assert_eq!(names(&fx), ["SUSPEND", "PLAY"]);
        assert_eq!(fx.events[1].body["preview"], true);
        // It ends: nothing to Played, and the break music comes back.
        let fx = c.tick(105_000);
        assert_eq!(names(&fx), ["END", "RESUME"]);
        assert_eq!(list(&c, 60), ["goals/b"]);
        assert!(c.channels[&1].lanes[&60].played.is_empty());
        // Not saved as cued again, nor in a game type's playlist.
        c.apply(&preview, 106_000).unwrap();
        assert_eq!(crate::state::save_lane(&c.channels[&1].lanes[&60]).cued.unwrap().clip, "goals/b");
        let gt = crate::gametype::from_core(&c, "x");
        let goal = gt.lanes.iter().find(|l| l.addr == at(60)).unwrap();
        assert_eq!(goal.clips.iter().map(|(c, end)| (c.clip.as_str(), c.seek, *end)).collect::<Vec<_>>(), [("goals/b", 0, None)]);
    }

    fn queue(c: &mut Core, lines: &[&str]) {
        for l in lines {
            let Ok(cmd) = crate::line::parse(l).cmd else { panic!("{l}") };
            c.apply(&cmd, 0).unwrap_or_else(|e| panic!("{l}: {e}"));
        }
    }
    fn run(c: &mut Core, line: &str, now: u64) -> Result<Fx, u16> {
        let Ok(cmd) = crate::line::parse(line).cmd else { panic!("{line}") };
        c.apply(&cmd, now).map(|(_, fx)| fx)
    }

    /// Requirements: RP-99.
    #[test]
    fn a_mix_is_previewed_whole_and_the_list_stays() {
        let mut c = core();
        c.apply(&play("pause/p", 20), 0).unwrap();
        queue(
            &mut c,
            &[
                "LOADBG 1-60 goals/a LENGTH 5000",
                "LOADBG 1-60 goals/a LENGTH 10000",
                "LOADBG 1-60 goals/b SEEK 2000 LENGTH 8000 AUTO",
                "LOADBG 1-60 goals/a SEEK 30000 LENGTH 9000 AUTO DELAY 500 FADE 3000",
                "LOADBG 1-60 goals/b",
            ],
        );
        let before = c.info(Some(at(60)), 0).unwrap();
        // From 2 s before the cut.
        let fx = run(&mut c, "PLAY 1-60 PREVIEW PLAN 2 SEEK 8000", 1_000).unwrap();
        assert_eq!(names(&fx), ["SUSPEND", "PLAY"]);
        assert_eq!((fx.events[1].body["preview"].clone(), fx.events[1].body["position"].clone()), (true.into(), 8000.into()));
        assert!(c.tick(2_900).events.is_empty());
        let fx = c.tick(3_000);
        assert_eq!(names(&fx), ["END", "PLAY"], "the cut");
        assert_eq!(fx.events[1].body["clip"], "goals/b");
        assert_eq!(fx.events[1].body["position"], 2000);
        // Then the pause, which the break music does not come back in.
        let fx = c.tick(11_000);
        assert!(names(&fx).contains(&"DELAY") && !names(&fx).contains(&"RESUME"), "{:?}", names(&fx));
        let fade = fx.events.iter().find(|e| e.name == "DELAY").unwrap().body["delay"].as_u64().unwrap();
        let fx = c.tick(11_000 + fade);
        assert_eq!(names(&fx), ["PLAY"]);
        // Its fade out, and it is over: not the press after it.
        let start = 11_000 + fade;
        assert!(c.tick(start + 6_000).audio.contains(&Audio::FadeOut { lane: at(60), fade: 3_000 }));
        assert_eq!(names(&c.tick(start + 9_000)), ["END", "RESUME"]);
        assert_eq!(c.info(Some(at(60)), 0).unwrap(), before, "the lane is as it was");
    }

    /// Requirements: RP-99.
    #[test]
    fn a_mix_preview_is_told_ahead_and_stopped_whole() {
        let mut c = audio_core();
        queue(&mut c, &["LOADBG 1-60 goals/a LENGTH 10000", "LOADBG 1-60 goals/b SEEK 2000 LENGTH 8000 AUTO MIX 1000", "LOADBG 1-60 goals/a"]);
        run(&mut c, "PLAY 1-60 PREVIEW PLAN 1", 0).unwrap();
        c.heard(at(60), 8_000, None, 8_000);
        let fx = c.tick(8_000);
        let want = Ahead { clip: "goals/b".into(), from: 2_000, at: Some(10_000), fade: 1_000 };
        assert_eq!(fx.audio, [Audio::Next { lane: at(60), next: Some(want) }]);
        let fx = c.switched(at(60), 9_000);
        assert_eq!(names(&fx), ["END", "PLAY"]);
        assert!(!fx.audio.iter().any(|x| matches!(x, Audio::Start { .. })), "the edge has done it");
        // STOP ends all of it; the list is untouched and a press plays its first.
        c.apply(&stop(60, 0), 10_000).unwrap();
        assert_eq!(list(&c, 60).len(), 3);
        assert!(c.tick(60_000).events.is_empty(), "nothing follows");
        c.apply(&press(60), 61_000).unwrap();
        assert_eq!(list(&c, 60).len(), 2);
        // A press in the pause of a preview plays the cue, and the preview is over.
        let mut c = core();
        queue(&mut c, &["LOADBG 1-60 goals/a LENGTH 10000", "LOADBG 1-60 goals/b LENGTH 8000 AUTO DELAY 9000"]);
        run(&mut c, "PLAY 1-60 PREVIEW PLAN 1", 0).unwrap();
        c.tick(10_000);
        c.apply(&press(60), 11_000).unwrap();
        assert!(c.channels[&1].lanes[&60].trial.is_empty());
        assert_eq!(c.channels[&1].lanes[&60].fg.as_ref().map(|f| (f.clip.as_str(), f.preview)), Some(("goals/a", false)));
        // STOP in the pause: over too, and the list stays.
        let mut c = core();
        queue(&mut c, &["LOADBG 1-60 goals/a LENGTH 10000", "LOADBG 1-60 goals/b LENGTH 8000 AUTO DELAY 9000"]);
        run(&mut c, "PLAY 1-60 PREVIEW PLAN 1", 0).unwrap();
        c.tick(10_000);
        c.apply(&stop(60, 0), 11_000).unwrap();
        assert!(c.tick(60_000).events.is_empty());
        assert_eq!(list(&c, 60).len(), 2);
        for bad in ["PLAY 1-60 PREVIEW PLAN 0", "PLAY 1-60 PREVIEW PLAN 3", "PLAY 1-60 PREVIEW PLAN 1 SEEK 10000", "PLAY 1-20 PREVIEW PLAN 1"] {
            assert_eq!(run(&mut c, bad, 0).unwrap_err(), 403, "{bad}");
        }
    }

    /// Requirements: RP-84, RP-99 (#227): by the audio, after a press and after a preview, the sound edge is told the next song.
    #[test]
    fn a_song_with_an_out_point_goes_on_by_the_audio_on_an_auto_lane() {
        for start in ["PLAY 1-20", "PLAY 1-20 PREVIEW PLAN 1"] {
            let mut c = audio_core();
            queue(&mut c, &["POINTS goals/a OUT 10400", "LOADBG 1-20 goals/a", "LOADBG 1-20 goals/b"]);
            run(&mut c, start, 0).unwrap();
            c.heard(at(20), 7_900, Some(100_000), 7_900);
            let fx = c.tick(7_900);
            let want = Ahead { clip: "goals/b".into(), from: 0, at: Some(10_400), fade: 2_000 };
            assert_eq!(fx.audio, [Audio::Next { lane: at(20), next: Some(want) }], "{start}");
            let fx = c.switched(at(20), 8_400);
            assert_eq!(fx.events.iter().find(|e| e.name == "PLAY").unwrap().body["clip"], "goals/b", "{start}");
            // An edge that cannot do it ahead: by the clock.
            let mut c = audio_core();
            queue(&mut c, &["POINTS goals/a OUT 10400", "LOADBG 1-20 goals/a", "LOADBG 1-20 goals/b"]);
            run(&mut c, start, 0).unwrap();
            c.no_ahead(at(20));
            c.heard(at(20), 8_400, Some(100_000), 8_400);
            let fx = c.tick(8_400);
            assert!(fx.audio.contains(&Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: 2_000 }), "{start}: {:?}", fx.audio);
        }
    }

    /// Requirements: RP-99 (#227): a song that cannot be played ends the preview, and nothing of its round stays on the lane.
    #[test]
    fn a_song_that_fails_ends_the_round_of_a_preview() {
        let mut c = core();
        queue(&mut c, &["LOADBG 1-20 goals/a", "LOADBG 1-20 goals/b"]);
        let before = c.info(Some(at(20)), 0).unwrap();
        run(&mut c, "PLAY 1-20 PREVIEW PLAN 1", 0).unwrap();
        assert_eq!(names(&c.failed(at(20), 1_000)), ["END"]);
        assert!(c.channels[&1].lanes[&20].trial.is_empty());
        assert!(c.tick(500_000).events.is_empty());
        assert_eq!(c.info(Some(at(20)), 0).unwrap(), before);
        // The next press plays the lane, and goes on by its own list.
        c.apply(&press(20), 500_000).unwrap();
        assert_eq!(c.channels[&1].lanes[&20].fg.as_ref().map(|f| (f.clip.as_str(), f.preview)), Some(("goals/a", false)));
    }

    /// Requirements: RP-99 (#227).
    #[test]
    fn a_preview_on_an_auto_lane_goes_on_and_comes_round() {
        let mut c = core();
        queue(&mut c, &["POINTS goals/a OUT 10000", "LOADBG 1-20 goals/a", "LOADBG 1-20 goals/b LENGTH 20000"]);
        let before = c.info(Some(at(20)), 0).unwrap();
        run(&mut c, "PLAY 1-20 PREVIEW PLAN 1", 0).unwrap();
        // Finished at its out point: the next one comes in over the lane's MIX, then the first again.
        for (now, clip) in [(8_000, "goals/b"), (26_000, "goals/a"), (34_000, "goals/b")] {
            assert!(c.tick(now - 1).events.is_empty(), "{now}");
            let fx = c.tick(now);
            assert_eq!(names(&fx), ["END", "PLAY"], "{now}");
            assert_eq!((&fx.events[1].body["clip"], &fx.events[1].body["preview"]), (&clip.into(), &true.into()));
            assert!(fx.audio.iter().any(|x| matches!(x, Audio::Start { fade_in: 2_000, .. })), "{:?}", fx.audio);
        }
        // AUTO turned off while it is tried: this one is the last, and nothing is left of the preview.
        run(&mut c, "LANE SET 1-20 AUTO OFF", 35_000).unwrap();
        assert_eq!(names(&c.tick(60_000)), ["END"]);
        assert!(c.channels[&1].lanes[&20].trial.is_empty());
        run(&mut c, "LANE SET 1-20 AUTO ON", 60_000).unwrap();
        assert_eq!(c.info(Some(at(20)), 0).unwrap(), before, "the lane is as it was");
        // Without LOOP it ends with the last song.
        run(&mut c, "LANE SET 1-20 LOOP OFF", 60_000).unwrap();
        run(&mut c, "PLAY 1-20 PREVIEW PLAN 2", 60_000).unwrap();
        assert_eq!(names(&c.tick(80_000)), ["END"]);
    }

    /// Requirements: RP-99, RP-136 (#227, #220): a preview stops where the lane would go over to another.
    #[test]
    fn a_preview_on_an_auto_lane_that_hands_over_ends_with_its_mix() {
        let mut c = core();
        queue(&mut c, &["LOADBG 1-20 goals/a LENGTH 10000", "LOADBG 1-20 goals/b LENGTH 10000 AUTO MIX 0", "LOADBG 1-20 goals/a LENGTH 10000"]);
        run(&mut c, "LANE SET 1-20 THEN 1-60 MIX 0", 0).unwrap();
        let before = c.info(Some(at(20)), 0).unwrap();
        run(&mut c, "PLAY 1-20 PREVIEW PLAN 1", 0).unwrap();
        let mut heard = vec![];
        for now in (0..60_000).step_by(500) {
            heard.extend(c.tick(now).events.iter().filter(|e| e.name == "PLAY").map(|e| e.body["clip"].clone()));
        }
        assert_eq!(heard, ["goals/b"], "the rest of the mix, and nothing after it");
        assert!(c.channels[&1].lanes[&20].trial.is_empty());
        assert_eq!(c.info(Some(at(20)), 60_000).unwrap(), before, "the lane is as it was");
    }

    /// Requirements: RP-84.
    #[test]
    fn an_end_point_fades_the_song_out_before_it_and_holds_by_the_audio() {
        let mut c = audio_core();
        c.apply(&Command::EndPoint { addr: at(60), clip: "goals/a".into(), ms: Some(Some(40_000)) }, 0).unwrap();
        let (_, fx) = c.apply(&play("goals/a", 60), 0).unwrap();
        assert_eq!(fx.events[0].body["length"], 40_000);
        // The file's real length from the audio does not move the end point.
        c.heard(at(60), 38_000, Some(103_000), 38_000);
        assert_eq!(c.info(Some(at(60)), 38_000).unwrap()["foreground"]["length"], 40_000);
        assert!(c.tick(38_999).events.is_empty());
        let fx = c.tick(39_000);
        assert_eq!(names(&fx), ["END", "WAITING"]);
        assert!(fx.audio.contains(&Audio::Stop { lane: at(60), fade: END_FADE }), "{:?}", fx.audio);
        // A start point at or past it is refused; NONE takes it off and the song plays to its end.
        assert_eq!(c.apply(&Command::Start { addr: at(60), clip: "goals/a".into(), ms: Some(40_000) }, 0).unwrap_err(), 403);
        c.apply(&Command::EndPoint { addr: at(60), clip: "goals/a".into(), ms: Some(None) }, 0).unwrap();
        let (_, fx) = c.apply(&play("goals/a", 60), 50_000).unwrap();
        assert_eq!(fx.events[0].body["length"], 100_000);
    }

    /// Requirements: RP-84.
    #[test]
    fn an_auto_lane_leaves_a_song_at_its_end_point_over_its_mix_alone() {
        for mix in [0, 300, 2_000] {
            let mut c = core();
            c.lane(at(20)).unwrap().auto = true;
            c.lane(at(20)).unwrap().mix = mix;
            for clip in ["goals/a", "goals/b"] {
                c.apply(
                    &Command::LoadBg { addr: at(20), clip: clip.into(), seek: None, mix: None, at: None, replace: false, piece: Default::default() },
                    0,
                )
                .unwrap();
            }
            c.apply(&Command::EndPoint { addr: at(20), clip: "goals/a".into(), ms: Some(Some(40_000)) }, 0).unwrap();
            c.apply(
                &Command::Play { addr: at(20), clip: None, seek: None, mix: None, preview: false, once: false, shape: None, transition: None },
                0,
            )
            .unwrap();
            assert!(c.tick(39_999 - mix).audio.is_empty(), "MIX {mix}");
            let fx = c.tick(40_000 - mix);
            assert_eq!(
                fx.audio,
                [Audio::Stop { lane: at(20), fade: mix }, Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: mix }]
            );
        }
    }

    /// Requirements: RP-85.
    #[test]
    fn shuffle_keeps_the_cue_and_gives_the_waiting_songs_a_new_order() {
        let mut c = core();
        for n in 0..8 {
            c.media.insert(format!("p/{n}"), ClipInfo { length: 1000, title: None, artist: None, art: None, ..Default::default() });
            c.apply(&load(&format!("p/{n}"), 20), 0).unwrap();
        }
        let before = list(&c, 20);
        let mut orders = BTreeSet::new();
        for t in 1..20 {
            let (_, fx) = c.apply(&Command::Shuffle(at(20)), t * 1000).unwrap();
            let now = list(&c, 20);
            assert_eq!(now[0], "p/0", "the cue stays");
            let mut sorted = now.clone();
            sorted.sort();
            assert_eq!(sorted, before, "the same songs");
            if !fx.events.is_empty() {
                assert_eq!(names(&fx), ["WAITING"]);
            }
            orders.insert(now);
        }
        assert!(orders.len() > 10, "a new order each time, mostly: {}", orders.len());
    }

    /// Requirements: RP-101.
    #[test]
    fn a_shuffled_lane_plays_each_song_once_a_round() {
        // As a press lane and as one that runs by itself; one mix among the songs.
        for auto in [false, true] {
            let mut c = core();
            for n in 0..6 {
                c.media.insert(format!("p/{n}"), ClipInfo { length: 1000, title: None, artist: None, art: None, ..Default::default() });
                let line = format!("LOADBG 1-60 p/{n}{}", if n == 3 { " AUTO" } else { "" });
                let Ok(cmd) = crate::line::parse(&line).cmd else { panic!("{line}") };
                c.apply(&cmd, 0).unwrap();
            }
            c.apply(&set_auto(60, auto, Some(0)), 0).unwrap();
            let set = |c: &mut Core, what: &str| {
                let Ok(cmd) = crate::line::parse(&format!("LANE SET 1-60 {what}")).cmd else { panic!("{what}") };
                c.apply(&cmd, 77).unwrap()
            };
            set(&mut c, "LOOP ON");
            set(&mut c, "SHUFFLE ON");
            assert_eq!(c.info(Some(at(60)), 0).unwrap()["shuffle"], true);
            assert_eq!(list(&c, 60)[0], "p/0", "the next one stays");
            let (mut now, mut heard, mut rounds) = (1_000, Vec::new(), BTreeSet::new());
            for _ in 0..12 {
                for i in 0..6 {
                    if c.channels[&1].lanes[&60].fg.is_none() {
                        c.apply(&press(60), now).unwrap();
                    }
                    heard.push(c.channels[&1].lanes[&60].fg.as_ref().unwrap().clip.clone());
                    if auto && i == 5 {
                        // what the edge would be told is what comes
                        let next = Core::next_clip(&c.channels[&1].lanes[&60]).unwrap().to_string();
                        assert_ne!(Some(&next), heard.last(), "not the same twice in a row");
                        c.tick(now + 1_000);
                        assert_eq!(c.channels[&1].lanes[&60].fg.as_ref().unwrap().clip, next);
                    } else {
                        c.tick(now + 1_000);
                    }
                    now += 1_000;
                }
                let round = std::mem::take(&mut heard);
                assert_eq!(round.iter().collect::<BTreeSet<_>>().len(), 6, "each once: {round:?}");
                let i = round.iter().position(|x| x == "p/2").unwrap();
                assert_eq!(round.get(i + 1).map(String::as_str), Some("p/3"), "the mix is whole: {round:?}");
                rounds.insert(round);
            }
            assert!(rounds.len() > 6, "a new order each round: {}", rounds.len());
        }
        // Without LOOP it stops when all have played.
        let mut c = core();
        for n in ["goals/a", "goals/b"] {
            c.apply(&load(n, 60), 0).unwrap();
        }
        let Ok(on) = crate::line::parse("LANE SET 1-60 SHUFFLE ON").cmd else { panic!() };
        c.apply(&on, 0).unwrap();
        for t in 0..2 {
            c.apply(&press(60), t).unwrap();
            c.apply(&stop(60, 0), t).unwrap();
        }
        assert_eq!(c.apply(&press(60), 9).unwrap_err(), 404);
    }

    fn say(c: &mut Core, line: &str) -> Result<Fx, u16> {
        let Ok(cmd) = crate::line::parse(line).cmd else { panic!("{line}") };
        c.apply(&cmd, 0).map(|(_, fx)| fx)
    }
    /// Lane 60 with p/0 to p/4.
    fn five() -> Core {
        let mut c = core();
        for n in 0..5 {
            c.media.insert(format!("p/{n}"), ClipInfo { length: 1000, title: None, artist: None, art: None, ..Default::default() });
            say(&mut c, &format!("LOADBG 1-60 p/{n}")).unwrap();
        }
        c
    }
    /// The plan of lane 60, as a screen draws it: in the order of the places; `>` is before the next song, `*` before the one
    /// that plays.
    fn plan(c: &Core) -> String {
        let v = c.info(Some(at(60)), 0).unwrap();
        let mut all: Vec<(String, Value)> = v["played"].as_array().unwrap().iter().rev().map(|x| (String::new(), x.clone())).collect();
        if !v["foreground"].is_null() {
            all.push(("*".into(), v["foreground"].clone()));
        }
        if !v["background"].is_null() {
            all.push((">".into(), v["background"].clone()));
        }
        all.extend(v["waiting"].as_array().unwrap().iter().map(|x| (String::new(), x.clone())));
        if all.iter().any(|(_, x)| x.get("place").is_some()) {
            all.sort_by_key(|(_, x)| x["place"].as_u64().expect("every song has a place"));
        }
        all.iter().map(|(m, x)| format!("{m}{}", x["clip"].as_str().unwrap().trim_start_matches("p/"))).collect::<Vec<_>>().join(" ")
    }

    /// Requirements: RP-100.
    #[test]
    fn a_song_chosen_is_next_and_the_plan_keeps_its_order() {
        let mut c = five();
        say(&mut c, "CUE 1-60 4").unwrap();
        assert_eq!(plan(&c), "0 1 2 >3 4");
        say(&mut c, "CUE 1-60 2").unwrap();
        assert_eq!((plan(&c), list(&c, 60).len()), ("0 >1 2 3 4".into(), 4));
        // While a song plays, too: it goes on from the one chosen.
        say(&mut c, "PLAY 1-60").unwrap();
        assert_eq!(plan(&c), "0 *1 >2 3 4");
        say(&mut c, "CUE 1-60 5").unwrap();
        assert_eq!(plan(&c), "0 *1 2 3 >4");
        say(&mut c, "CUE 1-60 1").unwrap();
        assert_eq!(plan(&c), ">0 *1 2 3 4");
        assert_eq!(say(&mut c, "CUE 1-60 2").unwrap_err(), 403, "it plays");
        say(&mut c, "STOP 1-60 MIX 0").unwrap();
        assert_eq!((plan(&c), list(&c, 60).join(" ")), (">0 1 2 3 4".into(), "p/0 p/1 p/2 p/3 p/4".into()));
        assert!(!c.info(Some(at(60)), 0).unwrap().to_string().contains("place"), "in its order again, it needs no places");
        for bad in ["CUE 1-60 0", "CUE 1-60 6", "MOVE 1-60 PLAN 5 2 COUNT 2", "MOVE 1-60 PLAN 1 6", "CLEAR 1-60 PLAN 6", "LOADBG 1-60 p/1 PLAN 7"] {
            assert_eq!(say(&mut c, bad).unwrap_err(), 403, "{bad}");
        }
    }

    /// Requirements: RP-102.
    #[test]
    fn the_plan_is_edited_by_its_places() {
        let mut c = five();
        say(&mut c, "CUE 1-60 3").unwrap();
        assert_eq!(plan(&c), "0 1 >2 3 4");
        let mut does = |line: &str, want: &str| {
            say(&mut c, line).unwrap_or_else(|e| panic!("{line}: {e}"));
            assert_eq!(plan(&c), want, "{line}");
        };
        does("MOVE 1-60 PLAN 1 2", "1 0 >2 3 4");
        does("MOVE 1-60 PLAN 5 1", "4 1 0 >2 3");
        does("MOVE 1-60 PLAN 1 5", "1 0 >2 3 4");
        does("MOVE 1-60 PLAN 1 3", "0 >2 1 3 4"); // behind the next one: it waits again
        does("MOVE 1-60 PLAN 3 2", "0 >1 2 3 4"); // right before the next one: it is played before it
        does("MOVE 1-60 PLAN 2 5", "0 >2 3 4 1"); // the next one itself: the one after it is next
        does("CLEAR 1-60 PLAN 1", ">2 3 4 1");
        does("CLEAR 1-60 PLAN 1 COUNT 2", ">4 1");
        does("LOADBG 1-60 p/0 PLAN 2", ">4 0 1");
        does("LOADBG 1-60 p/3 SEEK 100 LENGTH 200 PLAN 3 REPLACE", ">4 0 3");
        does("PLAY 1-60", "*4 >0 3");
        does("LOADBG 1-60 p/2 PLAN 1", "2 *4 >0 3");
        does("MOVE 1-60 PLAN 4 2", "2 3 *4 >0");
        assert_eq!(say(&mut c, "MOVE 1-60 PLAN 3 1").unwrap_err(), 403, "it plays");
        assert_eq!(say(&mut c, "CLEAR 1-60 PLAN 3").unwrap_err(), 403);
        say(&mut c, "MOVE 1-60 PLAN 1 1 COUNT 2 TO 1-50").unwrap();
        assert_eq!((plan(&c), list(&c, 50).join(" ")), ("*4 >0".into(), "p/2 p/3".into()));
        // Nothing next: what is added is.
        say(&mut c, "PLAY 1-60 p/1").unwrap();
        say(&mut c, "CLEAR 1-60 1").unwrap();
        say(&mut c, "STOP 1-60 MIX 0").unwrap();
        say(&mut c, "LOADBG 1-60 p/2 PLAN 3").unwrap();
        assert_eq!(plan(&c), "4 1 >2");
    }

    /// Requirements: RP-101.
    #[test]
    fn shuffle_leaves_the_plan_as_it_is() {
        let mut c = five();
        say(&mut c, "LANE SET 1-60 SHUFFLE ON LOOP ON").unwrap();
        let order = |c: &Core| plan(c).replace(['>', '*'], "");
        let mut jumped = false;
        for i in 0..40 {
            assert_eq!(order(&c), "0 1 2 3 4", "after {i}");
            say(&mut c, "PLAY 1-60").unwrap();
            assert_eq!(order(&c), "0 1 2 3 4", "playing {i}");
            let at = |m: char| plan(&c).split(' ').position(|x| x.starts_with(m));
            jumped |= at('>').zip(at('*')).is_some_and(|(n, p)| n != p + 1);
            say(&mut c, "STOP 1-60 MIX 0").unwrap();
        }
        assert!(jumped, "the next one is not the one after it");
        // An edit moves the song and does not choose it; a choice is the next one.
        let next = list(&c, 60)[0].clone();
        say(&mut c, "MOVE 1-60 PLAN 1 5").unwrap();
        assert_eq!((order(&c), list(&c, 60)[0].clone()), ("1 2 3 4 0".into(), next));
        say(&mut c, "CUE 1-60 5").unwrap();
        assert_eq!(plan(&c), "1 2 3 4 >0");
        // Off: on from there, in the order of the plan.
        say(&mut c, "CUE 1-60 3").unwrap();
        say(&mut c, "LANE SET 1-60 SHUFFLE OFF").unwrap();
        assert_eq!((plan(&c), list(&c, 60).join(" ")), ("1 2 >3 4 0".into(), "p/3 p/4 p/0".into()));
        // Off while a song plays.
        say(&mut c, "LANE SET 1-60 SHUFFLE ON").unwrap();
        say(&mut c, "PLAY 1-60").unwrap();
        say(&mut c, "CUE 1-60 1").unwrap();
        say(&mut c, "LANE SET 1-60 SHUFFLE OFF").unwrap();
        assert_eq!(plan(&c), ">1 2 *3 4 0");
        say(&mut c, "STOP 1-60 MIX 0").unwrap();
        assert_eq!((plan(&c), list(&c, 60).join(" ")), (">1 2 3 4 0".into(), "p/1 p/2 p/3 p/4 p/0".into()));
    }

    /// Requirements: RP-104.
    #[test]
    fn a_stop_holds_the_song_for_the_next_press() {
        let mut c = five();
        let mut say = |t: u64, line: &str| {
            let Ok(cmd) = crate::line::parse(line).cmd else { panic!("{line}") };
            c.apply(&cmd, t).map(|(_, fx)| (fx, plan(&c))).unwrap_or_else(|e| panic!("{line}: {e}"))
        };
        say(0, "LANE SET 1-60 HOLD ON");
        say(0, "PLAY 1-60");
        let (fx, p) = say(400, "STOP 1-60 MIX 300");
        assert_eq!((names(&fx), p.as_str()), (vec!["PAUSE"], "*0 >1 2 3 4"));
        assert_eq!(fx.audio, [Audio::Pause { lane: at(60), fade: 300 }, Audio::Hush { fade: 300 }]);
        let (fx, _) = say(9_000, "PLAY 1-60");
        assert_eq!((names(&fx), fx.events[0].body["position"].clone()), (vec!["RESUME"], json!(700)), "on from where it fell silent");
        // A second STOP ends it, as does another song chosen; a preview is never held.
        say(9_100, "STOP 1-60");
        assert_eq!(say(9_200, "STOP 1-60").1, "0 >1 2 3 4");
        say(9_300, "PLAY 1-60");
        say(9_400, "STOP 1-60");
        assert_eq!(say(9_500, "CUE 1-60 4").1, "0 1 2 >3 4");
        say(9_600, "PLAY 1-60 p/0 PREVIEW");
        assert_eq!(say(9_700, "STOP 1-60").1, "0 1 2 >3 4");
        // Off: as before.
        say(9_800, "LANE SET 1-60 HOLD OFF");
        say(9_900, "PLAY 1-60");
        assert_eq!(say(9_950, "STOP 1-60").1, "0 1 2 3 >4");
    }

    /// Requirements: RP-104.
    #[test]
    fn a_covered_song_stopped_is_held_too() {
        let mut c = five();
        for l in ["LANE SET 1-20 HOLD ON RESUME ON", "PLAY 1-20 p/0", "PLAY 1-60", "STOP 1-20 MIX 800", "STOP 1-60 MIX 800"] {
            say(&mut c, l).unwrap();
        }
        assert_eq!(c.channels[&1].lanes[&20].fg.as_ref().unwrap().run, Run::Paused, "Stop music, with the goal over it: it stays silent");
        assert!(c.held(at(20)));
        let mut fx = Fx::default();
        c.end_held(&mut fx);
        assert_eq!(names(&fx)[0], "END");
        assert!(c.channels[&1].lanes[&20].fg.is_none());
        // A lane is taken away with the song it holds.
        for l in ["PLAY 1-20 p/1", "STOP 1-20", "LANE REMOVE 1-20"] {
            say(&mut c, l).unwrap();
        }
        assert!(!c.channels[&1].lanes.contains_key(&20));
    }

    /// Requirements: RP-100.
    #[test]
    fn what_is_chosen_waits_for_the_mix_that_plays() {
        let mut c = five();
        say(&mut c, "CLEAR 1-60 2").unwrap();
        say(&mut c, "LOADBG 1-60 p/1 AUTO PLAN 2").unwrap();
        say(&mut c, "PLAY 1-60").unwrap();
        say(&mut c, "CUE 1-60 5").unwrap();
        assert_eq!(list(&c, 60).join(" "), "p/1 p/4", "the rest of the mix first");
        c.tick(1_000);
        assert_eq!(c.channels[&1].lanes[&60].fg.as_ref().unwrap().clip, "p/1");
        c.tick(2_000);
        assert_eq!(plan(&c), "0 1 2 3 >4");
    }

    /// Requirements: RP-98.
    #[test]
    fn shuffle_keeps_a_mix_together() {
        let mut c = core();
        for n in 0..8 {
            c.media.insert(format!("p/{n}"), ClipInfo { length: 1000, title: None, artist: None, art: None, ..Default::default() });
            let line = format!("LOADBG 1-20 p/{n}{}", if n == 3 || n == 4 { " LENGTH 500 AUTO" } else { "" });
            let Ok(cmd) = crate::line::parse(&line).cmd else { panic!("{line}") };
            c.apply(&cmd, 0).unwrap();
        }
        let mut orders = BTreeSet::new();
        for t in 1..20 {
            c.apply(&Command::Shuffle(at(20)), t * 1000).unwrap();
            let now = list(&c, 20);
            assert_eq!(now[0], "p/0", "the cue stays");
            let i = now.iter().position(|x| x == "p/2").unwrap();
            assert_eq!(now[i..i + 3], ["p/2", "p/3", "p/4"], "the mix moves whole");
            orders.insert(now);
        }
        assert!(orders.len() > 10);
    }

    #[test]
    fn by_the_audio_a_song_longer_than_its_metadata_ends_on_its_real_end() {
        let mut c = audio_core();
        c.apply(&play("goals/a", 60), 0).unwrap();
        // The file is 103 s, not the 100 s the index says.
        c.heard(at(60), 99_000, Some(103_000), 99_000);
        assert!(c.tick(100_500).events.is_empty(), "past the metadata's end it plays on");
        assert_eq!(c.info(Some(at(60)), 100_500).unwrap()["foreground"]["length"], 103_000);
        c.heard(at(60), 102_990, Some(103_000), 102_990);
        let fx = c.ended(at(60), 103_000);
        assert_eq!(names(&fx), ["END", "WAITING"]);
        assert_eq!(fx.events[0].body["reason"], "FINISHED");
        assert!(c.ended(at(60), 103_100).events.is_empty(), "once");
    }

    #[test]
    fn by_the_audio_a_song_shorter_than_its_metadata_ends_when_its_sound_runs_out() {
        let mut c = audio_core();
        c.apply(&play("goals/a", 60), 0).unwrap();
        c.heard(at(60), 95_000, None, 95_000);
        assert!(c.tick(95_100).events.is_empty());
        let fx = c.ended(at(60), 95_100);
        assert_eq!(fx.events[0].body["reason"], "FINISHED");
        assert!(c.running(95_100).is_empty());
    }

    #[test]
    fn by_the_audio_auto_mixes_n_ms_before_the_real_end() {
        let mut c = audio_core();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        // A slow start: 600 ms before the first sound, and the file is 101 s long.
        c.heard(at(20), 0, Some(101_000), 600);
        c.heard(at(20), 50_000, Some(101_000), 50_600);
        assert!(c.tick(100_000 - AUTO_MIX).events.is_empty(), "the clock's moment is too early");
        assert!(c.tick(101_000 + 600 - AUTO_MIX - 1).events.is_empty());
        let fx = c.tick(101_000 + 600 - AUTO_MIX);
        assert_eq!(
            fx.audio,
            [Audio::Stop { lane: at(20), fade: AUTO_MIX }, Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: AUTO_MIX }]
        );
    }

    #[test]
    fn by_the_audio_auto_and_loop_crossfade_into_song_1_before_the_real_end() {
        let mut c = audio_core();
        assert!(c.channels[&1].lanes[&20].looping);
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        c.heard(at(20), 0, Some(101_000), 600);
        assert!(c.tick(100_000 - AUTO_MIX).events.is_empty(), "the clock's moment is too early");
        let fx = c.tick(101_000 + 600 - AUTO_MIX);
        assert_eq!(
            fx.audio,
            [Audio::Stop { lane: at(20), fade: AUTO_MIX }, Audio::Start { lane: at(20), clip: "goals/a".into(), from: 0, fade_in: AUTO_MIX }]
        );
    }

    #[test]
    fn a_hand_over_goes_by_the_audio_and_mix_0_waits_for_the_sound_to_run_out() {
        let mut c = audio_core();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/b", 60), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        run(&mut c, "LANE SET 1-60 THEN 1-20 MIX 4000", 0).unwrap();
        c.apply(&press(60), 0).unwrap();
        c.heard(at(60), 50_000, Some(101_000), 50_600);
        assert!(c.tick(101_600 - 4_000 - 1).events.is_empty());
        let fx = c.tick(101_600 - 4_000);
        assert_eq!(names(&fx)[0], "HANDOVER");
        assert_eq!(
            fx.audio,
            [Audio::Stop { lane: at(60), fade: 4_000 }, Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: 4_000 }]
        );

        c.apply(&stop(20, 0), 100_000).unwrap();
        run(&mut c, "LANE SET 1-60 THEN 1-20 MIX 0", 100_000).unwrap();
        c.apply(&press(60), 100_000).unwrap();
        let length = c.lane(at(60)).unwrap().fg.as_ref().unwrap().length;
        c.heard(at(60), length - 100, None, 100_000 + length - 100);
        assert!(c.tick(100_000 + length + 50).audio.is_empty(), "its last sound is still to come");
        let fx = c.ended(at(60), 100_000 + length + 60);
        assert_eq!(fx.audio[1], Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: 0 }, "it loops");
    }

    /// Requirements: RP-56. As the goal lanes of the shipped game types are (#428).
    #[test]
    fn a_lane_that_starts_over_and_hands_over_does_both() {
        let mut c = core();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        run(&mut c, "LANE SET 1-60 LOOP ON THEN 1-20 MIX 4000", 0).unwrap();
        c.apply(&press(60), 0).unwrap();
        let fx = c.tick(100_000 - 4_000);
        assert_eq!(names(&fx)[0], "HANDOVER", "its last song goes over to the break music, and not into its first");
        assert_eq!(c.lane(at(60)).unwrap().bg.as_ref().map(|b| b.clip.as_str()), Some("goals/a"), "which is ready for the next goal");
        assert!(c.lane(at(60)).unwrap().fg.is_none());
    }

    #[test]
    fn a_song_that_hands_over_does_not_fade_out_by_itself_as_well() {
        let mut c = core();
        run(&mut c, "LOADBG 1-60 goals/a LENGTH 20000 FADE 5000", 0).unwrap();
        run(&mut c, "LANE SET 1-60 THEN 1-20 MIX 2000", 0).unwrap();
        run(&mut c, "LOADBG 1-20 goals/b", 0).unwrap();
        run(&mut c, "PLAY 1-60", 0).unwrap();
        assert!(c.tick(17_999).audio.is_empty());
        assert_eq!(c.tick(18_000).audio.len(), 2);
        // With nothing to go over to it fades as it is set.
        run(&mut c, "LOADBG 1-60 goals/a LENGTH 20000 FADE 5000", 20_000).unwrap();
        run(&mut c, "STOP 1-20", 20_000).unwrap();
        run(&mut c, "PLAY 1-60", 20_000).unwrap();
        c.lane(at(20)).unwrap().bg = None;
        c.lane(at(20)).unwrap().waiting.clear();
        assert_eq!(c.tick(35_000).audio, [Audio::FadeOut { lane: at(60), fade: 5_000 }]);
        let fx = c.tick(40_000);
        assert_eq!((names(&fx)[0], fx.warnings.len()), ("END", 1));
    }

    #[test]
    fn a_song_that_fails_hands_over_at_once_and_two_failing_lanes_stop() {
        let mut c = core();
        c.apply(&set_loop(60, true), 0).unwrap();
        c.apply(&set_loop(20, true), 0).unwrap();
        c.apply(&set_auto(20, false, None), 0).unwrap();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        run(&mut c, "LANE SET 1-60 THEN 1-20 MIX 4000", 0).unwrap();
        run(&mut c, "LANE SET 1-20 THEN 1-60 MIX 4000", 0).unwrap();
        c.apply(&press(60), 0).unwrap();
        let fx = c.failed(at(60), 100);
        assert!(fx.audio.contains(&Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: 0 }));
        let fx = c.failed(at(20), 200);
        assert!(!fx.audio.iter().any(|a| matches!(a, Audio::Start { .. })) && c.playing().is_empty());
        // Two that play go round and round.
        c.apply(&press(60), 1_000).unwrap();
        for now in 1..100 {
            c.tick(now * 10_000);
        }
        assert_eq!(c.playing().len(), 1);
    }

    #[test]
    fn lanes_started_together_do_not_end_the_songs_they_hold() {
        let mut c = core();
        for line in
            ["LOADBG 1-20 goals/a", "PLAY 1-20", "LOADBG 1-40 goals/b", "PLAY 1-40", "PAUSE 1-40", "LANE SET 1-30 WITH 1-20 1-40", "PLAY 1-30"]
        {
            run(&mut c, line, 0).unwrap();
        }
        assert_eq!(c.running(0).iter().map(|(a, _)| *a).collect::<Vec<_>>(), [at(20), at(40)]);
    }

    #[test]
    fn a_sound_effect_started_with_a_shortcut_is_there_for_the_next_press_too() {
        let mut c = core();
        for line in ["LANE ADD 2-20 Horn LOOP ON", "LOADBG 2-20 goals/b", "LOADBG 1-60 goals/a", "LOADBG 1-60 goals/a", "LOADBG 1-60 goals/a"] {
            run(&mut c, line, 0).unwrap();
        }
        run(&mut c, "LANE SET 1-60 WITH 2-20", 0).unwrap();
        let horn = Addr { channel: 2, layer: Some(20) };
        for now in [0, 100_000] {
            let fx = run(&mut c, "PLAY 1-60", now).unwrap();
            assert!(fx.warnings.is_empty(), "{:?}", fx.warnings);
            assert!(fx.audio.contains(&Audio::Start { lane: horn, clip: "goals/b".into(), from: 0, fade_in: 0 }));
            let l = c.lane(horn).unwrap();
            assert!(l.fg.as_ref().is_some_and(|f| !f.alongside), "the groups play together of themselves");
            run(&mut c, "STOP 2-20", now + 50_000).unwrap();
            run(&mut c, "STOP 1-60", now + 50_000).unwrap();
        }
    }

    #[test]
    fn a_hand_over_between_two_spotify_songs_dips_and_the_next_is_held_ready_from_the_press() {
        let mut c = spotify_core();
        run(&mut c, &format!("LOADBG 1-20 {SB}"), 0).unwrap();
        run(&mut c, &format!("LOADBG 1-60 {SA}"), 0).unwrap();
        run(&mut c, "LANE SET 1-60 THEN 1-20 MIX 4000", 0).unwrap();
        let fx = run(&mut c, "PLAY 1-60", 0).unwrap();
        assert!(fx.audio.contains(&Audio::Cue { lane: at(20), clip: SB.into(), from: 0 }));
        let fx = run(&mut c, "PLAY 1-60 THEN", 10_000).unwrap();
        let start = Audio::Start { lane: at(20), clip: SB.into(), from: 0, fade_in: 2_000 };
        assert_eq!(fx.audio, [Audio::Stop { lane: at(60), fade: 2_000 }, start]);
        assert_eq!(fx.events.iter().find(|e| e.name == "PLAY").unwrap().body["mix"], "dip");
        // Two Spotify songs cannot start with one press.
        run(&mut c, &format!("LOADBG 1-60 {SA}"), 20_000).unwrap();
        run(&mut c, &format!("LOADBG 2-10 {SB}"), 20_000).unwrap();
        run(&mut c, "LANE SET 1-60 THEN OFF WITH 2-10", 20_000).unwrap();
        let fx = run(&mut c, "PLAY 1-60", 20_000).unwrap();
        assert_eq!(fx.warnings.len(), 1);
        assert!(c.lane(Addr { channel: 2, layer: Some(10) }).unwrap().fg.is_none());
    }

    #[test]
    fn by_the_audio_an_auto_song_that_ends_early_goes_on_at_once() {
        let mut c = audio_core();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        c.heard(at(20), 80_000, None, 80_000);
        let fx = c.ended(at(20), 80_000);
        assert_eq!(fx.audio[1], Audio::Start { lane: at(20), clip: "goals/b".into(), from: 0, fade_in: 0 }, "gapless");
    }

    #[test]
    fn by_the_audio_a_song_not_heard_of_goes_by_the_clock() {
        let mut c = audio_core();
        c.apply(&play("goals/a", 60), 0).unwrap();
        c.heard(at(60), 90_000, None, 90_000);
        // Nothing more from the audio (no output, say): 2 s on, the clock rules again.
        assert!(c.tick(90_000 + HEARD_STALE - 1).events.is_empty());
        assert_eq!(names(&c.tick(100_000)), ["END", "WAITING"]);
    }

    #[test]
    fn by_the_clock_what_the_audio_says_is_ignored() {
        let mut c = core();
        c.apply(&play("goals/a", 60), 0).unwrap();
        c.heard(at(60), 10_000, Some(200_000), 50_000);
        assert!(c.ended(at(60), 50_000).events.is_empty());
        assert_eq!(c.running(50_000), [(at(60), 50_000)]);
        assert_eq!(names(&c.tick(100_000)), ["END", "WAITING"]);
    }

    fn spotify_core() -> Core {
        let mut c = core();
        for n in [SA, SB] {
            c.media.insert(n.into(), ClipInfo { length: 200_000, title: None, artist: None, art: None, ..Default::default() });
        }
        c
    }

    /// Requirements: RP-130.
    #[test]
    fn the_music_is_low_while_a_desk_talks_and_then_as_it_was() {
        let duck = |c: &Core| c.channels.values().map(|c| c.duck).collect::<Vec<_>>();
        let mut c = Core::with_channels([1, 2, 3]);
        c.add_pfl(0.0);
        say(&mut c, "MIXER 2 DUCK 0.6").unwrap();
        say(&mut c, "MIXER 3 DUCK 0.1").unwrap();
        assert_eq!(c.talk_start("desk", Some(PFL), 0.2), Err(None), "not in the headphones");
        assert_eq!(c.talk_start("desk", Some(4), 0.2), Err(None));
        let fx = c.talk_start("desk", None, 0.2).unwrap();
        assert_eq!(fx.audio.last(), Some(&Audio::Talk { channel: Some(1) }), "the first one");
        assert_eq!(fx.audio.len(), 3, "a channel that is lower already stays there: {:?}", fx.audio);
        assert_eq!(duck(&c), [0.2, 0.2, 0.1, 1.0]);
        assert_eq!(c.info(None, 0).unwrap()["talking"], json!({"screen": "desk", "channel": 1}));
        // one at a time, and only who talks ends it
        assert_eq!(c.talk_start("tablet", None, 0.2), Err(Some("desk".into())));
        assert!(c.talk_end("tablet").audio.is_empty());
        // a restart now must not keep the music low
        assert_eq!([1, 2, 3].map(|n| c.duck_kept(n)), [1.0, 0.6, 0.1]);
        assert_eq!(crate::state::mixer(&c)[&2].duck, 0.6);
        // someone sets a level by hand: it stays
        say(&mut c, "MIXER 1 DUCK 0.5").unwrap();
        assert_eq!(c.duck_kept(1), 0.5);
        let fx = c.talk_end("desk");
        assert_eq!(duck(&c), [0.5, 0.6, 0.1, 1.0]);
        assert_eq!(fx.audio.last(), Some(&Audio::Talk { channel: None }));
        assert!(c.info(None, 0).unwrap().get("talking").is_none());
    }

    /// Requirements: RP-132. The lane lends its level: the player is as loud as it, before the fader's way to the arena.
    #[test]
    fn a_lane_lends_its_level_and_the_channels_loudness_to_the_player() {
        let mut c = core();
        c.add_pfl(0.0);
        say(&mut c, "MIXER 1 LOUDNESS -14").unwrap();
        say(&mut c, "MIXER 1-60 VOLUME 0.5").unwrap();
        let volume = |level| Audio::Level { target: Addr::PLAYER, prop: MixerProp::Volume, level, ms: 0 };
        let fx = say(&mut c, "PLAY PFL goals/a LANE 1-60").unwrap();
        let start = Audio::Start { lane: Addr::PLAYER, clip: "goals/a".into(), from: 0, fade_in: 0 };
        assert_eq!(fx.audio, [volume(0.5), Audio::Loudness { channel: PFL, target: Some(-14.0) }, start.clone()]);
        let fx = say(&mut c, "PLAY PFL goals/a").unwrap();
        let stop = Audio::Stop { lane: Addr::PLAYER, fade: 0 };
        assert_eq!(fx.audio, [stop, volume(1.0), Audio::Loudness { channel: PFL, target: None }, start]);
        assert!(c.channels[&1].lanes[&60].played.is_empty() && c.pfl.is_empty());
        // The song listened to keeps its level when one is put after it, and a refused command changes nothing.
        say(&mut c, "PLAY PFL goals/a LANE 1-60").unwrap();
        assert!(say(&mut c, "LOADBG PFL goals/b SEEK 99999999 AUTO").is_err());
        assert_eq!(c.lane(Addr::PLAYER).unwrap().volume, 0.5);
        assert!(say(&mut c, "LOADBG PFL goals/b AUTO").unwrap().audio.is_empty());
        assert_eq!(c.lane(Addr::PLAYER).unwrap().volume, 0.5);
        say(&mut c, "CLEAR PFL").unwrap();
        assert!(say(&mut c, "LOADBG PFL goals/b SEEK 99999999").is_err());
        assert_eq!(c.lane(Addr::PLAYER).unwrap().volume, 0.5);
        say(&mut c, "LOADBG PFL goals/b").unwrap();
        assert_eq!(c.lane(Addr::PLAYER).unwrap().volume, 1.0);
    }

    /// RP-133: a server without `--sound` has its outputs `off`, and the headphones are not refused for it.
    #[test]
    fn without_sound_the_headphones_are_not_refused() {
        let mut c = core();
        c.add_pfl(0.0);
        c.set_outputs(PFL, vec![OutputState::new("jack", false)]);
        c.set_output(PFL, 1, "off", None, None, 0);
        assert!(c.pfl_silent().is_some());
        c.no_sound = true;
        assert_eq!(c.pfl_silent(), None);
    }

    /// Requirements: RP-158. A channel in the headphones has all its lanes there, also those that come later.
    #[test]
    fn a_channel_with_pfl_has_all_its_lanes_in_the_headphones() {
        let mut c = core();
        c.add_pfl(0.0);
        let pfl = |fx: &Fx| -> Vec<(String, bool)> {
            fx.audio.iter().filter_map(|a| if let Audio::Pfl { lane, on } = a { Some((lane.to_string(), *on)) } else { None }).collect()
        };
        let own = say(&mut c, "MIXER 1-60 PFL ON").unwrap();
        assert_eq!(pfl(&own), [("1-60".to_string(), true)]);
        let others = c.channels[&1].lanes.len() - 1;
        let fx = say(&mut c, "MIXER 1 PFL ON").unwrap();
        assert!(pfl(&fx).len() == others && pfl(&fx).iter().all(|(a, on)| a.starts_with("1-") && a != "1-60" && *on), "not twice: {:?}", fx.audio);
        assert_eq!(pfl(&say(&mut c, "MIXER 1-60 PFL OFF").unwrap()), [], "it is there with its channel");
        assert_eq!(pfl(&say(&mut c, "LANE ADD 1-77 New").unwrap()), [("1-77".to_string(), true)]);
        assert_eq!(pfl(&say(&mut c, "LANE MOVE 1-77 2-77").unwrap()), [("1-77".to_string(), false)]);
        assert_eq!(pfl(&say(&mut c, "LANE MOVE 2-77 1-78").unwrap()), [("1-78".to_string(), true)]);
        assert_eq!(pfl(&say(&mut c, "LANE REMOVE 1-78").unwrap()), [("1-78".to_string(), false)]);
        assert_eq!(c.info(None, 0).unwrap()["pfl"]["channels"], json!([1]));
        let fx = say(&mut c, "CLEAR PFL").unwrap();
        assert!(pfl(&fx).len() == others + 1 && pfl(&fx).iter().all(|(_, on)| !on));
        assert!(c.in_ear.is_empty() && c.pfl_channels.is_empty());
        assert_eq!(say(&mut c, "MIXER 9 PFL ON").unwrap_err(), 401);
    }

    /// Requirements: RP-133.
    #[test]
    fn with_real_sound_the_headphones_are_heard_only_on_an_output_that_is_there() {
        let mut c = core();
        assert!(c.pfl_silent().unwrap().contains("[pfl]"));
        c.add_pfl(0.0);
        c.set_outputs(PFL, vec![OutputState::new("jack", true), OutputState::new("desks", false)]);
        assert_eq!(c.pfl_silent(), None, "without a sound edge nobody can say");
        c.audio_timing = true;
        assert!(c.pfl_silent().is_some());
        c.set_output(PFL, 1, "ok", None, None, 0);
        assert!(c.pfl_silent().is_some(), "muted");
        c.set_output(PFL, 2, "ok", None, None, 0);
        assert_eq!(c.pfl_silent(), None);
        // one of two goes: it is heard on the other, and goes on
        say(&mut c, "MIXER PFL OUTPUT 1 MUTE OFF").unwrap();
        say(&mut c, "PLAY PFL goals/a").unwrap();
        assert!(c.set_output(PFL, 2, "off", None, None, 0).warnings.is_empty());
        let fx = c.set_output(PFL, 1, "lost", None, None, 0);
        assert_eq!((fx.audio, fx.warnings.len()), (vec![Audio::Stop { lane: Addr::PLAYER, fade: 0 }], 1));
    }

    /// Requirements: RP-126.
    #[test]
    fn spotify_in_the_headphones_never_stops_the_arenas_and_gives_way_to_it() {
        let mut c = spotify_core();
        c.add_pfl(0.0);
        let h = Addr::PLAYER;
        let listen = |clip: &str| Command::Listen { clip: clip.into(), seek: None, length: None, lane: None };
        // The arena starts one: what is listened to ends at once, and the arena does not wait for a dip.
        c.apply(&listen(SA), 0).unwrap();
        let (_, fx) = c
            .apply(
                &Command::Play {
                    addr: at(60),
                    clip: Some(SB.into()),
                    seek: None,
                    mix: Some(1000),
                    preview: false,
                    once: false,
                    shape: None,
                    transition: None,
                },
                1_000,
            )
            .unwrap();
        assert_eq!(
            fx.audio,
            [Audio::Stop { lane: h, fade: 0 }, Audio::Start { lane: at(60), clip: SB.into(), from: 0, fade_in: 1000 }],
            "the arena's MIX is whole"
        );
        // A preview that is refused leaves the headphones as they are (#377).
        let mut d = spotify_core();
        d.add_pfl(0.0);
        d.apply(&load(SB, 60), 0).unwrap();
        d.apply(&listen(SA), 0).unwrap();
        assert_eq!(d.apply(&Command::Try { addr: at(60), n: 1, seek: Some(999_000_000), mix: None }, 10).map(|_| ()), Err(403));
        assert_eq!(d.channels[&h.channel].lanes[&h.layer.unwrap()].fg.as_ref().map(|f| f.clip.as_str()), Some(SA));
        // While the arena has the player, also paused or covered: refused, and nothing changes. A file is listened to as ever.
        for line in ["PAUSE 1-60", "RESUME 1-60", "PLAY 1-60 goals/a"] {
            assert_eq!(c.apply(&listen(SA), 2_000).map(|_| ()), Err(403));
            assert_eq!(c.channels[&1].lanes[&60].fg.as_ref().unwrap().clip, SB);
            say(&mut c, line).unwrap();
        }
        c.apply(&listen("goals/b"), 3_000).unwrap();
        c.apply(&listen(SA), 4_000).unwrap();
        // One that starts by itself, or from the cue, comes first too.
        say(&mut c, "STOP 1-60").unwrap();
        c.apply(&load(SB, 60), 5_000).unwrap();
        let (_, fx) = c.apply(&press(60), 5_000).unwrap();
        assert!(fx.audio.contains(&Audio::Stop { lane: h, fade: 0 }), "{:?}", fx.audio);
        assert_eq!(
            c.apply(&Command::LoadBg { addr: h, clip: SA.into(), seek: None, mix: None, at: None, replace: false, piece: Piece::default() }, 0)
                .map(|_| ()),
            Err(403)
        );
    }

    /// Break music in 1-20, and a Spotify song next in 1-60, for a player that says when a song sounds.
    fn slow_core(song: &str) -> Core {
        let mut c = spotify_core();
        c.slow = Some(|_| true);
        run(&mut c, "LANE SET 1-20 RESUME ON", 0).unwrap();
        run(&mut c, &format!("PLAY 1-20 {song}"), 0).unwrap();
        run(&mut c, &format!("LOADBG 1-60 {SB}"), 0).unwrap();
        c
    }

    /// Requirements: RP-186.
    #[test]
    fn what_plays_plays_on_until_the_spotify_song_sounds() {
        let mut c = slow_core("pause/p");
        let fx = run(&mut c, "PLAY 1-60", 1_000).unwrap();
        assert_eq!(names(&fx), ["COMING"]);
        assert_eq!(fx.audio, [Audio::Ready { lane: at(60), song: Some((SB.into(), 0)) }]);
        assert_eq!(c.info(None, 1_000).unwrap()["channels"]["1"]["layers"]["60"]["coming"], SB);
        // A second press is of no matter, and neither is a report of another song.
        assert_eq!(run(&mut c, "PLAY 1-60", 1_500).unwrap(), Fx::default());
        assert_eq!(c.sounds(at(60), SA, 2_000), Fx::default());
        assert_eq!(c.running(2_000), [(at(20), 2_000)]);
        let fx = c.sounds(at(60), SB, 3_000);
        assert_eq!(names(&fx)[0], "COMING");
        assert!(names(&fx).ends_with(&["SUSPEND", "PLAY"]), "{:?}", names(&fx));
        assert!(fx.audio.contains(&Audio::Pause { lane: at(20), fade: FADE }));
        assert_eq!(c.running(3_000), [(at(60), 0)]);
        // A song in a file, and a Spotify song over nothing, start at once.
        run(&mut c, "STOP 1-60", 4_000).unwrap();
        assert!(names(&run(&mut c, "PLAY 1-60 goals/a", 5_000).unwrap()).contains(&"PLAY"));
        let mut c = slow_core("pause/p");
        run(&mut c, "STOP 1-20", 500).unwrap();
        assert!(names(&run(&mut c, "PLAY 1-60", 1_000).unwrap()).contains(&"PLAY"));
    }

    /// Requirements: RP-186.
    #[test]
    fn a_spotify_song_that_never_sounds_leaves_what_plays_alone() {
        let mut c = slow_core("pause/p");
        run(&mut c, "PLAY 1-60", 1_000).unwrap();
        assert!(c.tick(1_000 + NO_START - 1).warnings.is_empty());
        let fx = c.tick(1_000 + NO_START);
        assert_eq!(fx.warnings.len(), 1);
        assert_eq!(fx.audio, [Audio::Ready { lane: at(60), song: None }], "nothing is done to the break music");
        assert_eq!(c.running(7_000), [(at(20), 7_000)]);
        assert!(c.at(at(60)).unwrap().bg.is_none(), "the next press takes the next song");
        assert_eq!(c.at(at(60)).unwrap().played.len(), 1);
        // Spotify says no before that.
        let mut c = slow_core("pause/p");
        run(&mut c, "PLAY 1-60", 1_000).unwrap();
        assert_eq!(c.spotify_failed(SB, 1_200).warnings.len(), 1);
        assert_eq!(c.running(2_000), [(at(20), 2_000)]);
    }

    /// Requirements: RP-186.
    #[test]
    fn a_song_on_its_way_can_be_stopped_or_replaced() {
        let mut c = slow_core("pause/p");
        run(&mut c, "PLAY 1-60", 1_000).unwrap();
        let fx = run(&mut c, "STOP 1-60", 1_500).unwrap();
        assert!(fx.audio.contains(&Audio::Ready { lane: at(60), song: None }));
        assert_eq!(c.sounds(at(60), SB, 2_000), Fx::default());
        assert_eq!(c.running(2_000), [(at(20), 2_000)]);
        run(&mut c, "PLAY 1-60", 3_000).unwrap();
        let fx = run(&mut c, "PLAY 1-65 goals/a", 3_500);
        let fx = fx.or_else(|_| run(&mut c, "PLAY 1-60 goals/a", 3_500)).unwrap();
        assert!(fx.audio.contains(&Audio::Ready { lane: at(60), song: None }) && names(&fx).contains(&"PLAY"));
        // One that is refused replaces nothing.
        let mut c = slow_core("pause/p");
        run(&mut c, "PLAY 1-60", 1_000).unwrap();
        assert!(run(&mut c, "PLAY 1-20 no/song", 1_500).is_err());
        assert!(c.coming.is_some());
        // The song was taken out of the lane while it loaded.
        run(&mut c, "CLEAR 1-60 1", 1_600).unwrap();
        assert!(!names(&c.sounds(at(60), SB, 2_000)).contains(&"PLAY"));
    }

    /// Requirements: RP-186.
    #[test]
    fn a_hand_over_and_spotify_after_spotify_wait_too() {
        let mut c = slow_core("goals/a");
        run(&mut c, "LANE SET 1-20 THEN 1-60 MIX 2000", 0).unwrap();
        assert_eq!(names(&run(&mut c, "PLAY 1-20 THEN", 1_000).unwrap()), ["COMING"]);
        let fx = c.sounds(at(60), SB, 2_500);
        assert!(names(&fx).contains(&"HANDOVER") && names(&fx).contains(&"PLAY"));
        let mut c = slow_core(SA);
        assert_eq!(names(&run(&mut c, "PLAY 1-60", 1_000).unwrap()), ["COMING"]);
        assert!(names(&c.sounds(at(60), SB, 2_500)).contains(&"SUSPEND"));
    }

    /// Requirements: RP-53.
    #[test]
    fn spotify_after_spotify_is_a_dip() {
        let mut c = spotify_core();
        c.apply(&play(SA, 20), 0).unwrap();
        let (_, fx) = c
            .apply(
                &Command::Play {
                    addr: at(60),
                    clip: Some(SB.into()),
                    seek: Some(0),
                    mix: Some(1000),
                    preview: false,
                    once: false,
                    shape: None,
                    transition: None,
                },
                5_000,
            )
            .unwrap();
        assert_eq!(names(&fx), ["SUSPEND", "PLAY"]);
        assert_eq!(fx.events[1].body["mix"], "dip");
        assert_eq!(
            fx.audio,
            [Audio::Pause { lane: at(20), fade: 500 }, Audio::Start { lane: at(60), clip: SB.into(), from: 0, fade_in: 500 }],
            "half the MIX out, without the cover's 800 ms floor, and half in"
        );
        // A local song over Spotify mixes as before.
        let (_, fx) = c
            .apply(
                &Command::Play {
                    addr: at(60),
                    clip: Some("goals/a".into()),
                    seek: Some(0),
                    mix: Some(1000),
                    preview: false,
                    once: false,
                    shape: None,
                    transition: None,
                },
                6_000,
            )
            .unwrap();
        assert!(fx.events.iter().all(|e| e.body.get("mix").is_none()));
        assert!(fx.audio.contains(&Audio::Start { lane: at(60), clip: "goals/a".into(), from: 0, fade_in: 1000 }));
    }

    /// Requirements: RP-53.
    #[test]
    fn a_spotify_song_replacing_one_in_its_lane_dips_too() {
        let mut c = spotify_core();
        c.apply(&play(SA, 60), 0).unwrap();
        let (_, fx) = c
            .apply(
                &Command::Play {
                    addr: at(60),
                    clip: Some(SB.into()),
                    seek: Some(0),
                    mix: Some(600),
                    preview: false,
                    once: false,
                    shape: None,
                    transition: None,
                },
                1_000,
            )
            .unwrap();
        assert_eq!(fx.audio[0], Audio::Stop { lane: at(60), fade: 300 });
        assert_eq!(fx.events.iter().find(|e| e.name == "PLAY").unwrap().body["mix"], "dip");
        // Spotify on another channel ends.
        let ch2 = Addr { channel: 2, layer: Some(10) };
        let (_, fx) = c
            .apply(
                &Command::Play {
                    addr: ch2,
                    clip: Some(SA.into()),
                    seek: Some(0),
                    mix: None,
                    preview: false,
                    once: false,
                    shape: None,
                    transition: None,
                },
                2_000,
            )
            .unwrap();
        assert_eq!(names(&fx), ["END", "WAITING", "PLAY"]);
        assert_eq!(fx.events[0].body["layer"], "1-60");
    }

    /// Requirements: RP-54.
    #[test]
    fn one_spotify_cue_is_hot() {
        let mut c = spotify_core();
        let cue = |layer, clip: &str, seek| Command::LoadBg {
            addr: at(layer),
            clip: clip.into(),
            seek: Some(seek),
            mix: None,
            at: None,
            replace: false,
            piece: Default::default(),
        };
        let (_, fx) = c.apply(&cue(60, SA, 24_000), 0).unwrap();
        assert_eq!(fx.audio, [Audio::Cue { lane: at(60), clip: SA.into(), from: 24_000 }]);
        assert_eq!(fx.events[0].body["hot"], true);
        // The operator cues another: it is hot, and the first hears it no longer is.
        let (_, fx) = c.apply(&cue(20, SB, 0), 0).unwrap();
        assert_eq!(names(&fx), ["LOADBG", "LOADBG"]);
        assert_eq!((fx.events[0].body["layer"].as_str(), fx.events[0].body["hot"].as_bool()), (Some("1-20"), Some(true)));
        assert_eq!((fx.events[1].body["layer"].as_str(), fx.events[1].body["hot"].as_bool()), (Some("1-60"), Some(false)));
        // A cue that moves up the lane does not take the hot cue from another lane.
        c.apply(&Command::LoadBg { addr: at(60), clip: SA.into(), seek: Some(0), mix: None, at: None, replace: true, piece: Default::default() }, 0)
            .unwrap();
        c.apply(&cue(30, "goals/b", 0), 0).unwrap();
        c.apply(&cue(30, SB, 0), 0).unwrap();
        let (_, fx) = c.apply(&press(30), 0).unwrap();
        let cue = fx.events.iter().find(|e| e.name == "LOADBG").unwrap();
        assert_eq!((cue.body["layer"].as_str(), cue.body["hot"].as_bool()), (Some("1-30"), Some(false)));
        assert!(!fx.audio.iter().any(|a| matches!(a, Audio::Cue { .. })));
    }

    /// Requirements: RP-55.
    #[test]
    fn a_spotify_failure_ends_the_lanes_playing_it() {
        let mut c = spotify_core();
        c.apply(&play(SA, 60), 0).unwrap();
        assert!(c.spotify_failed(SB, 100).events.is_empty());
        let fx = c.spotify_failed(SA, 100);
        assert_eq!(fx.events[0].body["reason"], "FAILED");
    }

    /// Requirements: RP-56.
    #[test]
    fn intermission_and_break_music_loop_by_default() {
        let c = core();
        assert!(c.channels[&1].lanes[&10].looping && c.channels[&1].lanes[&20].looping);
        assert!(!c.channels[&1].lanes[&60].looping && !c.channels[&2].lanes[&10].looping);
        assert_eq!(c.info(Some(at(20)), 0).unwrap()["loop"], true);
    }

    /// Requirements: RP-56.
    #[test]
    fn auto_and_loop_crossfade_from_the_last_song_into_song_1() {
        let mut c = core();
        for clip in ["goals/a", "goals/b"] {
            c.apply(&load(clip, 20), 0).unwrap();
        }
        c.apply(&press(20), 0).unwrap();
        c.tick(100_000 - AUTO_MIX); // a → b
        assert_eq!(c.channels[&1].lanes[&20].bg, None, "b is the last: nothing cued");
        // b (90 s, from 98 s) ends less the MIX: the lane starts over with a, the first played.
        let fx = c.tick(98_000 + 90_000 - AUTO_MIX);
        assert_eq!(names(&fx), ["END", "WAITING", "LOADBG", "WAITING", "LOADBG", "WAITING", "PLAY"]);
        assert_eq!(fx.events[2].body["clip"], "goals/a", "the wrap cues song 1");
        assert_eq!(fx.events[4].body["clip"], "goals/b", "which plays, and song 2 is the cue");
        assert_eq!(fx.events[6].body["clip"], "goals/a");
        assert_eq!(
            fx.audio,
            [Audio::Stop { lane: at(20), fade: AUTO_MIX }, Audio::Start { lane: at(20), clip: "goals/a".into(), from: 0, fade_in: AUTO_MIX }]
        );
        assert_eq!(list(&c, 20), ["goals/b"]);
        assert!(c.channels[&1].lanes[&20].played.is_empty(), "Played went back to waiting");
    }

    /// Requirements: RP-56.
    #[test]
    fn auto_off_and_loop_the_press_after_the_last_plays_song_1() {
        let mut c = core();
        c.apply(&set_loop(60, true), 0).unwrap();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&load("goals/b", 60), 0).unwrap();
        c.apply(&press(60), 0).unwrap();
        c.tick(100_000);
        c.apply(&press(60), 100_000).unwrap();
        let fx = c.tick(190_000);
        assert_eq!(names(&fx), ["END", "WAITING", "LOADBG", "WAITING"]);
        assert!(c.running(190_000).is_empty(), "AUTO OFF: nothing starts");
        assert_eq!(list(&c, 60), ["goals/a", "goals/b"], "in the order they played");
        c.apply(&press(60), 200_000).unwrap();
        assert_eq!(c.channels[&1].lanes[&60].fg.as_ref().unwrap().clip, "goals/a");
    }

    /// Requirements: RP-57.
    #[test]
    fn stop_on_the_last_song_of_a_loop_wraps_the_cue_and_starts_nothing() {
        let mut c = core();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&load("goals/b", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        c.apply(&stop(20, 0), 1_000).unwrap();
        c.apply(&press(20), 2_000).unwrap();
        let (_, fx) = c.apply(&stop(20, 800), 3_000).unwrap();
        assert_eq!(names(&fx), ["END", "WAITING", "LOADBG", "WAITING"]);
        assert_eq!(fx.events[2].body["clip"], "goals/a");
        assert!(c.running(3_000).is_empty());
        assert!(c.tick(500_000).events.is_empty(), "not even on an AUTO lane");
        assert_eq!(list(&c, 20), ["goals/a", "goals/b"]);
    }

    /// Requirements: RP-56.
    #[test]
    fn a_single_song_with_loop_repeats() {
        let mut c = core();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        let fx = c.tick(100_000 - AUTO_MIX);
        assert_eq!(
            fx.audio,
            [Audio::Stop { lane: at(20), fade: AUTO_MIX }, Audio::Start { lane: at(20), clip: "goals/a".into(), from: 0, fade_in: AUTO_MIX }]
        );
        let fx = c.tick(2 * (100_000 - AUTO_MIX));
        assert_eq!(names(&fx).last(), Some(&"PLAY"), "and again");
        assert!(list(&c, 20).is_empty() && c.channels[&1].lanes[&20].played.is_empty());
    }

    /// Requirements: RP-56.
    #[test]
    fn loop_off_still_ends() {
        let mut c = core();
        c.apply(&set_loop(20, false), 0).unwrap();
        c.apply(&load("goals/a", 20), 0).unwrap();
        c.apply(&press(20), 0).unwrap();
        let fx = c.tick(100_000);
        assert_eq!(names(&fx), ["END", "WAITING"]);
        assert!(c.running(100_000).is_empty() && list(&c, 20).is_empty());
    }

    /// Requirements: RP-56.
    #[test]
    fn loop_turned_on_after_everything_played_starts_over() {
        let mut c = core();
        c.apply(&load("goals/a", 60), 0).unwrap();
        c.apply(&press(60), 0).unwrap();
        c.tick(100_000);
        let (_, fx) = c.apply(&set_loop(60, true), 100_000).unwrap();
        assert_eq!(names(&fx), ["LANE", "LOADBG", "WAITING"]);
        assert_eq!(fx.events[0].body["loop"], true);
        assert_eq!(list(&c, 60), ["goals/a"]);
    }

    /// An entry of a mix (#98): `(clip, seek, length, auto, mix, delay)`.
    fn piece(c: &mut Core, layer: u32, clip: &str, seek: u64, piece: Piece, mix: Option<u64>) {
        c.apply(&Command::LoadBg { addr: at(layer), clip: clip.into(), seek: Some(seek), mix, at: None, replace: false, piece }, 0).unwrap();
    }
    fn len(ms: u64) -> Piece {
        Piece { length: Some(ms), ..Piece::default() }
    }
    fn auto(ms: u64) -> Piece {
        Piece { length: Some(ms), auto: true, ..Piece::default() }
    }
    /// The goal mix: a, a cut to b, back into a over 1 s; then a song of its own.
    fn mix(c: &mut Core) {
        piece(c, 60, "goals/a", 0, len(10_000), None);
        piece(c, 60, "goals/b", 15_000, auto(16_000), None);
        piece(c, 60, "goals/a", 41_000, auto(11_000), Some(1_000));
        piece(c, 60, "pause/p", 0, Piece::default(), None);
    }
    fn go(c: &mut Core, layer: u32, now: u64) -> Fx {
        c.apply(
            &Command::Play { addr: at(layer), clip: None, seek: None, mix: None, preview: false, once: false, shape: None, transition: None },
            now,
        )
        .unwrap()
        .1
    }
    fn starts(fx: &Fx) -> Vec<(String, u64, u64)> {
        fx.audio
            .iter()
            .filter_map(|a| if let Audio::Start { clip, from, fade_in, .. } = a { Some((clip.clone(), *from, *fade_in)) } else { None })
            .collect()
    }

    /// Requirements: RP-96.
    #[test]
    fn a_fade_of_its_own_goes_down_to_the_end_and_can_be_stopped() {
        let mut c = core();
        let faded = |ms| Piece { fade: Some(ms), ..len(10_000) };
        piece(&mut c, 60, "goals/a", 0, faded(4_000), None);
        go(&mut c, 60, 0);
        assert!(c.tick(5_900).audio.is_empty());
        assert_eq!(c.tick(6_000).audio, [Audio::FadeOut { lane: at(60), fade: 4_000 }]);
        assert!(c.tick(8_000).audio.is_empty(), "once");
        let fg = c.info(Some(at(60)), 8_000).unwrap()["foreground"].clone();
        assert_eq!((&fg["position"], &fg["paused"], &fg["end"], &fg["fade"]), (&json!(8_000), &json!(false), &json!(10_000), &json!(4_000)));
        let fx = c.tick(10_000);
        assert_eq!(fx.audio, [Audio::Stop { lane: at(60), fade: 0 }]);
        assert!(fx.events.iter().any(|e| e.name == "END"));
        // Another song takes over: its MIX says how.
        piece(&mut c, 60, "goals/a", 0, faded(4_000), None);
        piece(&mut c, 60, "goals/b", 0, auto(5_000), None);
        go(&mut c, 60, 20_000);
        assert!(c.tick(29_900).audio.is_empty());
        assert!(c.tick(30_000).audio.iter().any(|a| matches!(a, Audio::Start { .. })));
    }

    /// Requirements: RP-93.
    #[test]
    fn one_press_plays_a_mix_and_stops_after_it() {
        let mut c = core();
        mix(&mut c);
        assert!(c.channels[&1].lanes[&60].starts.is_empty(), "a part of its own leaves the song's start point alone");
        assert_eq!(starts(&go(&mut c, 60, 0)), [("goals/a".into(), 0, 0)]);
        assert!(c.tick(9_999).audio.is_empty());
        let fx = c.tick(10_000);
        assert_eq!(starts(&fx), [("goals/b".into(), 15_000, 0)]);
        assert!(fx.audio.contains(&Audio::Stop { lane: at(60), fade: 0 }), "a cut");
        assert!(c.tick(24_999).audio.is_empty());
        let fx = c.tick(25_000);
        assert_eq!(starts(&fx), [("goals/a".into(), 41_000, 1_000)], "over the last second of b");
        assert!(fx.audio.contains(&Audio::Stop { lane: at(60), fade: 1_000 }));
        assert!(c.tick(34_999).audio.is_empty());
        let fx = c.tick(35_000);
        assert_eq!(fx.audio, [Audio::Stop { lane: at(60), fade: END_FADE }], "the mix is over: the last piece fades out, nothing starts");
        assert_eq!(list(&c, 60), ["pause/p"], "the next press plays the next mix");
        let played = &c.channels[&1].lanes[&60].played;
        assert_eq!((played[0].seek, played[0].piece, played[0].mix), (41_000, auto(11_000), Some(1_000)), "Played keeps how it was");
    }

    /// `(total, left)` of the lane, ms.
    fn time(c: &mut Core, layer: u32, now: u64) -> (u64, Option<u64>) {
        let t = c.info(Some(at(layer)), now).unwrap()["time"].clone();
        (t["total"].as_u64().unwrap(), t["left"].as_u64())
    }

    /// Requirements: RP-110.
    #[test]
    fn a_lane_says_how_long_it_is_and_what_is_left() {
        let mut c = core();
        assert_eq!(time(&mut c, 60, 0), (0, Some(0)), "empty");
        mix(&mut c); // 10 s, a cut to 16 s, 11 s over 1 s; then 200 s with a press of its own
        assert_eq!(time(&mut c, 60, 0), (236_000, Some(236_000)), "not playing: from the next press");
        go(&mut c, 60, 0);
        assert_eq!(time(&mut c, 60, 4_000), (236_000, Some(232_000)));
        c.tick(10_000);
        c.tick(25_000);
        assert_eq!(time(&mut c, 60, 26_000), (236_000, Some(210_000)), "after the crossfade has begun");
        c.tick(35_000);
        assert_eq!(time(&mut c, 60, 60_000), (236_000, Some(200_000)), "the mix is over, the next press is left");
        // Heard by ourselves alone it is as it was.
        c.apply(
            &Command::Play {
                addr: at(60),
                clip: Some("goals/a".into()),
                seek: None,
                mix: None,
                preview: true,
                once: false,
                shape: None,
                transition: None,
            },
            60_000,
        )
        .unwrap();
        assert_eq!(time(&mut c, 60, 65_000), (236_000, Some(200_000)));
        c.apply(&stop(60, 0), 66_000).unwrap();
        go(&mut c, 60, 70_000);
        c.apply(&Command::Pause(at(60)), 80_000).unwrap();
        assert_eq!(time(&mut c, 60, 99_000), (236_000, Some(190_000)), "a pause holds it");
        c.apply(&stop(60, 0), 99_000).unwrap();
        assert_eq!(time(&mut c, 60, 99_000), (236_000, Some(0)), "all has played");
        c.apply(&set_loop(60, true), 99_000).unwrap();
        assert_eq!(time(&mut c, 60, 99_000), (236_000, None), "a lane that loops has no end");
    }

    /// Requirements: RP-110.
    #[test]
    fn a_lanes_time_has_its_pauses_crossfades_and_the_songs_points() {
        let mut c = core();
        piece(&mut c, 60, "goals/a", 0, len(10_000), None);
        piece(&mut c, 60, "goals/b", 0, Piece { delay: Some(500), ..auto(5_000) }, None);
        assert_eq!(time(&mut c, 60, 0), (15_500, Some(15_500)));
        go(&mut c, 60, 0);
        c.tick(9_000);
        assert_eq!(time(&mut c, 60, 10_100), (15_500, Some(5_400)), "in the pause");
        // The lane's own AUTO MIX, at most half the song that ends; its start and end points.
        let mut c = core();
        c.apply(&load("goals/a", 40), 0).unwrap();
        c.apply(&load("goals/b", 40), 0).unwrap();
        assert_eq!(time(&mut c, 40, 0).0, 190_000);
        c.apply(&set_auto(40, true, Some(3_000)), 0).unwrap();
        assert_eq!(time(&mut c, 40, 0).0, 187_000);
        c.apply(&Command::Start { addr: at(40), clip: "goals/a".into(), ms: Some(30_000) }, 0).unwrap();
        c.apply(&Command::EndPoint { addr: at(40), clip: "goals/b".into(), ms: Some(Some(60_000)) }, 0).unwrap();
        assert_eq!(time(&mut c, 40, 0).0, 70_000 + 60_000 - 3_000);
    }

    /// Requirements: RP-110.
    #[test]
    fn shuffle_keeps_a_lanes_total_and_a_length_not_known_makes_it_about() {
        let mut c = core();
        mix(&mut c);
        piece(&mut c, 60, "goals/b", 0, len(7_000), None);
        piece(&mut c, 60, "goals/a", 0, auto(9_000), Some(4_000));
        let total = time(&mut c, 60, 0).0;
        assert_eq!(total, 236_000 + 7_000 + 9_000 - 3_500, "a crossfade takes at most half the song before it");
        for on in [true, false, true] {
            let look = crate::line::LaneLook { shuffle: Some(on), ..Default::default() };
            c.apply(&Command::Lane(LaneOp::Set { addr: at(60), name: None, resume: None, auto: None, mix: None, looping: None, look }), 0).unwrap();
            assert_eq!(time(&mut c, 60, 0), (total, Some(total)));
        }
        assert!(c.info(Some(at(60)), 0).unwrap()["time"].get("about").is_none());
        // A streaming track not looked up yet.
        c.rename_clip("pause/p", "spotify:track:p");
        c.media.remove("spotify:track:p");
        let t = c.info(Some(at(60)), 0).unwrap()["time"].clone();
        assert_eq!((&t["about"], t["total"].as_u64()), (&json!(true), Some(total - 200_000 + LENGTH_GUESS)));
        // One whose file is gone does not play: it is not counted.
        c.missing.insert("spotify:track:p".into());
        let t = c.info(Some(at(60)), 0).unwrap()["time"].clone();
        assert_eq!((t.get("about"), t["total"].as_u64()), (None, Some(total - 200_000)));
    }

    /// Requirements: RP-93.
    #[test]
    fn a_stopped_mix_is_over() {
        let mut c = core();
        mix(&mut c);
        go(&mut c, 60, 0);
        c.apply(&Command::Stop { addr: at(60), mix: None, shape: None }, 5_000).unwrap();
        assert_eq!(list(&c, 60), ["pause/p"]);
        assert_eq!(c.channels[&1].lanes[&60].played.len(), 3);
        assert!(c.tick(60_000).audio.is_empty());
        // SEEK moves the song that plays, not the part of it in Played.
        let mut c = core();
        mix(&mut c);
        go(&mut c, 60, 0);
        c.apply(&Command::Seek { addr: at(60), ms: 8_000 }, 1_000).unwrap();
        assert_eq!(starts(&c.tick(3_000)), [("goals/b".into(), 15_000, 0)], "it still ends at its end");
        assert_eq!(c.channels[&1].lanes[&60].played[0].seek, 0);
    }

    /// Requirements: RP-93.
    #[test]
    fn a_pause_before_a_song_is_silence_and_can_be_stopped() {
        let set = || {
            let mut c = core();
            piece(&mut c, 60, "goals/a", 0, len(10_000), None);
            piece(&mut c, 60, "goals/b", 0, Piece { delay: Some(500), ..auto(5_000) }, None);
            piece(&mut c, 60, "pause/p", 0, Piece::default(), None);
            go(&mut c, 60, 0);
            let fx = c.tick(9_000);
            assert_eq!(fx.audio, [Audio::Stop { lane: at(60), fade: 1_000 }]);
            assert!(fx.events.iter().any(|e| e.name == "DELAY"));
            c
        };
        let mut c = set();
        assert!(c.tick(10_499).audio.is_empty());
        assert_eq!(starts(&c.tick(10_500)), [("goals/b".into(), 0, 0)]);
        // Stopped in the pause: nothing comes, and the next press starts the next mix.
        let mut c = set();
        c.apply(&Command::Stop { addr: at(60), mix: None, shape: None }, 10_100).unwrap();
        assert!(c.tick(20_000).audio.is_empty());
        assert_eq!(list(&c, 60), ["pause/p"]);
        // Its song taken away in the pause.
        let mut c = set();
        c.apply(&Command::Clear(at(60), Some(1)), 10_100).unwrap();
        assert!(c.tick(20_000).audio.is_empty());
        assert_eq!(c.channels[&1].lanes[&60].due, None);
        // A press in the pause does not wait for it.
        let mut c = set();
        assert_eq!(starts(&go(&mut c, 60, 10_100)), [("goals/b".into(), 0, 0)]);
        assert!(c.tick(10_600).audio.is_empty());
    }

    /// Requirements: RP-93.
    #[test]
    fn music_covered_in_its_pause_goes_on_after() {
        let mut c = core();
        piece(&mut c, 20, "goals/a", 0, len(10_000), None);
        piece(&mut c, 20, "goals/b", 0, Piece { delay: Some(500), ..auto(5_000) }, None);
        go(&mut c, 20, 0);
        c.tick(9_000);
        piece(&mut c, 60, "goals/a", 0, len(4_000), None);
        go(&mut c, 60, 10_000);
        assert!(c.tick(11_000).audio.is_empty(), "the goal covers the pause");
        let fx = c.tick(13_000);
        assert_eq!(starts(&fx), [("goals/b".into(), 0, 0)], "as the goal ends");
    }

    /// Requirements: RP-94.
    #[test]
    fn a_mix_moves_as_one() {
        let mut c = core();
        piece(&mut c, 60, "pause/p", 0, Piece::default(), None);
        mix(&mut c);
        let mv = |from, to, count, into| Command::Move { addr: at(60), from, to, count, into };
        c.apply(&mv(2, 1, 3, None), 0).unwrap();
        assert_eq!(list(&c, 60), ["goals/a", "goals/b", "goals/a", "pause/p", "pause/p"]);
        c.apply(&mv(1, 3, 3, None), 0).unwrap();
        assert_eq!(list(&c, 60), ["pause/p", "pause/p", "goals/a", "goals/b", "goals/a"]);
        for bad in [mv(1, 4, 3, None), mv(4, 1, 3, None), mv(1, 1, 0, None), mv(1, 1, usize::MAX, None), mv(1, 3, 1, Some(at(50)))] {
            assert_eq!(c.apply(&bad, 0).unwrap_err(), 403);
        }
        // To another lane, each entry as it was, and an end point of its lane with it.
        c.apply(&Command::EndPoint { addr: at(60), clip: "pause/p".into(), ms: Some(Some(7_000)) }, 0).unwrap();
        c.apply(&mv(2, 1, 4, Some(at(50))), 0).unwrap();
        assert_eq!(list(&c, 60), ["pause/p"]);
        assert_eq!(list(&c, 50), ["pause/p", "goals/a", "goals/b", "goals/a"]);
        assert_eq!(c.channels[&1].lanes[&50].bg.as_ref().unwrap().piece, len(7_000));
        assert_eq!(c.channels[&1].lanes[&50].waiting[1].piece, auto(16_000));
    }

    /// Requirements: RP-95.
    #[test]
    fn the_sound_edge_is_told_ahead_and_says_when_it_went_on() {
        let next = |clip: &str, from, at, fade| Audio::Next { lane: at_60(), next: Some(Ahead { clip: clip.into(), from, at: Some(at), fade }) };
        fn at_60() -> Addr {
            at(60)
        }
        let set = || {
            let mut c = core();
            c.audio_timing = true;
            mix(&mut c);
            go(&mut c, 60, 0);
            for t in (250..=6_750).step_by(250) {
                c.heard(at(60), t, None, t);
                assert!(c.tick(t).audio.is_empty(), "too early at {t}");
            }
            c.heard(at(60), 7_000, None, 7_000);
            assert_eq!(c.tick(7_000).audio, [next("goals/b", 15_000, 10_000, 0)]);
            assert!(c.tick(7_050).audio.is_empty(), "told once");
            c.heard(at(60), 9_900, None, 9_900);
            c
        };
        let mut c = set();
        assert!(c.tick(10_050).audio.is_empty(), "the edge does it");
        let fx = c.switched(at(60), 10_060);
        assert!(fx.audio.is_empty(), "nothing to tell: {:?}", fx.audio);
        assert_eq!(names(&fx).iter().filter(|n| ["END", "PLAY"].contains(n)).count(), 2);
        assert_eq!(c.channels[&1].lanes[&60].fg.as_ref().unwrap().clip, "goals/b");
        c.heard(at(60), 27_000, None, 22_060);
        assert_eq!(c.tick(22_060).audio, [next("goals/a", 41_000, 31_000, 1_000)], "and the one after");
        // The list changes in the last moment: told again, and what follows is then what plays.
        let mut c = set();
        c.apply(&Command::Clear(at(60), Some(1)), 9_900).unwrap();
        let fx = c.tick(9_900);
        assert_eq!(fx.audio[0], Audio::Next { lane: at(60), next: None }, "its crossfade should have begun: not by the edge");
        assert_eq!(starts(&fx), [("goals/a".into(), 41_000, 1_000)]);
        // Nothing follows any more.
        let mut c = set();
        c.apply(&Command::Move { addr: at(60), from: 3, to: 1, count: 1, into: None }, 9_900).unwrap();
        assert_eq!(
            c.tick(9_900).audio,
            [Audio::Next { lane: at(60), next: None }, Audio::Stop { lane: at(60), fade: END_FADE }],
            "it ends as the last of a mix"
        );
        // The edge went on before it heard: it is told what the lane plays.
        let mut c = set();
        c.channels.get_mut(&1).unwrap().lanes.get_mut(&60).unwrap().waiting.clear();
        c.channels.get_mut(&1).unwrap().lanes.get_mut(&60).unwrap().bg =
            Some(Cue { clip: "pause/p".into(), seek: 0, mix: None, piece: auto(5_000), place: None });
        assert_eq!(starts(&c.switched(at(60), 9_990)), [("pause/p".into(), 0, 0)]);
        // The edge cannot, or says nothing: by the clock.
        let mut c = set();
        c.no_ahead(at(60));
        assert_eq!(starts(&c.tick(10_000)), [("goals/b".into(), 15_000, 0)]);
        let mut c = set();
        assert_eq!(starts(&c.tick(10_200)), [("goals/b".into(), 15_000, 0)]);
    }

    fn at_time(c: &mut Core, t: u64, line: &str) -> Result<Fx, u16> {
        let Ok(cmd) = crate::line::parse(line).cmd else { panic!("{line}") };
        c.apply(&cmd, t).map(|(_, fx)| fx)
    }

    /// Requirements: RP-200 (#419): the armed crossfade, for what covers and for the way back.
    #[test]
    fn a_press_goes_over_as_it_is_armed_and_comes_back_the_same_way() {
        let mut c = core();
        at_time(&mut c, 0, "PLAY 1-20 pause/p").unwrap();
        for l in ["LOADBG 1-60 goals/a", "TRANSITION ARM CROSSFADE 3000"] {
            at_time(&mut c, 100, l).unwrap();
        }
        // a script's press, and one that says it, do not use what is armed
        let mut plain = c.clone();
        let fx = at_time(&mut plain, 5_000, "PLAY 1-60").unwrap();
        assert!(fx.audio.iter().any(|x| matches!(x, Audio::Start { fade_in: 0, .. })), "{:?}", fx.audio);
        assert!(fx.audio.iter().any(|x| matches!(x, Audio::Pause { fade: FADE, .. })), "{:?}", fx.audio);
        let fx = at_time(&mut c, 5_000, "PLAY 1-60 TRANSITION ARMED").unwrap();
        assert!(fx.audio.iter().any(|x| matches!(x, Audio::Start { fade_in: 3_000, .. })), "{:?}", fx.audio);
        assert!(fx.audio.iter().any(|x| matches!(x, Audio::Pause { fade: 3_000, .. })), "{:?}", fx.audio);
        // the song over it ends: both are heard over the last 3 s
        let length = c.at(at(60)).unwrap().fg.as_ref().unwrap().length;
        assert!(c.tick(5_000 + length - 3_001).audio.is_empty());
        at_time(&mut c, 5_000 + length - 3_001, "TRANSITION ARM CUT").unwrap(); // what is armed now is for the next press
        let fx = c.tick(5_000 + length - 3_000);
        assert!(fx.audio.iter().any(|x| matches!(x, Audio::Stop { fade: 3_000, .. })), "{:?}", fx.audio);
        assert!(fx.audio.iter().any(|x| matches!(x, Audio::Resume { fade_in: 3_000, .. })), "{:?}", fx.audio);
        // with nothing heard it plays no part
        let mut c = core();
        at_time(&mut c, 0, "TRANSITION ARM CROSSFADE").unwrap();
        let fx = at_time(&mut c, 0, "PLAY 1-20 pause/p TRANSITION ARMED").unwrap();
        assert!(fx.audio.iter().any(|x| matches!(x, Audio::Start { fade_in: 0, .. })), "{:?}", fx.audio);
    }

    /// Requirements: RP-90 (#160): a song that was moved in comes round again, and back after a restart, from its start point.
    #[test]
    fn a_song_moved_in_keeps_its_start_point_when_it_comes_again() {
        let mut c = core();
        for l in ["LANE SET 1-60 LOOP ON", "LOADBG 1-60 goals/a SEEK 5000", "PLAY 1-60"] {
            at_time(&mut c, 0, l).unwrap();
        }
        at_time(&mut c, 1_000, "CALL 1-60 SEEK 40000").unwrap();
        let saved = crate::state::save_lane(&c.channels[&1].lanes[&60]);
        assert_eq!(saved.cued.unwrap().seek, 5_000, "after a restart");
        at_time(&mut c, 2_000, "STOP 1-60").unwrap();
        assert_eq!(c.info(Some(at(60)), 2_000).unwrap()["background"]["seek"], 5_000, "the next round");
    }

    /// #376: a song that is covered fades out past the moment the next one would start. Requirements: RP-171.
    #[test]
    fn what_was_told_ahead_is_called_off_when_the_song_is_covered() {
        let mut c = core();
        c.audio_timing = true;
        run(&mut c, "LANE SET 1-20 RESUME ON", 0).unwrap();
        run(&mut c, "LANE SET 1-20 AUTO ON", 0).unwrap();
        run(&mut c, "LANE SET 1-20 MIX 2000", 0).unwrap();
        run(&mut c, "LOADBG 1-20 goals/b", 0).unwrap();
        run(&mut c, "PLAY 1-20 goals/a", 0).unwrap();
        let len = c.lane(at(20)).unwrap().fg.as_ref().unwrap().length;
        c.heard(at(20), len - 4_000, None, len - 4_000);
        let told =
            |fx: &Fx, some: bool| fx.audio.iter().any(|a| matches!(a, Audio::Next { lane, next } if *lane == at(20) && next.is_some() == some));
        assert!(told(&c.tick(len - 4_000), true));
        let fx = run(&mut c, "PLAY 1-60 goals/a MIX 3000", len - 3_900).unwrap();
        assert!(told(&fx, false), "{:?}", fx.audio);
        // Over the whole fade nothing starts there.
        for t in (len - 3_880..len).step_by(20) {
            let fx = c.tick(t);
            assert!(!told(&fx, true) && !fx.audio.iter().any(|a| matches!(a, Audio::Start { .. })), "{:?}", fx.audio);
        }
        // Back before that moment, it is told again.
        let fx = run(&mut c, "STOP 1-60", len).unwrap();
        assert!(names(&fx).contains(&"RESUME"), "{:?}", names(&fx));
    }

    /// Requirements: RP-94 (#160): back from its fade out, by a SEEK or because the output came back, a song fades out again.
    #[test]
    fn a_song_moved_back_from_its_fade_out_fades_out_again() {
        let set = || {
            let mut c = core();
            piece(&mut c, 60, "goals/a", 0, Piece { fade: Some(2_000), ..len(10_000) }, None);
            go(&mut c, 60, 0);
            assert_eq!(c.tick(8_000).audio, [Audio::FadeOut { lane: at(60), fade: 2_000 }]);
            c
        };
        let mut c = set();
        at_time(&mut c, 9_000, "CALL 1-60 SEEK 1000").unwrap();
        assert!(c.tick(15_000).audio.is_empty());
        assert_eq!(c.tick(16_000).audio, [Audio::FadeOut { lane: at(60), fade: 2_000 }]);
        let mut c = set();
        c.replay(1, 8_500);
        assert_eq!(c.tick(8_550).audio, [Audio::FadeOut { lane: at(60), fade: 1_450 }]);
    }

    /// Lane `layer` in the pause between two songs, at 10 000.
    fn in_a_pause(c: &mut Core, layer: u32) {
        piece(c, layer, "goals/a", 0, len(10_000), None);
        piece(c, layer, "goals/b", 0, Piece { delay: Some(5_000), ..auto(5_000) }, None);
        piece(c, layer, "goals/a", 20_000, auto(5_000), None);
        go(c, layer, 0);
        c.tick(9_000);
        assert!(c.channels[&1].lanes[&layer].due.is_some());
    }

    /// Requirements: RP-08, RP-93 (#160).
    #[test]
    fn a_lane_cleared_in_its_pause_starts_nothing() {
        let mut c = core();
        in_a_pause(&mut c, 60);
        let fx = at_time(&mut c, 10_000, "CLEAR 1-60").unwrap();
        assert!(names(&fx).contains(&"DELAY"), "the screens hear that the pause is over");
        assert!(starts(&c.tick(30_000)).is_empty());
        assert_eq!(list(&c, 60), ["goals/a"], "what waits stays");
        // The music it covered comes back.
        let mut c = core();
        at_time(&mut c, 0, "PLAY 1-20 pause/p").unwrap();
        in_a_pause(&mut c, 60);
        assert!(names(&at_time(&mut c, 10_000, "CLEAR 1-60").unwrap()).contains(&"RESUME"));
    }

    /// Requirements: RP-01, RP-62, RP-93 (#160): in the pause between two songs a lane plays.
    #[test]
    fn a_lane_in_its_pause_counts_as_playing() {
        let mut c = core();
        in_a_pause(&mut c, 60);
        assert_eq!(at_time(&mut c, 10_000, "LANE REMOVE 1-60").unwrap_err(), 403);
        let gt = crate::gametype::from_core(&c, "x");
        assert_eq!(crate::gametype::load(&mut c, &gt, false).unwrap_err().code, 403);
        assert_eq!(starts(&c.tick(15_000)).len(), 1, "it goes on");
    }

    /// Requirements: RP-03, RP-104 (#160): a song that STOP holds does not sound: what it covered comes back.
    #[test]
    fn music_covered_by_a_song_comes_back_when_a_stop_holds_it() {
        let set = |stop: &str| {
            let mut c = core();
            for l in ["LANE SET 1-20 HOLD ON", "PLAY 1-10 pause/p", "PLAY 1-20 goals/a"] {
                at_time(&mut c, 0, l).unwrap();
            }
            (names(&at_time(&mut c, 1_000, stop).unwrap()).join(" "), c)
        };
        let run = |c: &Core, n: u32| c.channels[&1].lanes[&n].fg.as_ref().map(|f| f.run);
        let (said, mut c) = set("STOP 1-20");
        assert_eq!((said.as_str(), run(&c, 10), run(&c, 20)), ("PAUSE RESUME", Some(Run::Running), Some(Run::Paused)));
        // The press goes on with it, over the music again.
        assert_eq!(names(&at_time(&mut c, 2_000, "PLAY 1-20").unwrap()), ["SUSPEND", "RESUME"]);
        assert_eq!((run(&c, 10), run(&c, 20)), (Some(Run::Suspended { paused: false }), Some(Run::Running)));
        // PAUSE is another thing: the lane keeps the channel, as before.
        let (said, c) = set("PAUSE 1-20");
        assert_eq!((said.as_str(), run(&c, 10)), ("PAUSE", Some(Run::Suspended { paused: false })));
        // Held under a goal: when the goal ends it stays silent, and the music under it comes back.
        let (_, mut c) = set("PLAY 1-60 goals/b");
        at_time(&mut c, 2_000, "STOP 1-20").unwrap();
        at_time(&mut c, 3_000, "STOP 1-60").unwrap();
        assert_eq!((run(&c, 10), run(&c, 20)), (Some(Run::Running), Some(Run::Paused)));
        // Paused, then its lane is taken away: the same.
        let (_, mut c) = set("PAUSE 1-20");
        at_time(&mut c, 2_000, "LANE REMOVE 1-20").unwrap();
        assert_eq!(run(&c, 10), Some(Run::Running));
    }

    /// Requirements: RP-03, RP-42 (#160): the output was away while a goal covered the music: the edge has no voice for the
    /// music any more, so it is started again where it was, not resumed.
    #[test]
    fn covered_music_is_heard_again_after_the_output_was_away() {
        let mut c = core();
        at_time(&mut c, 0, "PLAY 1-20 pause/p").unwrap();
        at_time(&mut c, 5_000, "PLAY 1-60 goals/a").unwrap();
        assert_eq!(starts(&Fx { audio: c.replay(1, 6_000), ..Fx::default() }), [("goals/a".into(), 1_000, FADE)]);
        let fx = at_time(&mut c, 9_000, "STOP 1-60").unwrap();
        assert_eq!(starts(&fx), [("pause/p".into(), 5_000 + FADE, FADE)]);
        assert!(!fx.audio.iter().any(|a| matches!(a, Audio::Resume { .. })));
        // Once: from then on it has a voice.
        at_time(&mut c, 10_000, "PAUSE 1-20").unwrap();
        assert!(starts(&at_time(&mut c, 11_000, "RESUME 1-20").unwrap()).is_empty());
        // Paused when it was covered: heard from the press.
        let mut c = core();
        for (t, l) in [(0, "PLAY 1-20 pause/p"), (4_000, "PAUSE 1-20"), (5_000, "PLAY 1-60 goals/a")] {
            at_time(&mut c, t, l).unwrap();
        }
        c.replay(1, 6_000);
        assert!(starts(&at_time(&mut c, 9_000, "STOP 1-60").unwrap()).is_empty());
        assert_eq!(starts(&at_time(&mut c, 9_500, "RESUME 1-20").unwrap()), [("pause/p".into(), 4_000, 0)]);
    }

    /// Requirements: RP-03 (#160): the music plays on while a goal fades in over it, and its position counts that, so that it
    /// does not fall behind what is heard, a MIX more with each goal.
    #[test]
    fn covered_music_counts_its_fade_out() {
        let mut c = core();
        at_time(&mut c, 0, "PLAY 1-20 pause/p").unwrap();
        let fx = at_time(&mut c, 10_000, "PLAY 1-60 goals/a MIX 3000").unwrap();
        assert_eq!(fx.events[0].body["position"], 13_000, "where it falls silent");
        at_time(&mut c, 20_000, "STOP 1-60").unwrap();
        assert_eq!(c.running(20_000), [(at(20), 13_000)]);
        // The goal is stopped while the music still fades: it goes on from where it is.
        at_time(&mut c, 21_000, "PLAY 1-60 goals/a MIX 3000").unwrap();
        at_time(&mut c, 22_000, "STOP 1-60").unwrap();
        assert_eq!(c.running(22_000), [(at(20), 15_000)]);
    }

    /// Requirements: RP-20 (#160).
    #[test]
    fn a_lane_added_again_has_its_full_volume_in_the_sound_too() {
        let mut c = core();
        at_time(&mut c, 0, "MIXER 1-20 VOLUME 0.5").unwrap();
        at_time(&mut c, 0, "LANE REMOVE 1-20").unwrap();
        let fx = at_time(&mut c, 0, "LANE ADD 1-20 Music").unwrap();
        assert_eq!(fx.audio, [Audio::Level { target: at(20), prop: MixerProp::Volume, level: 1.0, ms: 0 }]);
    }

    /// Requirements: RP-90 (#160): moved while the song fades out to the old end, it is heard again.
    #[test]
    fn an_end_point_moved_during_the_fade_out_brings_the_song_up_again() {
        let mut c = core();
        at_time(&mut c, 0, "LOADBG 1-60 goals/a FADE 3000").unwrap();
        at_time(&mut c, 0, "ENDPOINT 1-60 goals/a 10000").unwrap();
        at_time(&mut c, 0, "PLAY 1-60").unwrap();
        assert_eq!(c.tick(8_000).audio, [Audio::FadeOut { lane: at(60), fade: 2_000 }]);
        assert_eq!(at_time(&mut c, 8_500, "ENDPOINT 1-60 goals/a 40000").unwrap().audio, [Audio::Resume { lane: at(60), fade_in: FADE }]);
        assert_eq!(c.tick(37_000).audio, [Audio::FadeOut { lane: at(60), fade: 3_000 }]);
    }

    /// Requirements: RP-102 (#160): the places in a plan are told as they are in the end, and a refused edit leaves none.
    #[test]
    fn a_refused_edit_of_a_shuffled_plan_leaves_no_places() {
        let mut c = core();
        at_time(&mut c, 0, "LANE SET 1-60 SHUFFLE ON").unwrap();
        at_time(&mut c, 0, "LOADBG 1-60 goals/a").unwrap();
        let before = c.info(Some(at(60)), 0).unwrap();
        assert_eq!(at_time(&mut c, 0, "LOADBG 1-60 goals/b PLAN 9").unwrap_err(), 403);
        assert_eq!(c.info(Some(at(60)), 0).unwrap(), before);
    }

    /// Requirements: RP-113 (#160): the server is there before a big folder is read: a song not seen yet is not missing, and
    /// when all is read, those that are not there are.
    #[test]
    fn a_song_is_not_missing_while_the_folder_is_still_read() {
        let mut c = core();
        let info = c.media.remove("goals/b").unwrap();
        c.reading = Some((0, 0));
        for (n, clip) in [(60, "goals/b"), (50, "goals/x")] {
            c.lane(at(n)).unwrap().bg = Some(Cue { clip: clip.into(), seek: 0, mix: None, piece: Default::default(), place: None });
        }
        let cue = |c: &Core, n| c.info(Some(at(n)), 0).unwrap()["background"].clone();
        assert!(cue(&c, 60).get("missing").is_none() && cue(&c, 50).get("missing").is_none());
        assert_eq!(c.info(None, 0).unwrap()["reading"], json!({"read": 0, "of": 0}));
        assert_eq!(at_time(&mut c, 0, "PLAY 1-60").unwrap_err(), 404, "it cannot play yet");
        let fx = c.media_read(&MediaChange { added: vec![("goals/b".into(), info)], ..Default::default() });
        assert_eq!(names(&fx), ["READING", "MEDIA", "LOADBG", "LOADBG"]);
        assert!(cue(&c, 60).get("missing").is_none());
        assert_eq!(cue(&c, 50)["missing"], true);
        assert!(c.info(None, 0).unwrap().get("reading").is_none());
        at_time(&mut c, 0, "PLAY 1-60").unwrap();
        // Nothing new in the folder: only the end of it is told.
        let mut c = core();
        c.reading = Some((0, 0));
        assert_eq!(names(&c.media_read(&MediaChange::default())), ["READING"]);
    }
}
