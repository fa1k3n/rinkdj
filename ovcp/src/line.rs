//! OVCP lines (handover step 1): splitting a line into parameters, with quotes and escapes; `REQ` tags; and
//! reading a command. Commands and keywords are case-insensitive; parameters are not.

use crate::playlog::{Form, PlayLogOp, Wanted};
use std::fmt;

use crate::core::{Anchors, Curve, Shape, anchors};
use crate::game::{DataAdapter, Format, Overtime, TimeAdapter, secs};

/// `channel` or `channel-layer`, such as `1` or `1-60`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Addr {
    pub channel: u32,
    pub layer: Option<u32>,
}

/// The headphones (#215): a bus of its own, beside the channels of the arena. OVCP has it by its name, `PFL`; here it is a
/// channel with a number that `default.toml` cannot give, and one lane, its player.
pub const PFL: u32 = u32::MAX;

impl Addr {
    /// The PFL bus's player.
    pub const PLAYER: Addr = Addr { channel: PFL, layer: Some(1) };
}

impl fmt::Display for Addr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.layer {
            _ if self.channel == PFL => f.write_str("PFL"),
            Some(l) => write!(f, "{}-{}", self.channel, l),
            None => write!(f, "{}", self.channel),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Topic {
    State,
    Time,
    Match,
    /// What the channels sound like, 25 times a second: only for who asks for it by name.
    Spectrum,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixerProp {
    Duck,
    Volume,
    MasterVolume,
    /// How much of the arena is in the headphones (`MIXER PFL BLEND`): 0 only what is listened to, 1 only the arena.
    Blend,
}

/// `MIXER ch OUTPUT …` and `MIXER ch TEST`: a channel's sound outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputOp {
    /// `MIXER ch OUTPUT`: each output, its state and mute.
    List,
    /// `MIXER ch OUTPUT n MUTE [ON|OFF]`.
    Mute(Option<bool>),
    /// `MIXER ch TEST` (the unmuted outputs) or `MIXER ch OUTPUT n TEST`: a test tone.
    Test,
}

/// `STREAMING …` (#39): the streaming services' logins and status, and looking up links. Only Spotify is built.
#[derive(Clone, Debug, PartialEq)]
pub enum StreamingOp {
    /// `STREAMING`: every service's status.
    Status,
    /// `STREAMING <service> [LOGIN | CODE <url> | LOGOUT]`: one service; its name in capitals.
    Service(String, ServiceOp),
    /// `STREAMING LINK <url|uri>`: a track's, an album's or a playlist's tracks; the service comes from the link.
    Link(String),
    /// `STREAMING TRACKS`: every streaming track the server knows (from links, and tracks cued or played), with
    /// title and artist (#42).
    Tracks,
    /// `STREAMING FIND clip`: the Spotify tracks a file may be, the likeliest first (#176).
    Find(String),
    /// `STREAMING MATCH clip link|NONE`: this is the file's Spotify track, or it has none.
    Match(String, Option<String>),
}

/// What `STREAMING <service> …` asks of the service.
#[derive(Clone, Debug, PartialEq)]
pub enum ServiceOp {
    /// Nothing more: the service's status.
    Status,
    /// `LOGIN`: begin a login; gives the sign-in page.
    Login,
    /// `CODE <redirect-url>`: finish it with where the browser ended up.
    Code(String),
    Logout,
}

/// `MATCH SET`: what is set by hand; the rest is kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MatchSet {
    pub home: Option<u32>,
    pub away: Option<u32>,
    pub period: Option<u32>,
    pub clock: Option<String>,
    /// `RUN ON|OFF`: the clock by hand goes, or stands still (#414).
    pub run: Option<bool>,
    /// `HOMENAME "x"` / `AWAYNAME "x"`: a team's name by hand (#77), for a game without OVR; `""` takes it off.
    pub home_name: Option<String>,
    pub away_name: Option<String>,
    /// `HOMECODE x` / `AWAYCODE x`: the short form the scoreboard shows; made from the name when left out.
    pub home_code: Option<String>,
    pub away_code: Option<String>,
}

/// How a lane looks on every screen (#49): `COLOR #rrggbb|NONE`, `ICON name|"path data"|NONE`. None:
/// not given; `Some(None)` for COLOR and ICON: NONE, taken off.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaneLook {
    pub color: Option<Option<String>>,
    pub icon: Option<Option<String>>,
    /// Its songs in a random order (`SHUFFLE ON|OFF`), a new one each round when it starts over.
    pub shuffle: Option<bool>,
    /// STOP pauses its song instead of ending it (`HOLD ON|OFF`).
    pub hold: Option<bool>,
    /// `SMOOTH|LINEAR|CUT` after `MIX ms`: the shape of its fades (#91).
    pub shape: Option<Shape>,
    /// `THEN ch-layer MIX ms|BEAT [n]`; `Some(None)`: `THEN OFF`.
    pub then: Option<Option<Then>>,
    /// `WITH ch-layer …`, the lanes a press starts too; none: `WITH OFF`.
    pub with: Option<Vec<Addr>>,
}

/// The lane that takes over from another when its song is at its out point (#220), and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Then {
    pub lane: Addr,
    pub how: How,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// A crossfade over so many ms.
    Mix(u64),
    /// Matched to its tempo and its beats, over so many beats.
    Beat(u64),
}

/// How a press goes over from what plays to its own song (#419).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transition {
    /// The new song at once, as without any.
    #[default]
    Cut,
    /// A crossfade over so many ms.
    Crossfade(u64),
    /// Beat on beat, over so many beats; where the songs do not fit a crossfade over `mix` ms.
    Beat { beats: u64, mix: u64 },
}

/// The crossfade of a transition without a length, ms.
pub const CROSSFADE: u64 = 4_000;

impl Transition {
    /// How long the crossfade is, or the one that stands in for the beats; None: a cut.
    pub fn ms(&self) -> Option<u64> {
        match *self {
            Transition::Cut => None,
            Transition::Crossfade(ms) | Transition::Beat { mix: ms, .. } => Some(ms),
        }
    }

    /// `{"kind":"cut"}`, `{"kind":"crossfade","length":4000}`, `{"kind":"beat","beats":8,"length":4000}`.
    pub fn json(&self) -> serde_json::Value {
        match *self {
            Transition::Cut => serde_json::json!({"kind": "cut"}),
            Transition::Crossfade(ms) => serde_json::json!({"kind": "crossfade", "length": ms}),
            Transition::Beat { beats, mix } => serde_json::json!({"kind": "beat", "beats": beats, "length": mix}),
        }
    }

    /// `CUT`, `CROSSFADE [ms]` or `BEAT [n] [MIX ms]`, and nothing after it.
    fn read(p: &[String]) -> Result<Transition, Refusal> {
        let kind = p.first().ok_or(Refusal::Missing)?.to_ascii_uppercase();
        let rest = &p[1..];
        match (kind.as_str(), rest) {
            ("CUT", []) => Ok(Transition::Cut),
            ("CROSSFADE", []) => Ok(Transition::Crossfade(CROSSFADE)),
            ("CROSSFADE", [ms]) => Ok(Transition::Crossfade(mix(ms)?)),
            ("BEAT", _) => {
                let (beats, rest) = match rest {
                    [n, rest @ ..] if !n.eq_ignore_ascii_case("MIX") => (num(n)?, rest),
                    _ => (BEATS, rest),
                };
                let mix = match rest {
                    [] => CROSSFADE,
                    [w, ms] if w.eq_ignore_ascii_case("MIX") => mix(ms)?,
                    [w] if w.eq_ignore_ascii_case("MIX") => return Err(Refusal::Missing),
                    _ => return Err(Refusal::Bad),
                };
                if (1..=MAX_BEATS).contains(&beats) { Ok(Transition::Beat { beats, mix }) } else { Err(Refusal::Bad) }
            }
            _ => Err(Refusal::Bad),
        }
    }
}

/// The transition that a `PLAY` uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Uses {
    /// The one that is armed when it is played.
    Armed,
    /// This one; what is armed stays.
    This(Transition),
}

/// The beats of a `BEAT` without a number, and the most.
pub const BEATS: u64 = 8;
pub const MAX_BEATS: u64 = 64;

impl Then {
    pub fn new(lane: Addr, how: How) -> Option<Then> {
        let ok = lane.channel != PFL && lane.layer.is_some_and(|l| l > 0) && !matches!(how, How::Beat(n) if n == 0 || n > MAX_BEATS);
        ok.then_some(Then { lane, how })
    }

    /// The crossfade in ms; of a `BEAT` the one that stands in for it, as long as its beats at 120 a minute.
    pub fn ms(&self) -> u64 {
        match self.how {
            How::Mix(ms) => ms,
            How::Beat(n) => n * 500,
        }
    }

    /// `{"lane": "1-20", "mix": 4000}`, or `"beat": 8`.
    pub fn json(&self) -> serde_json::Value {
        match self.how {
            How::Mix(ms) => serde_json::json!({"lane": self.lane.to_string(), "mix": ms}),
            How::Beat(n) => serde_json::json!({"lane": self.lane.to_string(), "beat": n}),
        }
    }

    /// What [`Then::json`] wrote; None for anything else (it may come from a file).
    pub fn read(v: &serde_json::Value) -> Option<Then> {
        let o = v.as_object().filter(|o| o.len() == 2)?;
        let how = match (o.get("mix"), o.get("beat")) {
            (Some(m), None) => How::Mix(m.as_u64()?),
            (None, Some(n)) => How::Beat(n.as_u64()?),
            _ => return None,
        };
        Then::new(parse_addr(o.get("lane")?.as_str()?)?, how)
    }
}

/// `LANE …`: the lanes themselves.
#[derive(Clone, Debug, PartialEq)]
pub enum LaneOp {
    /// Every lane, or a channel's.
    List(Option<u32>),
    /// `LANE ADD ch-layer "Name" [RESUME ON|OFF] [AUTO ON|OFF] [MIX ms] [LOOP ON|OFF] [SHUFFLE ON|OFF] [HOLD ON|OFF] [COLOR c] [ICON i]`.
    Add {
        addr: Addr,
        name: String,
        resume: bool,
        auto: bool,
        mix: Option<u64>,
        looping: bool,
        look: LaneLook,
    },
    Remove(Addr),
    /// `LANE MOVE ch-layer ch-layer`: the lane with all it holds to another place, on its channel or another (#264).
    Move(Addr, Addr),
    /// `LANE SET ch-layer [NAME "x"] [RESUME ON|OFF] [AUTO ON|OFF] [MIX ms] [LOOP ON|OFF] [SHUFFLE ON|OFF] [HOLD ON|OFF]
    /// [COLOR c] [ICON i] [THEN ch-layer MIX ms|BEAT [n]|OFF] [WITH ch-layer …|OFF]`,
    /// any of them.
    Set {
        addr: Addr,
        name: Option<String>,
        resume: Option<bool>,
        auto: Option<bool>,
        mix: Option<u64>,
        looping: Option<bool>,
        look: LaneLook,
    },
}

/// `NETWORK …`: the network of a portable kit (#147).
#[derive(Clone, PartialEq)]
pub enum NetworkOp {
    /// `NETWORK`: which it is on, and its own network's password.
    Info,
    /// `NETWORK SCAN`: the networks in reach.
    Scan,
    /// `NETWORK OWN ["name" "password"]`: it makes its own network, with these from now on.
    Own(Option<(String, String)>),
    /// `NETWORK JOIN "name" ["password"]`: it joins the venue's.
    Join(String, Option<String>),
}

/// Without the passwords: a command may be printed.
impl std::fmt::Debug for NetworkOp {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            NetworkOp::Info => f.write_str("Info"),
            NetworkOp::Scan => f.write_str("Scan"),
            NetworkOp::Own(of) => write!(f, "Own({:?})", of.as_ref().map(|(n, _)| n)),
            NetworkOp::Join(n, _) => write!(f, "Join({n:?})"),
        }
    }
}

/// A Wi-Fi network's name as `ovdj-kit` takes it: 1 to 32 bytes, no control characters and no `;`.
fn wifi_name(s: &str) -> Result<String, Refusal> {
    let ok = (1..=32).contains(&s.len()) && !s.chars().any(|c| c.is_control() || c == ';');
    ok.then(|| s.to_string()).ok_or(Refusal::Bad)
}

/// A WPA password: 8 to 63 plain characters.
fn wifi_password(s: &str) -> Result<String, Refusal> {
    let ok = (8..=63).contains(&s.len()) && s.bytes().all(|b| (b' '..=b'~').contains(&b));
    ok.then(|| s.to_string()).ok_or(Refusal::Bad)
}

/// `VENUE …`: the lists of songs that `MEDIA EXPORT` made at the venues.
#[derive(Clone, Debug, PartialEq)]
pub enum VenueOp {
    List,
    /// `VENUE IMPORT {json}`: a venue's list, in place of its older one; it is planned for from now.
    Import(String),
    /// `VENUE USE name|NONE`: the venue planned for.
    Use(Option<String>),
    Remove(String),
}

/// `GAMETYPE …`: a game type (#49), the lanes of a game and what is prepared in them, as one JSON file.
#[derive(Clone, Debug, PartialEq)]
pub enum GameTypeOp {
    /// `GAMETYPE CHECK {json}`: what loading it would do, changing nothing.
    Check(String),
    /// `GAMETYPE LOAD {json}`: every lane replaced by the file's, all or nothing.
    Load(String),
    /// `GAMETYPE GET ["name"]`: the lanes as they are, as a game type file.
    Get(Option<String>),
    /// `GAMETYPE SPORT hockey|NONE` (#441): the sport of the game as it is, which GET writes.
    Sport(Option<String>),
}

/// `AUTOMATION …` (#335): the scripts there are, and the instances of them in this show.
#[derive(Clone, Debug, PartialEq)]
pub enum AutomationOp {
    /// `AUTOMATION`: how many there are, and the folder of the venue's own scripts.
    Info,
    /// `AUTOMATION SCRIPTS`: each with its parameters.
    Scripts,
    /// `AUTOMATION SCRIPT "id"`: its text.
    Script(String),
    List,
    /// `AUTOMATION ADD "script" [NAME "x"] [ON|OFF] [PARAMS {json}]`.
    Add {
        script: String,
        set: AutomationSet,
    },
    /// `AUTOMATION SET id [NAME "x"] [ON|OFF] [PARAMS {json}]`, any of them.
    Set {
        id: u32,
        set: AutomationSet,
    },
    Remove(u32),
    /// `AUTOMATION RUN id`: a shortcut runs it now (#351).
    Run(u32),
    /// `AUTOMATION LOG [n]`: what the instances did.
    Log(Option<usize>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutomationSet {
    pub name: Option<String>,
    pub on: Option<bool>,
    pub params: Option<serde_json::Map<String, serde_json::Value>>,
}

/// The rest of an `AUTOMATION` line; `text` as it was typed, since `PARAMS` has JSON after it.
fn automation(p: &[String], text: &str) -> Result<AutomationOp, Refusal> {
    let json = after_word(text, "PARAMS");
    // the words before it
    let before = json.map_or(Some(text), |j| text.get(..text.len() - j.len())).and_then(split);
    let p: Vec<String> = if json.is_some() { before.ok_or(Refusal::Unknown)?.into_iter().skip(1).collect() } else { p.to_vec() };
    let p = if json.is_some() { &p[..p.len() - 1] } else { &p[..] };
    let word = p.first().map(|w| w.to_ascii_uppercase());
    let set = |from: usize| -> Result<AutomationSet, Refusal> {
        let mut s = AutomationSet::default();
        if let Some(j) = json {
            let v: serde_json::Value = serde_json::from_str(j).map_err(|_| Refusal::Bad)?;
            s.params = Some(v.as_object().cloned().ok_or(Refusal::Bad)?);
        }
        let mut i = from;
        while let Some(w) = p.get(i) {
            match w.to_ascii_uppercase().as_str() {
                "NAME" => {
                    s.name = Some(p.get(i + 1).ok_or(Refusal::Missing)?.trim().to_string());
                    i += 1;
                }
                w => s.on = Some(on_off(w)?),
            }
            i += 1;
        }
        if s.name.as_ref().is_some_and(|n| !n.is_empty() && !crate::automation::good_name(n)) {
            return Err(Refusal::Bad);
        }
        Ok(s)
    };
    let id = || num(p.get(1).ok_or(Refusal::Missing)?).map(|n| n as u32);
    let script = || p.get(1).cloned().ok_or(Refusal::Missing);
    let most = |n: usize| if p.len() > n || json.is_some() { Err(Refusal::Bad) } else { Ok(()) };
    Ok(match word.as_deref() {
        None if json.is_none() => AutomationOp::Info,
        Some("SCRIPTS") => most(1).map(|_| AutomationOp::Scripts)?,
        Some("LIST") => most(1).map(|_| AutomationOp::List)?,
        Some("SCRIPT") => most(2).and_then(|_| script()).map(AutomationOp::Script)?,
        Some("REMOVE") => most(2).and_then(|_| id()).map(AutomationOp::Remove)?,
        Some("RUN") => most(2).and_then(|_| id()).map(AutomationOp::Run)?,
        Some("LOG") => {
            most(2)?;
            AutomationOp::Log(p.get(1).map(|n| num(n).map(|n| n as usize)).transpose()?)
        }
        Some("ADD") => AutomationOp::Add { script: script()?, set: set(2)? },
        Some("SET") => {
            let (id, set) = (id()?, set(2)?);
            if set == AutomationSet::default() {
                return Err(Refusal::Missing);
            }
            AutomationOp::Set { id, set }
        }
        _ => return Err(Refusal::Bad),
    })
}

/// What comes after `word` in `text`, as typed; not a word within quotes.
fn after_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let (mut quoted, mut escaped, mut start) = (false, false, None);
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            if start.take().is_some_and(|s: usize| text[s..i].eq_ignore_ascii_case(word)) {
                return Some(&text[i..]);
            }
            continue;
        }
        start.get_or_insert(i);
    }
    None
}

/// `SESSION …`: saved shows in DATA/sessions.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionOp {
    Info,
    List,
    /// Save under a name (the current one without), replacing a file of that name only with OVERWRITE.
    Save {
        name: Option<String>,
        overwrite: bool,
    },
    /// `SESSION RESTART`: a new game with the pads as they are: every lane from the first song of its plan, the match 0–0.
    Restart,
    /// Load a session; FRESH starts a new game with it (Played cleared, the score 0–0).
    Load {
        name: String,
        fresh: bool,
    },
    New,
    Delete(String),
    /// `SESSION PRIVATE ON|OFF` (#232): what is played is not logged, until the next session.
    Private(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum MatchOp {
    Info,
    /// The latest n events, or all.
    Log(Option<usize>),
    Set(MatchSet),
    /// Choose the game on OVR, or none (None: its data goes too).
    Game(Option<String>),
    /// `MATCH GAMETIME OVR|OFF`: what feeds the game time (#191); None: nothing, only `MATCH SET`.
    GameTime(Option<TimeAdapter>),
    /// `MATCH FORMAT`: how this game is played and every format there is (#289).
    Formats,
    /// `MATCH FORMAT USE "name"`, `… SAVE "name" PERIODS n LENGTH mm:ss …` (used too), `… REMOVE "name"`.
    UseFormat(String),
    SaveFormat(Format),
    RemoveFormat(String),
    /// `MATCH MATCHDATA OVR|OFF`: what feeds the match data. `MATCH OVR ON|OFF` is the same.
    MatchData(Option<DataAdapter>),
    Roster,
    /// `MATCH READ id` / `MATCH UNREAD id`: an event marked read or not, for every screen.
    Read(String, bool),
    /// `MATCH GAMES [YYYY-MM-DD]`: the day's games on the site (today without a date).
    Games(Option<String>),
}

/// What a queued song has of its own (#98), in CasparCG's words but for DELAY.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Piece {
    /// `LENGTH ms`: this entry plays that much from its SEEK, whatever the song's start and end points on the lane.
    pub length: Option<u64>,
    /// `AUTO`: it starts by itself when the one before ends: over its MIX, or as a cut.
    pub auto: bool,
    /// `DELAY ms`, with AUTO: that much silence before it.
    pub delay: Option<u64>,
    /// `FADE`: how long it fades out before its end, where no song takes over; None: 1 s at a `LENGTH`'s or an
    /// end point, else not at all.
    pub fade: Option<u64>,
    /// `PAST a b`, with AUTO MIX: the crossfade lies over a cut (#341); the song before has `a` ms more than up to the cut,
    /// and this one begins `b` ms sooner. Only kept, so that whoever takes the crossfade away can put the cut back.
    pub past: Option<(u64, u64)>,
}

impl Piece {
    /// Can it reach that far past the cut? Not without a crossfade, and not further than it is long.
    pub fn past_fits(past: Option<(u64, u64)>, auto: bool, mix: Option<u64>) -> bool {
        past.is_none_or(|(a, b)| auto && mix.is_some_and(|m| a.checked_add(b).is_some_and(|both| both <= m)))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// `TRANSITION [ARM …]` (#419): how the next press goes over from what plays; None: which it is.
    Transition(Option<Transition>),
    /// Adds to the lane's list: the first is the cue, later ones wait. Without SEEK, the song's start point on
    /// the lane. `AT n` puts it at entry n (1 is the cue); `REPLACE` takes the place of the cue (or of entry n).
    LoadBg {
        addr: Addr,
        clip: String,
        seek: Option<u64>,
        mix: Option<u64>,
        at: Option<usize>,
        replace: bool,
        piece: Piece,
    },
    /// `PLAY ch-layer THEN [ch-layer MIX ms|BEAT [n]]`: the lane hands over now (#220), as it is set to, or as said here (#335).
    HandOver(Addr, Option<Then>),
    /// `AUTOMATION …` (#335).
    Automation(AutomationOp),
    /// `PLAY ch-layer [clip] [SEEK ms] [MIX ms]`.
    Play {
        addr: Addr,
        clip: Option<String>,
        seek: Option<u64>,
        mix: Option<u64>,
        /// `PREVIEW` (with a clip, #77): heard as it will play, but it changes nothing of the lane: it does not go
        /// to Played, and an AUTO lane does not go on after it.
        preview: bool,
        /// `ONCE` (with a clip, #402): heard as any song, with its own in and out points, and it is no song of the lane: it does
        /// not go to Played, and the lane's points for it, its cue and what waits stay as they are.
        once: bool,
        /// `SMOOTH|LINEAR|CUT` after `MIX ms` (#91); None: the lane's own.
        shape: Option<Shape>,
        /// `TRANSITION …`, or for a screen's bare `PLAY` the one that is armed.
        transition: Option<Uses>,
    },
    /// `PLAY lane PREVIEW PLAN n [SEEK ms] [MIX ms]` (#98): the n-th song of the plan and the AUTO ones after it, heard as a press would
    /// play them, from `seek` in the entry's song; the list stays as it is.
    Try {
        addr: Addr,
        n: usize,
        seek: Option<u64>,
        mix: Option<u64>,
    },
    /// `PLAY PFL clip [SEEK ms] [LENGTH ms] [LANE ch-layer]` (#215): a song on the PFL bus's own player, heard in the
    /// headphones alone. The lane lends its points for the song and its level, and hears nothing of it.
    Listen {
        clip: String,
        seek: Option<u64>,
        length: Option<u64>,
        lane: Option<Addr>,
    },
    /// `MIXER ch-layer PFL [ON|OFF]` (#215): what the lane plays is in the headphones as well, before its fader.
    /// `MIXER ch PFL [ON|OFF]` (#322): what every lane of the channel plays.
    Pfl {
        addr: Addr,
        on: Option<bool>,
    },
    /// `START ch-layer clip [ms]`: a song's start point on a lane, read or set.
    Start {
        addr: Addr,
        clip: String,
        ms: Option<u64>,
    },
    /// `ENDPOINT ch-layer clip [ms|NONE]` (#77): where a song stops on a lane, read or set; `Some(None)` is NONE
    /// (it plays to its end).
    EndPoint {
        addr: Addr,
        clip: String,
        ms: Option<Option<u64>>,
    },
    /// `SHUFFLE ch-layer` (#77): the songs waiting behind the cue in a new random order, in one step.
    Shuffle(Addr),
    /// `POINTS clip [IN ms|NONE] [OUT ms|NONE]` (#122): the song's own in and out points, read or set. They are
    /// what it has when it is added to any lane. `Some(None)` is NONE (from its start, to its end).
    Points {
        clip: String,
        start: Option<Option<u64>>,
        end: Option<Option<u64>>,
    },
    /// `POINTS clip CHECKED` (#179): the DJ says a song marked "check the points" is right as it is.
    Checked(String),
    /// `SPONSOR clip ["name"|NONE]` (#403): whose song it is, for the sponsor report; read, set or taken away.
    Sponsor {
        clip: String,
        name: Option<Option<String>>,
    },
    /// `CUE lane n`: the n-th song of the lane's plan is the next one played. The plan keeps its order.
    Cue {
        addr: Addr,
        n: usize,
    },
    /// `LOADBG lane clip … PLAN n [REPLACE]`: a song put in the plan as its n-th, or in the place of the n-th.
    PlanLoad {
        addr: Addr,
        clip: String,
        seek: Option<u64>,
        mix: Option<u64>,
        n: usize,
        replace: bool,
        piece: Piece,
    },
    /// `MOVE lane PLAN from to [COUNT n] [TO lane]`: as MOVE, by places in the plan.
    PlanMove {
        addr: Addr,
        from: usize,
        to: usize,
        count: usize,
        into: Option<Addr>,
    },
    /// `CLEAR lane PLAN n [COUNT n]`.
    PlanClear {
        addr: Addr,
        n: usize,
        count: usize,
    },
    Lane(LaneOp),
    Session(SessionOp),
    GameType(GameTypeOp),
    Pause(Addr),
    Resume(Addr),
    /// `CALL ch-layer SEEK ms` (#94, as in CasparCG): the song playing or paused on the lane goes on from there. The
    /// lane's start point stays.
    Seek {
        addr: Addr,
        ms: u64,
    },
    Stop {
        addr: Addr,
        mix: Option<u64>,
        shape: Option<Shape>,
    },
    /// `CLEAR ch-layer`: the song and the cue go; `CLEAR ch-layer n`: entry n of the lane's list goes.
    Clear(Addr, Option<usize>),
    /// `MOVE ch-layer from to`: the entry at `from` moves to `to` in one step (1 is the cue).
    Move {
        addr: Addr,
        from: usize,
        to: usize,
        /// How many, from `from` on: a song and the AUTO songs after it move as one.
        count: usize,
        /// Another lane they move to; None: this one.
        into: Option<Addr>,
    },
    /// `MIXER MASTER VOLUME [level [ms]]` (#322): all channels of the arena together, 0 to 1.
    Master {
        level: Option<f64>,
        ms: u64,
    },
    /// `MIXER ch MUTE [ON|OFF]` (#322): the channel is silent, its level and its outputs stay as they are.
    MuteChannel {
        channel: u32,
        on: Option<bool>,
    },
    Mixer {
        addr: Addr,
        prop: MixerProp,
        level: Option<f64>,
        ms: u64,
    },
    /// `MIXER channel OUTPUT [n MUTE [ON|OFF] | n TEST]` and `MIXER channel TEST`.
    Output {
        channel: u32,
        output: Option<usize>,
        op: OutputOp,
    },
    /// `GAIN clip [dB|NONE]` (#92): a song's own level, wherever it plays, Spotify too; the inner None is `NONE` (0 dB).
    /// Without the level: read it.
    Gain {
        clip: String,
        db: Option<Option<f64>>,
    },
    /// `LEVELS clip [ms dB …|NONE]` (#133): the points between which a song's level moves, on top of its `GAIN`; the inner
    /// None is `NONE`. Without them: read them.
    Levels {
        clip: String,
        points: Option<Option<Anchors>>,
    },
    /// `MIXER channel LOUDNESS [OFF|lufs]`: how loud the channel's songs are made to be; the inner None is `OFF`.
    Loudness {
        channel: u32,
        target: Option<Option<f64>>,
    },
    /// `MIXER channel CURVE [LINEAR|SQUARE|LOG]`: how the channel's levels map to gain.
    Curve {
        channel: u32,
        curve: Option<Curve>,
    },
    Cls(Option<String>),
    /// `MEDIA LIST` (#134): every file as `CINF` gives it, a line each.
    MediaList,
    /// `MEDIA BEATS clip` (#406): where the file's beats are, ms from its beginning.
    MediaBeats(String),
    /// `MEDIA EXPORT venue` (#177): the songs the server holds, as a file to plan from somewhere else.
    MediaExport(String),
    /// `VENUE …` (#178): the venues whose songs are planned with here.
    Venue(VenueOp),
    /// `NETWORK …` (#147): a portable kit's Wi-Fi.
    Network(NetworkOp),
    Cinf(String),
    /// `WAVEFORM clip [SEEK ms LENGTH ms]` (#94, #98): how loud the file is along its length, or along that part (from, to).
    Waveform(String, Option<(u64, u64)>),
    /// `THUMBNAIL RETRIEVE clip` (as in CasparCG): the picture in the file, for its cover.
    Thumbnail(String),
    Info(Option<Addr>),
    /// `HELLO version name [TOKEN token]`: the token a paired screen was given by `PAIR`.
    Hello {
        version: String,
        name: String,
        token: Option<String>,
    },
    /// `PAIR`: the PIN to pair another screen with. `PAIR pin "name" [READONLY]`: pair this screen.
    Pair(Option<PairWith>),
    /// `PAIRED`: the paired screens.
    Paired,
    /// `UNPAIR "name"`: forget a paired screen.
    Unpair(String),
    /// `ADMIN "name" ON|OFF` (#232): a paired screen may read the play log, and what else weakens or shows it.
    Admin(String, bool),
    /// `PLAYLOG …` (#232).
    PlayLog(PlayLogOp),
    Subscribe(Vec<Topic>),
    Unsubscribe,
    Ping(Option<String>),
    /// `MESSAGES IDS|TEXT` (#259): refusals with the message's ID and values, for a screen that says them in its own language, or in words.
    Messages(bool),
    Version,
    Bye,
    Match(MatchOp),
    Streaming(StreamingOp),
    /// In the spec, but not built yet: answered 501.
    NotBuilt,
}

/// `PAIR pin "name" [READONLY]`.
#[derive(Clone, Debug, PartialEq)]
pub struct PairWith {
    pub pin: String,
    pub name: String,
    pub readonly: bool,
}

impl Command {
    /// What a screen that is not paired may send (and a screen on the server's own machine always may):
    /// saying who it is, pairing, and the framing.
    pub fn before_pairing(&self) -> bool {
        matches!(self, Command::Hello { .. } | Command::Pair(Some(_)) | Command::Ping(_) | Command::Messages(_) | Command::Version | Command::Bye)
    }

    /// What only an admin screen may send (#232): what shows the play log, and a private session, which is not in it.
    pub fn admin_only(&self) -> bool {
        matches!(self, Command::Admin(..) | Command::PlayLog(_) | Command::Session(SessionOp::Private(_)))
    }

    /// A command of the headphones, which has no use when there are none or nobody hears them. Muting an output of theirs,
    /// testing it and reading the state do.
    pub fn listens(&self) -> bool {
        match self {
            Command::Listen { .. } | Command::Pfl { .. } => true,
            Command::LoadBg { addr, .. }
            | Command::PlanLoad { addr, .. }
            | Command::Play { addr, .. }
            | Command::HandOver(addr, _)
            | Command::Try { addr, .. }
            | Command::Start { addr, .. }
            | Command::EndPoint { addr, .. }
            | Command::Shuffle(addr)
            | Command::Cue { addr, .. }
            | Command::PlanMove { addr, .. }
            | Command::PlanClear { addr, .. }
            | Command::Pause(addr)
            | Command::Resume(addr)
            | Command::Seek { addr, .. }
            | Command::Stop { addr, .. }
            | Command::Clear(addr, _)
            | Command::Move { addr, .. }
            | Command::Mixer { addr, .. } => addr.channel == PFL,
            _ => false,
        }
    }

    /// A command that names the PFL bus itself, which the venue may not have.
    pub fn pfl(&self) -> bool {
        self.listens() || matches!(self, Command::Output { channel: PFL, .. } | Command::Info(Some(Addr { channel: PFL, .. })))
    }

    /// What an automation script may send (#335): what plays, the levels, the lanes' settings and the game, and what only reads.
    /// Not what is the operator's: sessions, game types, the lanes themselves, pairing, the network, logins, the automation.
    pub fn for_scripts(&self) -> bool {
        match self {
            Command::Play { .. }
            | Command::HandOver(..)
            | Command::Stop { .. }
            | Command::Pause(_)
            | Command::Resume(_)
            | Command::Seek { .. }
            | Command::LoadBg { .. }
            | Command::Cue { .. }
            | Command::Clear(..)
            | Command::Move { .. }
            | Command::PlanLoad { .. }
            | Command::PlanMove { .. }
            | Command::PlanClear { .. }
            | Command::Shuffle(_)
            | Command::Transition(_)
            | Command::Mixer { .. }
            | Command::Master { .. }
            | Command::MuteChannel { .. }
            | Command::Lane(LaneOp::List(_) | LaneOp::Set { .. })
            | Command::Match(MatchOp::Info | MatchOp::Log(_) | MatchOp::Set(_))
            | Command::Info(Some(_))
            | Command::Cinf(_)
            | Command::Cls(_) => true,
            Command::Start { ms, .. } => ms.is_none(),
            Command::EndPoint { ms, .. } => ms.is_none(),
            Command::Points { start, end, .. } => start.is_none() && end.is_none(),
            Command::Sponsor { name, .. } => name.is_none(),
            _ => false,
        }
    }

    /// What a read-only screen (a scoreboard) may send: the above, and everything that changes nothing.
    pub fn reads_only(&self) -> bool {
        self.before_pairing()
            || match self {
                Command::Subscribe(_)
                | Command::Unsubscribe
                | Command::Info(_)
                | Command::Cls(_)
                | Command::MediaList
                | Command::MediaBeats(_)
                | Command::MediaExport(_)
                | Command::Cinf(_)
                | Command::Waveform(..)
                | Command::Thumbnail(_)
                | Command::Transition(None) => true,
                Command::Mixer { level, .. } | Command::Master { level, .. } => level.is_none(),
                Command::MuteChannel { on, .. } => on.is_none(),
                Command::Pfl { on, .. } => on.is_none(),
                Command::Curve { curve, .. } => curve.is_none(),
                Command::Loudness { target, .. } => target.is_none(),
                Command::Gain { db, .. } => db.is_none(),
                Command::Levels { points, .. } => points.is_none(),
                Command::Output { op, .. } => matches!(op, OutputOp::List | OutputOp::Mute(None)),
                Command::Start { ms, .. } => ms.is_none(),
                Command::EndPoint { ms, .. } => ms.is_none(),
                Command::Points { start, end, .. } => start.is_none() && end.is_none(),
                Command::Sponsor { name, .. } => name.is_none(),
                Command::Lane(op) => matches!(op, LaneOp::List(_)),
                Command::Session(op) => matches!(op, SessionOp::Info | SessionOp::List),
                Command::Venue(op) => matches!(op, VenueOp::List),
                Command::GameType(op) => matches!(op, GameTypeOp::Check(_) | GameTypeOp::Get(_)),
                Command::Automation(op) => {
                    !matches!(op, AutomationOp::Add { .. } | AutomationOp::Set { .. } | AutomationOp::Remove(_) | AutomationOp::Run(_))
                }
                Command::Match(op) => matches!(op, MatchOp::Info | MatchOp::Log(_) | MatchOp::Roster | MatchOp::Games(_) | MatchOp::Formats),
                Command::Streaming(op) => matches!(op, StreamingOp::Status | StreamingOp::Tracks | StreamingOp::Service(_, ServiceOp::Status)),
                _ => false,
            }
    }
}

/// Why a line was not taken: the reply's code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// 400: not understood; the line is echoed back.
    Unknown,
    /// 401: no such channel or lane.
    NoLane,
    /// 402: a parameter is missing.
    Missing,
    /// 403: a parameter is not allowed.
    Bad,
}

impl Refusal {
    pub fn code(self) -> u16 {
        match self {
            Refusal::Unknown => 400,
            Refusal::NoLane => 401,
            Refusal::Missing => 402,
            Refusal::Bad => 403,
        }
    }
}

/// One line read: its `REQ` ID, its command's name in capitals (for the reply), and the command or why not.
#[derive(Debug, PartialEq)]
pub struct Request {
    pub req: Option<String>,
    pub name: String,
    pub cmd: Result<Command, Refusal>,
    /// The line without its `REQ` tag, echoed after a 400.
    pub text: String,
}

/// Split a line into parameters: spaces separate them, double quotes hold spaces, and inside a parameter
/// `\"` is a quote, `\\` a backslash and `\n` a new line. None when a quote is left open.
pub fn split(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut have = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                match chars.next() {
                    Some('n') => cur.push('\n'),
                    Some(x) => cur.push(x),
                    None => cur.push('\\'),
                }
                have = true;
            }
            '"' => {
                quoted = !quoted;
                have = true;
            }
            c if c.is_whitespace() && !quoted => {
                if have {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            c => {
                cur.push(c);
                have = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if have {
        out.push(cur);
    }
    Some(out)
}

/// Quote a parameter when it needs it, so that `split` reads it back.
pub fn quote(p: &str) -> String {
    if !p.is_empty() && !p.chars().any(|c| c.is_whitespace() || c == '"' || c == '\\') {
        return p.to_string();
    }
    let mut s = String::from("\"");
    for c in p.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            c => s.push(c),
        }
    }
    s.push('"');
    s
}

/// A `REQ` ID: 1 to 32 letters, digits, `-` or `_`.
pub fn valid_req(id: &str) -> bool {
    (1..=32).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn parse_addr(s: &str) -> Option<Addr> {
    if s.eq_ignore_ascii_case("PFL") {
        return Some(Addr { channel: PFL, layer: None });
    }
    let (c, l) = match s.split_once('-') {
        Some((c, l)) => (c, Some(l)),
        None => (s, None),
    };
    let channel = c.parse().ok().filter(|c| *c != PFL)?;
    let layer = match l {
        Some(l) => Some(l.parse().ok()?),
        None => None,
    };
    Some(Addr { channel, layer })
}

/// Read one line.
pub fn parse(line: &str) -> Request {
    let line = line.trim_end_matches(['\r', '\n']);
    // With an open quote it has no words to go by, but its tag has (#362); and JSON is read as it is.
    let whole = split(line);
    let open = whole.is_none();
    let mut p = whole.unwrap_or_else(|| line.split_whitespace().map(String::from).collect());
    let mut req = None;
    let mut text = line.trim().to_string();
    if p.first().is_some_and(|w| w.eq_ignore_ascii_case("REQ")) {
        if p.len() < 3 || !valid_req(&p[1]) {
            return Request { req: None, name: String::new(), cmd: Err(Refusal::Unknown), text };
        }
        req = Some(p[1].clone());
        // The text after the tag, as typed.
        let mut rest = text.as_str();
        for _ in 0..2 {
            rest = rest.trim_start();
            rest = rest.split_once(char::is_whitespace).map(|x| x.1).unwrap_or("");
        }
        text = rest.trim().to_string();
        p.drain(..2);
    }
    let Some(first) = p.first() else {
        return Request { req, name: String::new(), cmd: Err(Refusal::Unknown), text };
    };
    let name = first.to_ascii_uppercase();
    // A game type is JSON: the rest of the line as it was typed, not split.
    if name == "GAMETYPE" && p.get(1).is_some_and(|w| w.eq_ignore_ascii_case("LOAD") || w.eq_ignore_ascii_case("CHECK")) {
        let json = words_after(&text, 2).to_string();
        let load = p[1].eq_ignore_ascii_case("LOAD");
        let cmd = if json.is_empty() {
            Err(Refusal::Missing)
        } else {
            Ok(Command::GameType(if load { GameTypeOp::Load(json) } else { GameTypeOp::Check(json) }))
        };
        return Request { req, name, cmd, text };
    }
    // So is a venue's list.
    if name == "VENUE" && p.get(1).is_some_and(|w| w.eq_ignore_ascii_case("IMPORT")) {
        let json = words_after(&text, 2).to_string();
        let cmd = if json.is_empty() { Err(Refusal::Missing) } else { Ok(Command::Venue(VenueOp::Import(json))) };
        return Request { req, name, cmd, text };
    }
    if open {
        return Request { req, name: String::new(), cmd: Err(Refusal::Unknown), text };
    }
    if name == "AUTOMATION" {
        return Request { req, cmd: automation(&p[1..], &text).map(Command::Automation), name, text };
    }
    let cmd = command(&name, &p[1..]);
    Request { req, name, cmd, text }
}

/// `text` without its first `n` words, as typed.
fn words_after(text: &str, n: usize) -> &str {
    let mut rest = text.trim_start();
    for _ in 0..n {
        rest = rest.split_once(char::is_whitespace).map(|x| x.1).unwrap_or("").trim_start();
    }
    rest.trim_end()
}

/// A song's own level goes from this to that, dB (#92).
pub const GAIN_MIN: f64 = -20.0;
pub const GAIN_MAX: f64 = 10.0;

fn num(s: &str) -> Result<u64, Refusal> {
    s.parse().map_err(|_| Refusal::Bad)
}

/// A crossfade's length: no longer than a game type takes (#368).
fn mix(s: &str) -> Result<u64, Refusal> {
    num(s).and_then(|n| if n <= crate::gametype::MAX_MIX { Ok(n) } else { Err(Refusal::Bad) })
}

/// Text without what cannot be seen: a control character is a space, one that has no width is left out (#363).
pub fn clean(s: &str) -> String {
    let unseen =
        |c: char| matches!(c, '\u{ad}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    let t: String = s.chars().filter(|c| !unseen(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.trim().to_string()
}

/// A name as people see it: [`clean`], with 1 to 60 characters, and something among them to see.
pub fn name_ok(s: &str) -> Option<String> {
    let n = clean(s);
    // what joins or colours the character before it, and the blanks that count as letters
    let seen = |c: char| !c.is_whitespace() && !matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{2800}' | '\u{3164}');
    (n.chars().any(seen) && n.chars().count() <= 60).then_some(n)
}

fn level(s: &str) -> Result<f64, Refusal> {
    let v: f64 = s.parse().map_err(|_| Refusal::Bad)?;
    if (0.0..=2.0).contains(&v) { Ok(v) } else { Err(Refusal::Bad) }
}

/// `SEEK n`, `MIX n` and `AT n` after the positional parameters, in any order.
struct Opts {
    seek: Option<u64>,
    mix: Option<u64>,
    at: Option<u64>,
    length: Option<u64>,
    delay: Option<u64>,
    fade: Option<u64>,
    plan: Option<u64>,
    shape: Option<Shape>,
}

fn opts(p: &[String], allowed: &[&str]) -> Result<Opts, Refusal> {
    let mut o = Opts { seek: None, mix: None, at: None, length: None, delay: None, fade: None, plan: None, shape: None };
    let mut i = 0;
    while i < p.len() {
        let k = p[i].to_ascii_uppercase();
        if !allowed.contains(&k.as_str()) {
            return Err(Refusal::Bad);
        }
        let v = p.get(i + 1).ok_or(Refusal::Missing)?;
        let v = if k == "MIX" { mix(v)? } else { num(v)? };
        match k.as_str() {
            "SEEK" => o.seek = Some(v),
            "MIX" => o.mix = Some(v),
            "LENGTH" => o.length = Some(v),
            "DELAY" => o.delay = Some(v),
            "FADE" => o.fade = Some(v),
            "PLAN" => o.plan = Some(v),
            _ => o.at = Some(v),
        }
        i += 2;
        // A shape after MIX, as CasparCG has a tween.
        if let Some(shape) = p.get(i).filter(|_| k == "MIX").and_then(|w| Shape::parse(w)) {
            o.shape = Some(shape);
            i += 1;
        }
    }
    Ok(o)
}

fn addr(p: &[String], i: usize) -> Result<Addr, Refusal> {
    parse_addr(p.get(i).ok_or(Refusal::Missing)?).ok_or(Refusal::NoLane)
}

/// `PLAY PFL clip [SEEK ms] [LENGTH ms] [LANE ch-layer]`.
fn listen(p: &[String]) -> Result<Command, Refusal> {
    let mut rest = p[2..].to_vec();
    let mut lent = None;
    if let Some(i) = rest.iter().position(|w| w.eq_ignore_ascii_case("LANE")) {
        lent = Some(lane(&rest, i + 1)?).filter(|a| a.channel != PFL);
        if lent.is_none() {
            return Err(Refusal::NoLane);
        }
        rest.drain(i..i + 2);
    }
    let o = opts(&rest, &["SEEK", "LENGTH"])?;
    if o.length == Some(0) {
        return Err(Refusal::Bad);
    }
    Ok(Command::Listen { clip: p[1].clone(), seek: o.seek, length: o.length, lane: lent })
}

/// A lane's address: a channel alone is not a lane.
fn lane(p: &[String], i: usize) -> Result<Addr, Refusal> {
    let a = addr(p, i)?;
    if a.channel == PFL {
        return Ok(Addr::PLAYER);
    }
    if a.layer.is_none() {
        return Err(Refusal::NoLane);
    }
    Ok(a)
}

fn command(name: &str, p: &[String]) -> Result<Command, Refusal> {
    let none_after = |n: usize| if p.len() > n { Err(Refusal::Bad) } else { Ok(()) };
    Ok(match name {
        "LOADBG" => {
            let addr = lane(p, 0)?;
            let clip = p.get(1).ok_or(Refusal::Missing)?.clone();
            let rest: Vec<String> = p[2..].to_vec();
            let replace = rest.iter().any(|w| w.eq_ignore_ascii_case("REPLACE"));
            let rest: Vec<String> = rest.into_iter().filter(|w| !w.eq_ignore_ascii_case("REPLACE")).collect();
            let auto = rest.iter().any(|w| w.eq_ignore_ascii_case("AUTO"));
            let rest: Vec<String> = rest.into_iter().filter(|w| !w.eq_ignore_ascii_case("AUTO")).collect();
            let mut rest = rest;
            let mut past = None;
            if let Some(i) = rest.iter().position(|w| w.eq_ignore_ascii_case("PAST")) {
                let ms = |n: usize| num(rest.get(i + n).ok_or(Refusal::Missing)?);
                past = Some((ms(1)?, ms(2)?)).filter(|p| *p != (0, 0));
                rest.drain(i..i + 3);
            }
            let o = opts(&rest, &["SEEK", "LENGTH", "MIX", "DELAY", "FADE", "AT", "PLAN"])?;
            // A pause is between two songs that follow each other, and nothing sounds in it to mix with.
            if o.length == Some(0) || o.delay.is_some() && (!auto || o.mix.is_some()) || !Piece::past_fits(past, auto, o.mix) {
                return Err(Refusal::Bad);
            }
            let piece = Piece { length: o.length, auto, delay: o.delay.filter(|d| *d > 0), fade: o.fade, past };
            if let Some(n) = o.plan {
                if o.at.is_some() {
                    return Err(Refusal::Bad);
                }
                return Ok(Command::PlanLoad { addr, clip, seek: o.seek, mix: o.mix, n: n as usize, replace, piece });
            }
            Command::LoadBg { addr, clip, seek: o.seek, mix: o.mix, at: o.at.map(|n| n as usize), replace, piece }
        }
        "CUE" => {
            none_after(2)?;
            Command::Cue { addr: lane(p, 0)?, n: num(p.get(1).ok_or(Refusal::Missing)?)? as usize }
        }
        "PLAY" => {
            let addr = lane(p, 0)?;
            if addr.channel == PFL && p.len() > 1 {
                return listen(p);
            }
            if p.get(1).is_some_and(|w| w.eq_ignore_ascii_case("THEN")) {
                if p.len() == 2 {
                    return Ok(Command::HandOver(addr, None));
                }
                none_after(5)?;
                let to = lane(p, 2)?;
                let number = p.get(4).map(|n| num(n)).transpose()?;
                let how = match p.get(3).ok_or(Refusal::Missing)?.to_ascii_uppercase().as_str() {
                    "MIX" => How::Mix(mix(p.get(4).ok_or(Refusal::Missing)?)?),
                    "BEAT" => How::Beat(number.unwrap_or(BEATS)),
                    _ => return Err(Refusal::Bad),
                };
                return Ok(Command::HandOver(addr, Some(Then::new(to, how).filter(|t| t.lane != addr).ok_or(Refusal::Bad)?)));
            }
            // A second word that is a keyword starts the options; anything else is a clip.
            let clip = p.get(1).filter(|w| !matches!(w.to_ascii_uppercase().as_str(), "SEEK" | "MIX" | "PREVIEW" | "ONCE" | "TRANSITION")).cloned();
            let from = if clip.is_some() { 2 } else { 1 };
            let rest = &p[from.min(p.len())..];
            // the last of it: what follows is the transition's own
            let (rest, transition) = match rest.iter().position(|w| w.eq_ignore_ascii_case("TRANSITION")) {
                Some(i) => (&rest[..i], Some(&rest[i + 1..])),
                None => (rest, None),
            };
            let transition = match transition {
                Some([w]) if w.eq_ignore_ascii_case("ARMED") => Some(Uses::Armed),
                Some(p) => Some(Uses::This(Transition::read(p)?)),
                None => None,
            };
            let preview = rest.iter().any(|w| w.eq_ignore_ascii_case("PREVIEW"));
            let once = rest.iter().any(|w| w.eq_ignore_ascii_case("ONCE"));
            let rest: Vec<String> = rest.iter().filter(|w| !["PREVIEW", "ONCE"].iter().any(|k| w.eq_ignore_ascii_case(k))).cloned().collect();
            if once && (preview || clip.is_none()) || preview && transition.is_some() {
                return Err(Refusal::Bad);
            }
            if clip.is_none() && preview {
                let o = opts(&rest, &["SEEK", "MIX", "PLAN"])?;
                let n = o.plan.ok_or(Refusal::Bad)? as usize;
                return Ok(Command::Try { addr, n, seek: o.seek, mix: o.mix });
            }
            let o = opts(&rest, &["SEEK", "MIX"])?;
            // SEEK goes with a clip: the cue has its own start point and is the lane's next song.
            if clip.is_none() && o.seek.is_some() || o.mix.is_some() && transition.is_some() {
                return Err(Refusal::Bad);
            }
            Command::Play { addr, clip, seek: o.seek, mix: o.mix, preview, once, shape: o.shape, transition }
        }
        "PAUSE" => {
            none_after(1)?;
            Command::Pause(lane(p, 0)?)
        }
        "RESUME" => {
            none_after(1)?;
            Command::Resume(lane(p, 0)?)
        }
        "STOP" => {
            let addr = lane(p, 0)?;
            let o = opts(&p[1..], &["MIX"])?;
            Command::Stop { addr, mix: o.mix, shape: o.shape }
        }
        "CLEAR" if p.get(1).is_some_and(|w| w.eq_ignore_ascii_case("PLAN")) => {
            none_after(5)?;
            let pos = |i: usize| -> Result<usize, Refusal> { num(p.get(i).ok_or(Refusal::Missing)?).map(|n| n as usize) };
            let count = match p.get(3) {
                Some(w) if w.eq_ignore_ascii_case("COUNT") => pos(4)?,
                Some(_) => return Err(Refusal::Bad),
                None => 1,
            };
            Command::PlanClear { addr: lane(p, 0)?, n: pos(2)?, count }
        }
        "CLEAR" => {
            none_after(2)?;
            Command::Clear(lane(p, 0)?, p.get(1).map(|s| num(s).map(|n| n as usize)).transpose()?)
        }
        "MOVE" => {
            let addr = lane(p, 0)?;
            let plan = p.get(1).is_some_and(|w| w.eq_ignore_ascii_case("PLAN"));
            let rest: Vec<String> = p.iter().enumerate().filter(|(i, _)| !(plan && *i == 1)).map(|(_, w)| w.clone()).collect();
            let p = &rest[..];
            let pos = |i: usize| -> Result<usize, Refusal> { num(p.get(i).ok_or(Refusal::Missing)?).map(|n| n as usize) };
            let (from, to) = (pos(1)?, pos(2)?);
            // `COUNT n`: that many from there on, as one; `TO ch-layer`: to another lane.
            let (mut count, mut into, mut i) = (1, None, 3);
            while let Some(k) = p.get(i) {
                match k.to_ascii_uppercase().as_str() {
                    "COUNT" => count = pos(i + 1)?,
                    "TO" => into = Some(lane(p, i + 1)?),
                    _ => return Err(Refusal::Bad),
                }
                i += 2;
            }
            if plan {
                return Ok(Command::PlanMove { addr, from, to, count, into });
            }
            Command::Move { addr, from, to, count, into }
        }
        "MIXER" => {
            if p.first().is_some_and(|w| w.eq_ignore_ascii_case("MASTER")) {
                if !p.get(1).ok_or(Refusal::Missing)?.eq_ignore_ascii_case("VOLUME") || p.len() > 4 {
                    return Err(Refusal::Bad);
                }
                let to = p.get(2).map(|s| level(s)).transpose()?;
                // it only fades
                if to.is_some_and(|l| l > 1.0) {
                    return Err(Refusal::Bad);
                }
                return Ok(Command::Master { level: to, ms: p.get(3).map(|s| num(s)).transpose()?.unwrap_or(0) });
            }
            let addr = addr(p, 0)?;
            if addr.channel != PFL && p.get(1).is_some_and(|w| w.eq_ignore_ascii_case("CURVE")) {
                if addr.layer.is_some() || p.len() > 3 {
                    return Err(Refusal::Bad);
                }
                let curve = p.get(2).map(|w| Curve::parse(w).ok_or(Refusal::Bad)).transpose()?;
                return Ok(Command::Curve { channel: addr.channel, curve });
            }
            let word = |i: usize| p.get(i).map(|w| w.to_ascii_uppercase());
            if addr.channel == PFL && !matches!(word(1).as_deref(), None | Some("BLEND" | "MASTERVOLUME" | "OUTPUT" | "TEST")) {
                return Err(Refusal::Bad);
            }
            match word(1).as_deref() {
                Some("PFL") => {
                    none_after(3)?;
                    let addr = if addr.layer.is_some() { lane(p, 0)? } else { addr };
                    return Ok(Command::Pfl { addr, on: p.get(2).map(|w| on_off(w)).transpose()? });
                }
                Some("MUTE") if addr.layer.is_none() && p.len() <= 3 => {
                    return Ok(Command::MuteChannel { channel: addr.channel, on: p.get(2).map(|w| on_off(w)).transpose()? });
                }
                Some("LOUDNESS") if addr.layer.is_none() && p.len() <= 3 => {
                    let target = match word(2).as_deref() {
                        None => None,
                        Some("OFF") => Some(None),
                        Some(n) => Some(Some(n.parse().ok().filter(|t| (-30.0..=-8.0).contains(t)).ok_or(Refusal::Bad)?)),
                    };
                    return Ok(Command::Loudness { channel: addr.channel, target });
                }
                Some("TEST") if addr.layer.is_none() && p.len() == 2 => {
                    return Ok(Command::Output { channel: addr.channel, output: None, op: OutputOp::Test });
                }
                Some("OUTPUT") => {
                    if addr.layer.is_some() {
                        return Err(Refusal::Bad);
                    }
                    let channel = addr.channel;
                    let Some(n) = p.get(2) else { return Ok(Command::Output { channel, output: None, op: OutputOp::List }) };
                    let n = num(n)? as usize;
                    let op = match (word(3).as_deref(), p.get(4)) {
                        (Some("MUTE"), w) if p.len() <= 5 => OutputOp::Mute(w.map(|w| on_off(w)).transpose()?),
                        (Some("TEST"), None) => OutputOp::Test,
                        (None, _) => return Err(Refusal::Missing),
                        _ => return Err(Refusal::Bad),
                    };
                    return Ok(Command::Output { channel, output: Some(n), op });
                }
                _ => {}
            }
            let prop = match p.get(1).ok_or(Refusal::Missing)?.to_ascii_uppercase().as_str() {
                "DUCK" => MixerProp::Duck,
                "VOLUME" => MixerProp::Volume,
                "MASTERVOLUME" => MixerProp::MasterVolume,
                "BLEND" => MixerProp::Blend,
                _ => return Err(Refusal::Bad),
            };
            match (prop, addr.layer) {
                (MixerProp::Volume, None) => return Err(Refusal::NoLane),
                (MixerProp::Duck | MixerProp::MasterVolume | MixerProp::Blend, Some(_)) => return Err(Refusal::Bad),
                _ => {}
            }
            let lv = p.get(2).map(|s| level(s)).transpose()?;
            let ms = p.get(3).map(|s| num(s)).transpose()?.unwrap_or(0);
            if matches!(prop, MixerProp::MasterVolume | MixerProp::Blend) && p.len() > 3 || p.len() > 4 {
                return Err(Refusal::Bad);
            }
            if prop == MixerProp::Blend && lv.is_some_and(|l| l > 1.0) {
                return Err(Refusal::Bad);
            }
            Command::Mixer { addr, prop, level: lv, ms }
        }
        "CLS" => Command::Cls(p.first().cloned()),
        "MEDIA" => {
            none_after(2)?;
            match p.first() {
                Some(w) if w.eq_ignore_ascii_case("EXPORT") => match p.get(1).map(|v| v.trim()) {
                    None => return Err(Refusal::Missing),
                    Some("") => return Err(Refusal::Bad),
                    Some(venue) => Command::MediaExport(venue.to_string()),
                },
                Some(w) if w.eq_ignore_ascii_case("BEATS") => Command::MediaBeats(p.get(1).ok_or(Refusal::Missing)?.clone()),
                Some(w) if w.eq_ignore_ascii_case("LIST") && p.len() == 1 => Command::MediaList,
                Some(_) => return Err(Refusal::Bad),
                None => return Err(Refusal::Missing),
            }
        }
        "CINF" => Command::Cinf(p.first().ok_or(Refusal::Missing)?.clone()),
        "WAVEFORM" => {
            let clip = p.first().ok_or(Refusal::Missing)?.clone();
            let o = opts(&p[1..], &["SEEK", "LENGTH"])?;
            let part = match (o.seek, o.length) {
                (None, None) => None,
                (from, Some(l)) if l > 0 => Some((from.unwrap_or(0), from.unwrap_or(0).saturating_add(l))),
                _ => return Err(Refusal::Bad),
            };
            Command::Waveform(clip, part)
        }
        "THUMBNAIL" => {
            if !p.first().ok_or(Refusal::Missing)?.eq_ignore_ascii_case("RETRIEVE") {
                return Err(Refusal::Bad);
            }
            none_after(2)?;
            Command::Thumbnail(p.get(1).ok_or(Refusal::Missing)?.clone())
        }
        "CALL" => {
            let addr = lane(p, 0)?;
            // SEEK is the only one built of CasparCG's calls.
            if !p.get(1).ok_or(Refusal::Missing)?.eq_ignore_ascii_case("SEEK") {
                return Err(Refusal::Bad);
            }
            none_after(3)?;
            Command::Seek { addr, ms: num(p.get(2).ok_or(Refusal::Missing)?)? }
        }
        "INFO" => Command::Info(p.first().map(|s| parse_addr(s).ok_or(Refusal::NoLane)).transpose()?),
        "HELLO" => {
            let version = p.first().ok_or(Refusal::Missing)?.clone();
            let name = p.get(1).ok_or(Refusal::Missing)?.clone();
            let token = match &p[2..] {
                [] => None,
                [k, t] if k.eq_ignore_ascii_case("TOKEN") => Some(t.clone()),
                [k] if k.eq_ignore_ascii_case("TOKEN") => return Err(Refusal::Missing),
                _ => return Err(Refusal::Bad),
            };
            Command::Hello { version, name, token }
        }
        "PAIR" => match p {
            [] => Command::Pair(None),
            [_] => return Err(Refusal::Missing),
            [pin, name, rest @ ..] => {
                let readonly = match rest {
                    [] => false,
                    [k] if k.eq_ignore_ascii_case("READONLY") => true,
                    _ => return Err(Refusal::Bad),
                };
                Command::Pair(Some(PairWith { pin: pin.clone(), name: name.clone(), readonly }))
            }
        },
        "PAIRED" => {
            none_after(0)?;
            Command::Paired
        }
        "UNPAIR" => {
            none_after(1)?;
            Command::Unpair(p.first().ok_or(Refusal::Missing)?.clone())
        }
        "ADMIN" => {
            none_after(2)?;
            Command::Admin(p.first().ok_or(Refusal::Missing)?.clone(), on_off(p.get(1).ok_or(Refusal::Missing)?)?)
        }
        "PLAYLOG" => Command::PlayLog(playlog_op(p)?),
        "SUBSCRIBE" => {
            let mut t = Vec::new();
            for w in p {
                t.push(match w.to_ascii_uppercase().as_str() {
                    "STATE" => Topic::State,
                    "TIME" => Topic::Time,
                    "MATCH" => Topic::Match,
                    "SPECTRUM" => Topic::Spectrum,
                    _ => return Err(Refusal::Bad),
                });
            }
            if t.is_empty() {
                t = vec![Topic::State, Topic::Time, Topic::Match];
            }
            Command::Subscribe(t)
        }
        "UNSUBSCRIBE" => Command::Unsubscribe,
        "PING" => Command::Ping(p.first().cloned()),
        "MESSAGES" => {
            none_after(1)?;
            match p.first().ok_or(Refusal::Missing)?.to_ascii_uppercase().as_str() {
                "IDS" => Command::Messages(true),
                "TEXT" => Command::Messages(false),
                _ => return Err(Refusal::Bad),
            }
        }
        "VERSION" => Command::Version,
        "BYE" => Command::Bye,
        "MATCH" => Command::Match(match_op(p)?),
        "STREAMING" => Command::Streaming(streaming_op(p)?),
        "TRANSITION" => Command::Transition(match p {
            [] => None,
            [w, rest @ ..] if w.eq_ignore_ascii_case("ARM") => Some(Transition::read(rest)?),
            _ => return Err(Refusal::Bad),
        }),
        "START" => {
            let addr = lane(p, 0)?;
            let clip = p.get(1).ok_or(Refusal::Missing)?.clone();
            none_after(3)?;
            Command::Start { addr, clip, ms: p.get(2).map(|s| num(s)).transpose()? }
        }
        "GAIN" => {
            let clip = p.first().ok_or(Refusal::Missing)?.clone();
            none_after(2)?;
            let db = p.get(1).map(|s| {
                if s.eq_ignore_ascii_case("NONE") {
                    return Ok(None);
                }
                let v: f64 = s.parse().map_err(|_| Refusal::Bad)?;
                if (GAIN_MIN..=GAIN_MAX).contains(&v) { Ok(Some((v * 10.0).round() / 10.0)) } else { Err(Refusal::Bad) }
            });
            Command::Gain { clip, db: db.transpose()? }
        }
        "SPONSOR" => {
            let clip = p.first().ok_or(Refusal::Missing)?.clone();
            none_after(2)?;
            let name = match p.get(1).map(|n| n.trim()) {
                None => None,
                Some(n) if n.eq_ignore_ascii_case("NONE") => Some(None),
                Some(n) if sponsor(n) => Some(Some(n.to_string())),
                Some(_) => return Err(Refusal::Bad),
            };
            Command::Sponsor { clip, name }
        }
        "LEVELS" => {
            let clip = p.first().ok_or(Refusal::Missing)?.clone();
            let points = match &p[1..] {
                [] => None,
                [w] if w.eq_ignore_ascii_case("NONE") => Some(None),
                all if all.len() % 2 == 1 => return Err(Refusal::Missing),
                all => {
                    let of = |c: &[String]| Ok((num(&c[0])?, c[1].parse::<f64>().map_err(|_| Refusal::Bad)?));
                    let all = all.chunks(2).map(of).collect::<Result<Vec<_>, Refusal>>()?;
                    Some(Some(anchors(all).ok_or(Refusal::Bad)?))
                }
            };
            Command::Levels { clip, points }
        }
        "ENDPOINT" => {
            let addr = lane(p, 0)?;
            let clip = p.get(1).ok_or(Refusal::Missing)?.clone();
            none_after(3)?;
            let ms = p.get(2).map(|s| if s.eq_ignore_ascii_case("NONE") { Ok(None) } else { num(s).map(Some) }).transpose()?;
            Command::EndPoint { addr, clip, ms }
        }
        "POINTS" => {
            let clip = p.first().ok_or(Refusal::Missing)?.clone();
            if p.len() == 2 && p[1].eq_ignore_ascii_case("CHECKED") {
                return Ok(Command::Checked(clip));
            }
            let (mut start, mut end) = (None, None);
            let mut i = 1;
            while let Some(w) = p.get(i) {
                let to = p.get(i + 1).ok_or(Refusal::Missing)?;
                let ms = if to.eq_ignore_ascii_case("NONE") { None } else { Some(num(to)?) };
                match w.to_ascii_uppercase().as_str() {
                    "IN" if start.is_none() => start = Some(ms),
                    "OUT" if end.is_none() => end = Some(ms),
                    _ => return Err(Refusal::Bad),
                }
                i += 2;
            }
            Command::Points { clip, start, end }
        }
        "SHUFFLE" => {
            none_after(1)?;
            Command::Shuffle(lane(p, 0)?)
        }
        "LANE" => Command::Lane(lane_op(p)?),
        "SESSION" => Command::Session(session_op(p)?),
        "GAMETYPE" => Command::GameType(match p.first().map(|w| w.to_ascii_uppercase()).as_deref() {
            None => return Err(Refusal::Missing),
            Some("GET") if p.len() <= 2 => GameTypeOp::Get(p.get(1).cloned()),
            Some("SPORT") => match &p[1..] {
                [] => return Err(Refusal::Missing),
                [s] if s.eq_ignore_ascii_case("NONE") => GameTypeOp::Sport(None),
                [s] if crate::gametype::is_sport(s) => GameTypeOp::Sport(Some(s.clone())),
                _ => return Err(Refusal::Bad),
            },
            Some(_) => return Err(Refusal::Bad),
        }),
        "VENUE" => Command::Venue(match (p.first().map(|w| w.to_ascii_uppercase()).as_deref(), &p[1.min(p.len())..]) {
            (None, _) | (Some("USE" | "REMOVE"), []) => return Err(Refusal::Missing),
            (Some("LIST"), []) => VenueOp::List,
            (Some("USE"), [v]) => VenueOp::Use(Some(v.clone()).filter(|v| !v.eq_ignore_ascii_case("NONE"))),
            (Some("REMOVE"), [v]) => VenueOp::Remove(v.clone()),
            _ => return Err(Refusal::Bad),
        }),
        "NETWORK" => Command::Network(match (p.first().map(|w| w.to_ascii_uppercase()).as_deref(), &p[1.min(p.len())..]) {
            (None, _) => NetworkOp::Info,
            (Some("SCAN"), []) => NetworkOp::Scan,
            (Some("OWN"), []) => NetworkOp::Own(None),
            (Some("OWN"), [n, w]) => NetworkOp::Own(Some((wifi_name(n)?, wifi_password(w)?))),
            (Some("OWN"), [_]) | (Some("JOIN"), []) => return Err(Refusal::Missing),
            (Some("JOIN"), [n]) => NetworkOp::Join(wifi_name(n)?, None),
            (Some("JOIN"), [n, w]) => NetworkOp::Join(wifi_name(n)?, Some(wifi_password(w)?)),
            _ => return Err(Refusal::Bad),
        }),
        "LOCK" | "BEGIN" | "COMMIT" | "DISCARD" | "KILL" => Command::NotBuilt,
        _ => return Err(Refusal::Unknown),
    })
}

fn on_off(s: &str) -> Result<bool, Refusal> {
    match s.to_ascii_uppercase().as_str() {
        "ON" => Ok(true),
        "OFF" => Ok(false),
        _ => Err(Refusal::Bad),
    }
}

/// A lane's settings as keyword and value: `NAME "x"`, `RESUME ON|OFF`, `AUTO ON|OFF`, `MIX ms`, `LOOP ON|OFF`,
/// `COLOR #rrggbb|NONE`, `ICON name|"path data"|NONE`, `THEN ch-layer MIX ms|BEAT [n]|OFF`, `WITH ch-layer …|OFF`.
#[derive(Default)]
struct LaneSettings {
    name: Option<String>,
    resume: Option<bool>,
    auto: Option<bool>,
    mix: Option<u64>,
    looping: Option<bool>,
    look: LaneLook,
}

fn lane_settings(p: &[String]) -> Result<LaneSettings, Refusal> {
    let mut s = LaneSettings::default();
    let mut i = 0;
    while let Some(k) = p.get(i) {
        let pair = &p[i..];
        let k = k.to_ascii_uppercase();
        i += 2;
        if k == "THEN" {
            if pair.get(1).ok_or(Refusal::Missing)?.eq_ignore_ascii_case("OFF") {
                s.look.then = Some(None);
                continue;
            }
            let to = lane(pair, 1)?;
            let number = pair.get(3).and_then(|n| n.parse().ok());
            let how = match pair.get(2).ok_or(Refusal::Missing)?.to_ascii_uppercase().as_str() {
                "MIX" => How::Mix(mix(pair.get(3).ok_or(Refusal::Missing)?)?),
                "BEAT" => How::Beat(number.unwrap_or(BEATS)),
                _ => return Err(Refusal::Bad),
            };
            s.look.then = Some(Some(Then::new(to, how).ok_or(Refusal::Bad)?));
            i += if number.is_some() { 2 } else { 1 };
            continue;
        }
        if k == "WITH" {
            if pair.get(1).ok_or(Refusal::Missing)?.eq_ignore_ascii_case("OFF") {
                s.look.with = Some(Vec::new());
                continue;
            }
            let mut with = vec![lane(pair, 1)?];
            while let Some(a) = p.get(i).and_then(|w| parse_addr(w)).filter(|a| a.layer.is_some()) {
                with.push(a);
                i += 1;
            }
            if with.iter().any(|a| a.channel == PFL) {
                return Err(Refusal::Bad);
            }
            let mut seen = std::collections::BTreeSet::new();
            with.retain(|a| seen.insert(*a));
            s.look.with = Some(with);
            continue;
        }
        if !matches!(k.as_str(), "NAME" | "RESUME" | "AUTO" | "MIX" | "LOOP" | "SHUFFLE" | "HOLD" | "COLOR" | "ICON") {
            return Err(Refusal::Bad);
        }
        let v = pair.get(1).ok_or(Refusal::Missing)?;
        let none = v.eq_ignore_ascii_case("NONE");
        match k.as_str() {
            "NAME" => s.name = Some(v.clone()),
            "RESUME" => s.resume = Some(on_off(v)?),
            "AUTO" => s.auto = Some(on_off(v)?),
            "LOOP" => s.looping = Some(on_off(v)?),
            "SHUFFLE" => s.look.shuffle = Some(on_off(v)?),
            "HOLD" => s.look.hold = Some(on_off(v)?),
            "COLOR" if none => s.look.color = Some(None),
            "COLOR" => s.look.color = Some(Some(crate::gametype::color(v).ok_or(Refusal::Bad)?)),
            "ICON" if none => s.look.icon = Some(None),
            // Untrusted: a built-in name or path data only, never markup.
            "ICON" => s.look.icon = Some(Some(crate::gametype::icon(v).ok_or(Refusal::Bad)?)),
            _ => {
                s.mix = Some(mix(v)?);
                if let Some(shape) = p.get(i).and_then(|w| Shape::parse(w)) {
                    s.look.shape = Some(shape);
                    i += 1;
                }
            }
        }
    }
    Ok(s)
}

fn lane_op(p: &[String]) -> Result<LaneOp, Refusal> {
    let sub = p.first().ok_or(Refusal::Missing)?.to_ascii_uppercase();
    let rest = &p[1..];
    Ok(match sub.as_str() {
        "LIST" => match rest {
            [] => LaneOp::List(None),
            [c] => {
                let a = parse_addr(c).ok_or(Refusal::NoLane)?;
                if a.layer.is_some() {
                    return Err(Refusal::Bad);
                }
                LaneOp::List(Some(a.channel))
            }
            _ => return Err(Refusal::Bad),
        },
        "ADD" => {
            let addr = lane(rest, 0)?;
            let name = rest.get(1).ok_or(Refusal::Missing)?.clone();
            let s = lane_settings(&rest[2..])?;
            if s.name.is_some() {
                return Err(Refusal::Bad);
            }
            LaneOp::Add {
                addr,
                name,
                resume: s.resume.unwrap_or(false),
                auto: s.auto.unwrap_or(false),
                mix: s.mix,
                looping: s.looping.unwrap_or(false),
                look: s.look,
            }
        }
        "REMOVE" => {
            if rest.len() > 1 {
                return Err(Refusal::Bad);
            }
            LaneOp::Remove(lane(rest, 0)?)
        }
        "MOVE" => {
            if rest.len() > 2 {
                return Err(Refusal::Bad);
            }
            LaneOp::Move(lane(rest, 0)?, lane(rest, 1)?)
        }
        "SET" => {
            let addr = lane(rest, 0)?;
            if rest.len() < 2 {
                return Err(Refusal::Missing);
            }
            let s = lane_settings(&rest[1..])?;
            LaneOp::Set { addr, name: s.name, resume: s.resume, auto: s.auto, mix: s.mix, looping: s.looping, look: s.look }
        }
        _ => return Err(Refusal::Bad),
    })
}

/// `STREAMING [LINK url | TRACKS | FIND clip | MATCH clip link|NONE | <service> [LOGIN | CODE url | LOGOUT]]`. Any other word can name a service
/// here; the hub answers 404 for one it does not have.
fn streaming_op(p: &[String]) -> Result<StreamingOp, Refusal> {
    let Some(first) = p.first() else { return Ok(StreamingOp::Status) };
    let first = first.to_ascii_uppercase();
    if first == "LINK" {
        return match p {
            [_] => Err(Refusal::Missing),
            [_, url] => Ok(StreamingOp::Link(url.clone())),
            _ => Err(Refusal::Bad),
        };
    }
    if first == "TRACKS" {
        return if p.len() == 1 { Ok(StreamingOp::Tracks) } else { Err(Refusal::Bad) };
    }
    if first == "FIND" {
        return match p {
            [_] => Err(Refusal::Missing),
            [_, clip] => Ok(StreamingOp::Find(clip.clone())),
            _ => Err(Refusal::Bad),
        };
    }
    if first == "MATCH" {
        return match p {
            [_] | [_, _] => Err(Refusal::Missing),
            [_, clip, to] => Ok(StreamingOp::Match(clip.clone(), Some(to.clone()).filter(|t| !t.eq_ignore_ascii_case("NONE")))),
            _ => Err(Refusal::Bad),
        };
    }
    let rest = &p[1..];
    let op = match rest.first().map(|w| w.to_ascii_uppercase()).as_deref() {
        None => ServiceOp::Status,
        Some("LOGIN" | "LOGOUT") if rest.len() > 1 => return Err(Refusal::Bad),
        Some("LOGIN") => ServiceOp::Login,
        Some("LOGOUT") => ServiceOp::Logout,
        Some("CODE") => match rest {
            [_] => return Err(Refusal::Missing),
            [_, url] => ServiceOp::Code(url.clone()),
            _ => return Err(Refusal::Bad),
        },
        Some(_) => return Err(Refusal::Bad),
    };
    Ok(StreamingOp::Service(first, op))
}

/// `PLAYLOG`, `PLAYLOG GAMES`, `PLAYLOG VERIFY [hash]`, `PLAYLOG EXPORT [GAME n] [FROM date] [TO date] [AS CSV|JSON|TEXT]`.
/// A sponsor's name: one line of 1 to 60 characters. `*` is all of them.
pub fn sponsor(name: &str) -> bool {
    !name.trim().is_empty() && name != "*" && name.chars().count() <= 60 && !name.chars().any(char::is_control)
}

fn playlog_op(p: &[String]) -> Result<PlayLogOp, Refusal> {
    let word = |i: usize| p.get(i).map(|w| w.to_ascii_uppercase());
    Ok(match (word(0).as_deref(), p.len()) {
        (None, _) => PlayLogOp::Status,
        (Some("GAMES"), 1) => PlayLogOp::Games,
        (Some("VERIFY"), 1) => PlayLogOp::Verify(None),
        (Some("VERIFY"), 2) if p[1].len() == 64 && p[1].bytes().all(|b| b.is_ascii_hexdigit()) => PlayLogOp::Verify(Some(p[1].clone())),
        (Some(op @ ("EXPORT" | "SPONSORS")), _) => {
            let mut w = Wanted { game: None, from: None, to: None, form: Form::Csv, sponsor: None, english: false };
            let mut i = 1;
            while let Some(k) = word(i) {
                let v = p.get(i + 1).ok_or(if matches!(k.as_str(), "GAME" | "FROM" | "TO" | "AS" | "SPONSOR" | "IN") {
                    Refusal::Missing
                } else {
                    Refusal::Bad
                })?;
                match k.as_str() {
                    "GAME" => w.game = Some(num(v)?),
                    "FROM" if is_date(v) => w.from = Some(v.clone()),
                    "TO" if is_date(v) => w.to = Some(v.clone()),
                    "SPONSOR" if op == "EXPORT" && (v == "*" || sponsor(v)) => w.sponsor = Some(v.trim().to_string()),
                    "IN" if op == "EXPORT" && v.eq_ignore_ascii_case("EN") => w.english = true,
                    "IN" if op == "EXPORT" && v.eq_ignore_ascii_case("SV") => w.english = false,
                    "AS" if op == "EXPORT" => {
                        w.form = match v.to_ascii_uppercase().as_str() {
                            "CSV" => Form::Csv,
                            "JSON" => Form::Json,
                            "TEXT" => Form::Text,
                            _ => return Err(Refusal::Bad),
                        }
                    }
                    _ => return Err(Refusal::Bad),
                }
                i += 2;
            }
            if op == "EXPORT" { PlayLogOp::Export(w) } else { PlayLogOp::Sponsors(w) }
        }
        _ => return Err(Refusal::Bad),
    })
}

fn session_op(p: &[String]) -> Result<SessionOp, Refusal> {
    let sub = p.first().ok_or(Refusal::Missing)?.to_ascii_uppercase();
    let rest = &p[1..];
    let flag = |w: Option<&String>, f: &str| -> Result<bool, Refusal> {
        match w {
            None => Ok(false),
            Some(w) if w.eq_ignore_ascii_case(f) => Ok(true),
            Some(_) => Err(Refusal::Bad),
        }
    };
    Ok(match sub.as_str() {
        "INFO" | "LIST" | "NEW" | "RESTART" if !rest.is_empty() => return Err(Refusal::Bad),
        "INFO" => SessionOp::Info,
        "LIST" => SessionOp::List,
        "NEW" => SessionOp::New,
        "RESTART" => SessionOp::Restart,
        "SAVE" => match rest {
            [] => SessionOp::Save { name: None, overwrite: true },
            [n] | [n, _] => SessionOp::Save { name: Some(n.clone()), overwrite: flag(rest.get(1), "OVERWRITE")? },
            _ => return Err(Refusal::Bad),
        },
        "LOAD" => match rest {
            [] => return Err(Refusal::Missing),
            [n] | [n, _] => SessionOp::Load { name: n.clone(), fresh: flag(rest.get(1), "FRESH")? },
            _ => return Err(Refusal::Bad),
        },
        "PRIVATE" => match rest {
            [] => return Err(Refusal::Missing),
            [v] => SessionOp::Private(on_off(v)?),
            _ => return Err(Refusal::Bad),
        },
        "DELETE" => match rest {
            [] => return Err(Refusal::Missing),
            [n] => SessionOp::Delete(n.clone()),
            _ => return Err(Refusal::Bad),
        },
        _ => return Err(Refusal::Bad),
    })
}

/// `mm:ss`, seconds under 60.
fn clock(s: &str) -> Result<String, Refusal> {
    let (m, sec) = s.split_once(':').ok_or(Refusal::Bad)?;
    let (m, sec): (u32, u32) = (m.parse().map_err(|_| Refusal::Bad)?, sec.parse().map_err(|_| Refusal::Bad)?);
    if sec >= 60 || m > 999 {
        return Err(Refusal::Bad);
    }
    Ok(format!("{m:02}:{sec:02}"))
}

/// `YYYY-MM-DD`, month 01–12 and day 01–31.
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && digits(0..4)
        && digits(5..7)
        && digits(8..10)
        && (1..=12).contains(&s[5..7].parse::<u32>().unwrap_or(0))
        && (1..=31).contains(&s[8..10].parse::<u32>().unwrap_or(0))
}

fn match_op(p: &[String]) -> Result<MatchOp, Refusal> {
    let sub = p.first().ok_or(Refusal::Missing)?.to_ascii_uppercase();
    let rest = &p[1..];
    Ok(match sub.as_str() {
        "INFO" | "ROSTER" if !rest.is_empty() => return Err(Refusal::Bad),
        "READ" | "UNREAD" => match rest {
            [] => return Err(Refusal::Missing),
            [id] if !id.is_empty() && id.len() <= 64 => MatchOp::Read(id.clone(), sub == "READ"),
            _ => return Err(Refusal::Bad),
        },
        "GAMES" => match rest {
            [] => MatchOp::Games(None),
            [d] if is_date(d) => MatchOp::Games(Some(d.clone())),
            _ => return Err(Refusal::Bad),
        },
        "INFO" => MatchOp::Info,
        "ROSTER" => MatchOp::Roster,
        "LOG" => match rest {
            [] => MatchOp::Log(None),
            [n] => MatchOp::Log(Some(num(n)? as usize)),
            _ => return Err(Refusal::Bad),
        },
        "FORMAT" => match rest {
            [] => MatchOp::Formats,
            [w, name] if w.eq_ignore_ascii_case("USE") => MatchOp::UseFormat(name.clone()),
            [w, name] if w.eq_ignore_ascii_case("REMOVE") => MatchOp::RemoveFormat(name.clone()),
            [w, name, set @ ..] if w.eq_ignore_ascii_case("SAVE") => {
                let mut f = Format { name: name.trim().into(), ..Format::default() };
                let time = |s: &str| clock(s).map(|c| secs(&c));
                // How many periods there are and how long is what a format is for: neither is guessed.
                let (mut periods, mut length) = (false, false);
                for kv in set.chunks(2) {
                    let [k, v] = kv else { return Err(Refusal::Missing) };
                    match k.to_ascii_uppercase().as_str() {
                        "PERIODS" => (f.periods, periods) = (num(v)?.min(99) as u32, true),
                        "LENGTH" => (f.length, length) = (time(v)?, true),
                        "INTERMISSION" => f.intermission = time(v)?,
                        "OVERTIME" if v.eq_ignore_ascii_case("NONE") => f.overtime = Overtime::None,
                        "OVERTIME" if v.eq_ignore_ascii_case("OPEN") => f.overtime = Overtime::Open,
                        "OVERTIME" => f.overtime = Overtime::Length(time(v)?),
                        "SHOOTOUT" if v.eq_ignore_ascii_case("ON") => f.shootout = true,
                        "SHOOTOUT" if v.eq_ignore_ascii_case("OFF") => f.shootout = false,
                        _ => return Err(Refusal::Bad),
                    }
                }
                if !(periods && length) {
                    return Err(Refusal::Missing);
                }
                MatchOp::SaveFormat(f)
            }
            [w] if ["USE", "SAVE", "REMOVE"].iter().any(|k| w.eq_ignore_ascii_case(k)) => return Err(Refusal::Missing),
            _ => return Err(Refusal::Bad),
        },
        "GAMETIME" => match rest {
            [] => return Err(Refusal::Missing),
            [v] if v.eq_ignore_ascii_case("OVR") => MatchOp::GameTime(Some(TimeAdapter::Ovr)),
            [v] if v.eq_ignore_ascii_case("OFF") => MatchOp::GameTime(None),
            _ => return Err(Refusal::Bad),
        },
        "MATCHDATA" => match rest {
            [] => return Err(Refusal::Missing),
            [v] if v.eq_ignore_ascii_case("OVR") => MatchOp::MatchData(Some(DataAdapter::Ovr)),
            [v] if v.eq_ignore_ascii_case("OFF") => MatchOp::MatchData(None),
            _ => return Err(Refusal::Bad),
        },
        "OVR" => match rest {
            [] => return Err(Refusal::Missing),
            [v] if v.eq_ignore_ascii_case("ON") => MatchOp::MatchData(Some(DataAdapter::Ovr)),
            [v] if v.eq_ignore_ascii_case("OFF") => MatchOp::MatchData(None),
            _ => return Err(Refusal::Bad),
        },
        "GAME" => match rest {
            [] => return Err(Refusal::Missing),
            [g] if g.eq_ignore_ascii_case("OFF") => MatchOp::Game(None),
            [g] if !g.is_empty() && g.len() <= 12 && g.bytes().all(|b| b.is_ascii_digit()) => MatchOp::Game(Some(g.clone())),
            _ => return Err(Refusal::Bad),
        },
        // `MATCH SET HOME 2 AWAY 1 PERIOD 2 CLOCK 12:34`, any of them, or `SCORE 2 1` for both.
        "SET" => {
            if rest.is_empty() {
                return Err(Refusal::Missing);
            }
            let mut s = MatchSet::default();
            let mut i = 0;
            while i < rest.len() {
                let k = rest[i].to_ascii_uppercase();
                let v = |j: usize| rest.get(i + j).ok_or(Refusal::Missing);
                match k.as_str() {
                    "SCORE" => {
                        s.home = Some(num(v(1)?)? as u32);
                        s.away = Some(num(v(2)?)? as u32);
                        i += 3;
                        continue;
                    }
                    "HOME" => s.home = Some(num(v(1)?)? as u32),
                    "AWAY" => s.away = Some(num(v(1)?)? as u32),
                    "PERIOD" => s.period = Some(num(v(1)?)? as u32),
                    "CLOCK" => s.clock = Some(clock(v(1)?)?),
                    "RUN" => s.run = Some(on_off(v(1)?)?),
                    "HOMENAME" => s.home_name = Some(v(1)?.clone()),
                    "AWAYNAME" => s.away_name = Some(v(1)?.clone()),
                    "HOMECODE" => s.home_code = Some(v(1)?.clone()),
                    "AWAYCODE" => s.away_code = Some(v(1)?.clone()),
                    _ => return Err(Refusal::Bad),
                }
                i += 2;
            }
            MatchOp::Set(s)
        }
        _ => return Err(Refusal::Bad),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Requirements: RP-21.
    #[test]
    fn splitting_quotes_and_escapes() {
        assert_eq!(split("PLAY 1-60  goals/x").unwrap(), ["PLAY", "1-60", "goals/x"]);
        assert_eq!(split(r#"HELLO 0.1 "bench tablet""#).unwrap(), ["HELLO", "0.1", "bench tablet"]);
        assert_eq!(split(r#"X "a \"b\" \\ c\nd""#).unwrap(), ["X", "a \"b\" \\ c\nd"]);
        assert_eq!(split(r#"X """#).unwrap(), ["X", ""]);
        assert_eq!(split(r#"X "open"#), None);
        assert!(split("   ").unwrap().is_empty());
        for p in ["plain", "with space", "q\"uote", "back\\slash", "new\nline", ""] {
            assert_eq!(split(&quote(p)).unwrap(), [p], "{p:?}");
        }
    }

    /// Requirements: RP-22.
    #[test]
    fn req_tags() {
        let r = parse("REQ 41 play 1-60\r\n");
        assert_eq!(r.req.as_deref(), Some("41"));
        assert_eq!(r.name, "PLAY");
        assert_eq!(r.text, "play 1-60");
        assert_eq!(
            r.cmd,
            Ok(Command::Play {
                addr: Addr { channel: 1, layer: Some(60) },
                clip: None,
                seek: None,
                mix: None,
                preview: false,
                once: false,
                shape: None,
                transition: None
            })
        );
        assert_eq!(parse("REQ bad!id PLAY 1-60").cmd, Err(Refusal::Unknown));
        assert_eq!(parse("REQ 7").cmd, Err(Refusal::Unknown));
        assert!(valid_req("a-B_9") && !valid_req("") && !valid_req(&"x".repeat(33)));
    }

    /// Requirements: RP-21.
    #[test]
    fn commands_and_refusals() {
        let a = Addr { channel: 1, layer: Some(60) };
        assert_eq!(
            parse("LOADBG 1-60 goals/x seek 24000 MIX 300").cmd,
            Ok(Command::LoadBg {
                addr: a,
                clip: "goals/x".into(),
                seek: Some(24000),
                mix: Some(300),
                at: None,
                replace: false,
                piece: Default::default()
            })
        );
        assert_eq!(
            parse("LOADBG 1-60 goals/y AT 2").cmd,
            Ok(Command::LoadBg { addr: a, clip: "goals/y".into(), seek: None, mix: None, at: Some(2), replace: false, piece: Default::default() })
        );
        assert_eq!(
            parse("loadbg 1-60 goals/y replace").cmd,
            Ok(Command::LoadBg { addr: a, clip: "goals/y".into(), seek: None, mix: None, at: None, replace: true, piece: Default::default() })
        );
        assert_eq!(parse("LOADBG 1-60 goals/y AT").cmd, Err(Refusal::Missing));
        assert_eq!(
            parse("PLAY 1-60 MIX 500").cmd,
            Ok(Command::Play { addr: a, clip: None, seek: None, mix: Some(500), preview: false, once: false, shape: None, transition: None })
        );
        assert_eq!(
            parse("PLAY 1-60 goals/x SEEK 5").cmd,
            Ok(Command::Play {
                addr: a,
                clip: Some("goals/x".into()),
                seek: Some(5),
                mix: None,
                preview: false,
                once: false,
                shape: None,
                transition: None
            })
        );
        // nothing plays over its own group (#264)
        assert_eq!(parse("PLAY 2-20 sfx/horn ALONGSIDE").cmd, Err(Refusal::Bad));
        assert_eq!(parse("CALL 1-60 seek 41300").cmd, Ok(Command::Seek { addr: a, ms: 41_300 }));
        assert_eq!(parse("CALL 1-60 SEEK").cmd, Err(Refusal::Missing));
        assert_eq!(parse("CALL 1-60 LOOP 1").cmd, Err(Refusal::Bad));
        assert_eq!(parse("STOP 1-60 MIX 800").cmd, Ok(Command::Stop { addr: a, mix: Some(800), shape: None }));
        // Playback commands take one lane, as in CasparCG: a bare channel is no lane.
        for l in ["STOP 1", "STOP 1 MIX 800", "PAUSE 1", "RESUME 1", "CLEAR 1", "LOADBG 1 goals/x"] {
            assert_eq!(parse(l).cmd, Err(Refusal::NoLane), "{l}");
        }
        assert_eq!(parse("CLEAR 1-60").cmd, Ok(Command::Clear(a, None)));
        assert_eq!(parse("CLEAR 1-60 2").cmd, Ok(Command::Clear(a, Some(2))));
        assert_eq!(parse("CLEAR 1-60 two").cmd, Err(Refusal::Bad));
        assert_eq!(parse("QUEUE 1-60 ADD goals/y").cmd, Err(Refusal::Unknown), "QUEUE is gone");
        assert_eq!(parse("move 1-60 3 1").cmd, Ok(Command::Move { addr: a, from: 3, to: 1, count: 1, into: None }));
        assert_eq!(parse("MOVE 1-60 3").cmd, Err(Refusal::Missing));
        assert_eq!(parse("MOVE 1 3 1").cmd, Err(Refusal::NoLane));
        assert_eq!(parse("MOVE 1-60 x 1").cmd, Err(Refusal::Bad));
        assert_eq!(parse("MOVE 1-60 3 1 2").cmd, Err(Refusal::Bad));
        assert_eq!(
            parse("MIXER 1 DUCK 0.2 300").cmd,
            Ok(Command::Mixer { addr: Addr { channel: 1, layer: None }, prop: MixerProp::Duck, level: Some(0.2), ms: 300 })
        );
        assert_eq!(parse("MIXER master volume 0.5 200").cmd, Ok(Command::Master { level: Some(0.5), ms: 200 }));
        assert_eq!(parse("MIXER MASTER VOLUME").cmd, Ok(Command::Master { level: None, ms: 0 }));
        for bad in ["MIXER MASTER VOLUME 1.1", "MIXER MASTER DUCK 0.5", "MIXER PFL MUTE ON", "MIXER 1-60 MUTE ON", "MIXER 1 MUTE LOUD"] {
            assert_eq!(parse(bad).cmd, Err(Refusal::Bad), "{bad}");
        }
        assert_eq!(parse("MIXER 1 MUTE").cmd, Ok(Command::MuteChannel { channel: 1, on: None }));
        assert_eq!(parse("MIXER 2 mute on").cmd, Ok(Command::MuteChannel { channel: 2, on: Some(true) }));
        assert_eq!(parse("MIXER 1 LOUDNESS").cmd, Ok(Command::Loudness { channel: 1, target: None }));
        // a song's own level, to a tenth of a dB
        assert_eq!(parse("GAIN goals/a 3.04").cmd, Ok(Command::Gain { clip: "goals/a".into(), db: Some(Some(3.0)) }));
        assert_eq!(parse("GAIN spotify:track:x -7.5").cmd, Ok(Command::Gain { clip: "spotify:track:x".into(), db: Some(Some(-7.5)) }));
        assert_eq!(parse("GAIN goals/a none").cmd, Ok(Command::Gain { clip: "goals/a".into(), db: Some(None) }));
        assert_eq!(parse("GAIN goals/a").cmd, Ok(Command::Gain { clip: "goals/a".into(), db: None }));
        assert!(parse("GAIN goals/a").cmd.unwrap().reads_only());
        assert_eq!(parse("GAIN goals/a 11").cmd, Err(Refusal::Bad));
        assert_eq!(parse("GAIN goals/a -21").cmd, Err(Refusal::Bad));
        assert_eq!(parse("GAIN").cmd, Err(Refusal::Missing));
        assert_eq!(parse("MIXER 1 loudness off").cmd, Ok(Command::Loudness { channel: 1, target: Some(None) }));
        assert_eq!(parse("MIXER 1 LOUDNESS -14.5").cmd, Ok(Command::Loudness { channel: 1, target: Some(Some(-14.5)) }));
        for bad in ["MIXER 1 LOUDNESS -7", "MIXER 1 LOUDNESS -31", "MIXER 1 LOUDNESS NaN", "MIXER 1 LOUDNESS -14 300", "MIXER 1-60 LOUDNESS -14"] {
            assert_eq!(parse(bad).cmd, Err(Refusal::Bad), "{bad}");
        }
        assert_eq!(parse("MIXER 1 CURVE").cmd, Ok(Command::Curve { channel: 1, curve: None }));
        assert_eq!(parse("MIXER 2 curve log").cmd, Ok(Command::Curve { channel: 2, curve: Some(Curve::Log) }));
        assert_eq!(parse("MIXER 1 CURVE CUBIC").cmd, Err(Refusal::Bad));
        assert_eq!(parse("MIXER 1-60 CURVE LINEAR").cmd, Err(Refusal::Bad), "a channel's, not a lane's");
        assert_eq!(parse("MIXER 1 CURVE LINEAR 300").cmd, Err(Refusal::Bad), "no duration");
        assert_eq!(parse("SUBSCRIBE").cmd, Ok(Command::Subscribe(vec![Topic::State, Topic::Time, Topic::Match])));
        assert_eq!(parse("PLYA 1-60").cmd, Err(Refusal::Unknown));
        assert_eq!(parse("PLAY").cmd, Err(Refusal::Missing));
        assert_eq!(parse("LOADBG 1-60").cmd, Err(Refusal::Missing));
        assert_eq!(parse("PLAY 1").cmd, Err(Refusal::NoLane));
        assert_eq!(parse("PLAY one-60").cmd, Err(Refusal::NoLane));
        assert_eq!(parse("LOADBG 1-60 x SEEK soon").cmd, Err(Refusal::Bad));
        assert_eq!(parse("MIXER 1 DUCK 7").cmd, Err(Refusal::Bad));
        assert_eq!(parse("MIXER 1-60 DUCK 0.5").cmd, Err(Refusal::Bad));
        assert_eq!(parse("LOCK 1 ACQUIRE x").cmd, Ok(Command::NotBuilt));
        assert_eq!(parse("HELLO 0.1 tablet").cmd, Ok(Command::Hello { version: "0.1".into(), name: "tablet".into(), token: None }));
        assert_eq!(
            parse("HELLO 0.1 tablet token abc").cmd,
            Ok(Command::Hello { version: "0.1".into(), name: "tablet".into(), token: Some("abc".into()) })
        );
        assert_eq!(parse("HELLO 0.1 tablet TOKEN").cmd, Err(Refusal::Missing));
        assert_eq!(parse("HELLO 0.1 tablet x").cmd, Err(Refusal::Bad));
        assert_eq!(parse("PAIR").cmd, Ok(Command::Pair(None)));
        let with = |readonly| Ok(Command::Pair(Some(PairWith { pin: "123456".into(), name: "Score board".into(), readonly })));
        assert_eq!(parse(r#"PAIR 123456 "Score board""#).cmd, with(false));
        assert_eq!(parse(r#"pair 123456 "Score board" readonly"#).cmd, with(true));
        assert_eq!(parse("PAIR 123456").cmd, Err(Refusal::Missing));
        assert_eq!(parse("PAIR 123456 a WRITE").cmd, Err(Refusal::Bad));
        assert_eq!(parse("PAIRED").cmd, Ok(Command::Paired));
        assert_eq!(parse(r#"UNPAIR "Score board""#).cmd, Ok(Command::Unpair("Score board".into())));
        assert_eq!(parse("UNPAIR").cmd, Err(Refusal::Missing));
    }

    /// Requirements: RP-29.
    #[test]
    fn what_a_screen_may_send_before_pairing_and_read_only() {
        let cmd = |l: &str| parse(l).cmd.unwrap();
        for l in ["HELLO 0.1 x", "PAIR 123456 x", "PING", "MESSAGES IDS", "VERSION", "BYE"] {
            assert!(cmd(l).before_pairing() && cmd(l).reads_only(), "{l}");
        }
        for l in [
            "SUBSCRIBE",
            "INFO",
            "CLS",
            "MEDIA LIST",
            "MEDIA BEATS goals/a",
            "MEDIA EXPORT Rink",
            "VENUE LIST",
            "MIXER 1 DUCK",
            "MATCH LOG",
            "SESSION LIST",
            "LANE LIST",
            "START 1-60 a",
            "WAVEFORM goals/a",
            "WAVEFORM goals/a SEEK 10000 LENGTH 5000",
            "THUMBNAIL RETRIEVE goals/a",
            "STREAMING",
            "STREAMING SPOTIFY",
            "STREAMING TRACKS",
        ] {
            assert!(!cmd(l).before_pairing() && cmd(l).reads_only(), "{l}");
        }
        for l in [
            "STREAMING SPOTIFY LOGIN",
            "STREAMING SPOTIFY LOGOUT",
            "STREAMING LINK spotify:track:x",
            "STREAMING FIND goals/a",
            "NETWORK",
            "NETWORK SCAN",
            "NETWORK OWN",
            "NETWORK JOIN Arena",
            "VENUE USE NONE",
            "VENUE REMOVE Rink",
            "VENUE IMPORT {}",
            "STREAMING MATCH goals/a NONE",
            "PAIR",
            "PAIRED",
            "UNPAIR x",
            "PLAY 1-60",
            "MIXER 1 DUCK 0.2",
            "LOADBG 1-60 a",
            "CLEAR 1-60 1",
            "MOVE 1-60 2 1",
            "MATCH READ x",
            "SESSION DELETE x",
            "START 1-60 a 5",
            "LOCK 1 ACQUIRE x",
        ] {
            assert!(!cmd(l).reads_only(), "{l}");
        }
    }

    /// Requirements: RP-12.
    #[test]
    fn lane_session_and_start_commands() {
        let a = Addr { channel: 1, layer: Some(35) };
        assert_eq!(parse("LANE LIST").cmd, Ok(Command::Lane(LaneOp::List(None))));
        assert_eq!(parse("lane list 2").cmd, Ok(Command::Lane(LaneOp::List(Some(2)))));
        assert_eq!(parse("LANE LIST 1-10").cmd, Err(Refusal::Bad));
        assert_eq!(
            parse(r#"LANE ADD 1-35 "Face-off" RESUME on"#).cmd,
            Ok(Command::Lane(LaneOp::Add {
                addr: a,
                name: "Face-off".into(),
                resume: true,
                auto: false,
                mix: None,
                looping: false,
                look: LaneLook::default()
            }))
        );
        assert_eq!(
            parse("LANE ADD 1-35 Warm-up").cmd,
            Ok(Command::Lane(LaneOp::Add {
                addr: a,
                name: "Warm-up".into(),
                resume: false,
                auto: false,
                mix: None,
                looping: false,
                look: LaneLook::default()
            }))
        );
        assert_eq!(
            parse("LANE ADD 1-35 Warm-up AUTO ON MIX 0").cmd,
            Ok(Command::Lane(LaneOp::Add {
                addr: a,
                name: "Warm-up".into(),
                resume: false,
                auto: true,
                mix: Some(0),
                looping: false,
                look: LaneLook::default()
            }))
        );
        assert_eq!(parse("LANE ADD 1 X").cmd, Err(Refusal::NoLane));
        assert_eq!(parse("LANE ADD 1-35").cmd, Err(Refusal::Missing));
        assert_eq!(parse("LANE ADD 1-35 X RESUME").cmd, Err(Refusal::Missing));
        assert_eq!(parse("LANE ADD 1-35 X RESUME MAYBE").cmd, Err(Refusal::Bad));
        assert_eq!(parse("LANE REMOVE 1-35").cmd, Ok(Command::Lane(LaneOp::Remove(a))));
        assert_eq!(parse("LANE MOVE 1-35 2-10").cmd, Ok(Command::Lane(LaneOp::Move(a, Addr { channel: 2, layer: Some(10) }))));
        assert_eq!(parse("LANE MOVE 1-35").cmd, Err(Refusal::Missing));
        assert_eq!(parse("LANE SET 1-35 PAD ON").cmd, Err(Refusal::Bad), "a sound effect is a lane as any other (#264)");
        assert_eq!(
            parse(r#"LANE SET 1-35 NAME "Big save" RESUME OFF"#).cmd,
            Ok(Command::Lane(LaneOp::Set {
                addr: a,
                name: Some("Big save".into()),
                resume: Some(false),
                auto: None,
                mix: None,
                looping: None,
                look: LaneLook::default()
            }))
        );
        assert_eq!(
            parse("LANE SET 1-35 auto on mix 1500").cmd,
            Ok(Command::Lane(LaneOp::Set {
                addr: a,
                name: None,
                resume: None,
                auto: Some(true),
                mix: Some(1500),
                looping: None,
                look: LaneLook::default()
            }))
        );
        assert_eq!(parse("LANE SET 1-35 AUTO MAYBE").cmd, Err(Refusal::Bad));
        assert_eq!(parse("LANE SET 1-35 AUTO ON MIX").cmd, Err(Refusal::Missing));
        assert_eq!(parse("LANE SET 1-35 MIX soon").cmd, Err(Refusal::Bad));
        assert_eq!(parse("LANE SET 1-35").cmd, Err(Refusal::Missing));
        assert_eq!(parse("LANE SET 1-35 COLOUR red").cmd, Err(Refusal::Bad));
        assert_eq!(parse("LANE").cmd, Err(Refusal::Missing));
        assert_eq!(parse("SESSION LIST").cmd, Ok(Command::Session(SessionOp::List)));
        assert_eq!(parse("SESSION SAVE").cmd, Ok(Command::Session(SessionOp::Save { name: None, overwrite: true })));
        assert_eq!(
            parse(r#"SESSION SAVE "Final 3" overwrite"#).cmd,
            Ok(Command::Session(SessionOp::Save { name: Some("Final 3".into()), overwrite: true }))
        );
        assert_eq!(parse(r#"SESSION SAVE "Final 3" NOW"#).cmd, Err(Refusal::Bad));
        assert_eq!(parse("SESSION LOAD x FRESH").cmd, Ok(Command::Session(SessionOp::Load { name: "x".into(), fresh: true })));
        assert_eq!(parse("SESSION LOAD").cmd, Err(Refusal::Missing));
        assert_eq!(parse("SESSION DELETE x").cmd, Ok(Command::Session(SessionOp::Delete("x".into()))));
        assert_eq!(parse("SESSION NEW now").cmd, Err(Refusal::Bad));
        assert_eq!(parse("SESSION RESTART").cmd, Ok(Command::Session(SessionOp::Restart)));
        assert_eq!(
            parse("START 1-60 goals/x 24000").cmd,
            Ok(Command::Start { addr: Addr { channel: 1, layer: Some(60) }, clip: "goals/x".into(), ms: Some(24000) })
        );
        assert_eq!(
            parse("START 1-60 goals/x").cmd,
            Ok(Command::Start { addr: Addr { channel: 1, layer: Some(60) }, clip: "goals/x".into(), ms: None })
        );
        assert_eq!(parse("START 1-60").cmd, Err(Refusal::Missing));
        assert_eq!(parse("START 1-60 x soon").cmd, Err(Refusal::Bad));
    }

    /// Requirements: RP-83, RP-84, RP-85.
    #[test]
    fn preview_end_points_and_shuffle() {
        let lane60 = Addr { channel: 1, layer: Some(60) };
        assert_eq!(parse("CUE 1-60 3").cmd, Ok(Command::Cue { addr: lane60, n: 3 }));
        assert_eq!(parse("MOVE 1-60 PLAN 3 1 COUNT 2").cmd, Ok(Command::PlanMove { addr: lane60, from: 3, to: 1, count: 2, into: None }));
        assert_eq!(parse("CLEAR 1-60 PLAN 3 COUNT 2").cmd, Ok(Command::PlanClear { addr: lane60, n: 3, count: 2 }));
        assert_eq!(parse("CLEAR 1-60 PLAN").cmd, Err(Refusal::Missing));
        assert!(matches!(parse("LOADBG 1-60 a AUTO PLAN 3 REPLACE").cmd, Ok(Command::PlanLoad { n: 3, replace: true, .. })));
        assert_eq!(parse("LOADBG 1-60 a AT 1 PLAN 3").cmd, Err(Refusal::Bad));
        assert_eq!(parse("CUE 1-60").cmd, Err(Refusal::Missing));
        assert_eq!(parse("CUE 1 2").cmd, Err(Refusal::NoLane));
        assert_eq!(parse("CUE 1-60 2 3").cmd, Err(Refusal::Bad));
        let a = Addr { channel: 1, layer: Some(60) };
        assert_eq!(
            parse("PLAY 1-60 goals/x PREVIEW").cmd,
            Ok(Command::Play {
                addr: a,
                clip: Some("goals/x".into()),
                seek: None,
                mix: None,
                preview: true,
                once: false,
                shape: None,
                transition: None
            })
        );
        assert_eq!(
            parse("play 1-60 goals/x seek 0 preview").cmd,
            Ok(Command::Play {
                addr: a,
                clip: Some("goals/x".into()),
                seek: Some(0),
                mix: None,
                preview: true,
                once: false,
                shape: None,
                transition: None
            })
        );
        // An entry of the list and what follows it by itself, only by its number (#98).
        assert_eq!(parse("PLAY 1-60 PREVIEW").cmd, Err(Refusal::Bad));
        let once = Command::Play {
            addr: a,
            clip: Some("goals/x".into()),
            seek: None,
            mix: Some(500),
            preview: false,
            once: true,
            shape: None,
            transition: None,
        };
        assert_eq!(parse("PLAY 1-60 goals/x once MIX 500").cmd, Ok(once));
        for bad in ["PLAY 1-60 ONCE", "PLAY 1-60 goals/x ONCE PREVIEW", "PLAY 1-60 goals/x ONCE LENGTH 5"] {
            assert_eq!(parse(bad).cmd, Err(Refusal::Bad), "{bad}");
        }
        assert_eq!(parse("PLAY 1-60 PREVIEW PLAN 2").cmd, Ok(Command::Try { addr: a, n: 2, seek: None, mix: None }));
        assert_eq!(parse("play 1-60 plan 2 seek 500 preview").cmd, Err(Refusal::Bad), "a clip called \"plan\" has no option 2");
        assert_eq!(parse("PLAY 1-60 PREVIEW PLAN 2 SEEK 500 MIX 100").cmd, Ok(Command::Try { addr: a, n: 2, seek: Some(500), mix: Some(100) }));
        assert_eq!(parse("ENDPOINT 1-60 goals/x 90000").cmd, Ok(Command::EndPoint { addr: a, clip: "goals/x".into(), ms: Some(Some(90000)) }));
        assert_eq!(parse("endpoint 1-60 goals/x none").cmd, Ok(Command::EndPoint { addr: a, clip: "goals/x".into(), ms: Some(None) }));
        assert_eq!(parse("ENDPOINT 1-60 goals/x").cmd, Ok(Command::EndPoint { addr: a, clip: "goals/x".into(), ms: None }));
        assert_eq!(parse("ENDPOINT 1-60").cmd, Err(Refusal::Missing));
        assert_eq!(parse("ENDPOINT 1 goals/x 5").cmd, Err(Refusal::NoLane));
        assert_eq!(parse("ENDPOINT 1-60 goals/x soon").cmd, Err(Refusal::Bad));
        assert_eq!(parse("SHUFFLE 1-20").cmd, Ok(Command::Shuffle(Addr { channel: 1, layer: Some(20) })));
        assert_eq!(parse("SHUFFLE 1").cmd, Err(Refusal::NoLane));
        assert_eq!(parse("SHUFFLE 1-20 now").cmd, Err(Refusal::Bad));
        assert!(parse("ENDPOINT 1-60 goals/x").cmd.unwrap().reads_only());
        // a song's own points (#122)
        let points = |clip: &str, start, end| Ok(Command::Points { clip: clip.into(), start, end });
        assert_eq!(parse("POINTS goals/x").cmd, points("goals/x", None, None));
        assert_eq!(parse("POINTS goals/x IN 5000 OUT 90000").cmd, points("goals/x", Some(Some(5000)), Some(Some(90000))));
        assert_eq!(parse("points goals/x out none").cmd, points("goals/x", None, Some(None)));
        assert_eq!(parse("POINTS \"a b/c d\" IN NONE").cmd, points("a b/c d", Some(None), None));
        assert_eq!(parse("POINTS").cmd, Err(Refusal::Missing));
        assert_eq!(parse("POINTS goals/x IN").cmd, Err(Refusal::Missing));
        assert_eq!(parse("POINTS goals/x IN soon").cmd, Err(Refusal::Bad));
        assert_eq!(parse("POINTS goals/x IN 1 IN 2").cmd, Err(Refusal::Bad));
        assert_eq!(parse("POINTS goals/x AT 1").cmd, Err(Refusal::Bad));
        assert!(parse("POINTS goals/x").cmd.unwrap().reads_only());
        assert!(!parse("POINTS goals/x IN 5").cmd.unwrap().reads_only());
        assert!(!parse("ENDPOINT 1-60 goals/x 5").cmd.unwrap().reads_only());
        assert!(!parse("SHUFFLE 1-20").cmd.unwrap().reads_only());
    }

    /// Requirements: RP-73, RP-75.
    #[test]
    fn output_commands() {
        let out = |output, op| Ok(Command::Output { channel: 1, output, op });
        assert_eq!(parse("MIXER 1 OUTPUT").cmd, out(None, OutputOp::List));
        assert_eq!(parse("MIXER 1 OUTPUT 2 MUTE OFF").cmd, out(Some(2), OutputOp::Mute(Some(false))));
        assert_eq!(parse("mixer 1 output 2 mute on").cmd, out(Some(2), OutputOp::Mute(Some(true))));
        assert_eq!(parse("MIXER 1 OUTPUT 2 MUTE").cmd, out(Some(2), OutputOp::Mute(None)));
        assert_eq!(parse("MIXER 1 OUTPUT 1 TEST").cmd, out(Some(1), OutputOp::Test));
        assert_eq!(parse("MIXER 1 TEST").cmd, out(None, OutputOp::Test));
        assert_eq!(parse("MIXER 1 OUTPUT 2").cmd, Err(Refusal::Missing));
        for l in [
            "MIXER 1-60 OUTPUT",
            "MIXER 1-60 TEST",
            "MIXER 1 OUTPUT 2 MUTE MAYBE",
            "MIXER 1 OUTPUT 2 MUTE ON 300",
            "MIXER 1 OUTPUT x MUTE",
            "MIXER 1 TEST 2",
        ] {
            assert_eq!(parse(l).cmd, Err(Refusal::Bad), "{l}");
        }
        let cmd = |l: &str| parse(l).cmd.unwrap();
        assert!(cmd("MIXER 1 OUTPUT").reads_only() && cmd("MIXER 1 OUTPUT 2 MUTE").reads_only());
        assert!(!cmd("MIXER 1 OUTPUT 2 MUTE OFF").reads_only() && !cmd("MIXER 1 TEST").reads_only());
    }

    /// Requirements: RP-52, RP-79.
    #[test]
    fn streaming_commands() {
        let st = |op| Ok(Command::Streaming(op));
        let sp = |op| st(StreamingOp::Service("SPOTIFY".into(), op));
        assert_eq!(parse("STREAMING").cmd, st(StreamingOp::Status));
        assert_eq!(parse("STREAMING SPOTIFY").cmd, sp(ServiceOp::Status));
        assert_eq!(parse("streaming spotify login").cmd, sp(ServiceOp::Login));
        assert_eq!(parse("STREAMING SPOTIFY LOGOUT").cmd, sp(ServiceOp::Logout));
        let url = "http://127.0.0.1:8898/login?code=c&state=s";
        assert_eq!(parse(&format!("STREAMING SPOTIFY CODE {url}")).cmd, sp(ServiceOp::Code(url.into())));
        assert_eq!(parse("STREAMING SPOTIFY CODE").cmd, Err(Refusal::Missing));
        assert_eq!(parse("STREAMING LINK spotify:track:x").cmd, st(StreamingOp::Link("spotify:track:x".into())));
        assert_eq!(parse("STREAMING link spotify:track:x").cmd, st(StreamingOp::Link("spotify:track:x".into())));
        assert_eq!(parse("STREAMING LINK").cmd, Err(Refusal::Missing));
        assert_eq!(parse("STREAMING LINK a b").cmd, Err(Refusal::Bad));
        assert_eq!(parse("STREAMING TRACKS").cmd, st(StreamingOp::Tracks));
        assert_eq!(parse("streaming tracks").cmd, st(StreamingOp::Tracks));
        assert_eq!(parse("STREAMING FIND \"goals/my song\"").cmd, st(StreamingOp::Find("goals/my song".into())));
        assert_eq!(parse("STREAMING MATCH goals/a spotify:track:x").cmd, st(StreamingOp::Match("goals/a".into(), Some("spotify:track:x".into()))));
        assert_eq!(parse("STREAMING match goals/a none").cmd, st(StreamingOp::Match("goals/a".into(), None)));
        assert_eq!((parse("STREAMING FIND").cmd, parse("STREAMING MATCH goals/a").cmd), (Err(Refusal::Missing), Err(Refusal::Missing)));
        assert_eq!(parse("STREAMING MATCH goals/a x y").cmd, Err(Refusal::Bad));
        assert_eq!(parse("STREAMING TRACKS rock").cmd, Err(Refusal::Bad));
        assert_eq!(parse("STREAMING SPOTIFY LOGIN now").cmd, Err(Refusal::Bad));
        assert_eq!(parse("STREAMING SPOTIFY PLAY").cmd, Err(Refusal::Bad));
        // Another service reads; the hub says it is not available.
        assert_eq!(parse("STREAMING applemusic login").cmd, st(StreamingOp::Service("APPLEMUSIC".into(), ServiceOp::Login)));
        // SPOTIFY is gone (#39): not understood.
        assert_eq!(parse("SPOTIFY").cmd, Err(Refusal::Unknown));
        assert_eq!(parse("SPOTIFY LINK spotify:track:x").cmd, Err(Refusal::Unknown));
    }

    /// Requirements: RP-43, RP-86.
    #[test]
    fn match_commands() {
        let set = |home, away, period, clock: Option<&str>| {
            Ok(Command::Match(MatchOp::Set(MatchSet { home, away, period, clock: clock.map(Into::into), ..MatchSet::default() })))
        };
        assert_eq!(parse("MATCH SET SCORE 2 1 PERIOD 3 CLOCK 5:07").cmd, set(Some(2), Some(1), Some(3), Some("05:07")));
        assert_eq!(parse("match set away 4").cmd, set(None, Some(4), None, None));
        assert_eq!(parse("MATCH SET CLOCK 12:60").cmd, Err(Refusal::Bad));
        assert_eq!(parse("MATCH SET SCORE 2").cmd, Err(Refusal::Missing));
        assert_eq!(parse("MATCH SET").cmd, Err(Refusal::Missing));
        assert_eq!(parse("MATCH SET GOALS 1").cmd, Err(Refusal::Bad));
        // Team names by hand (#77): each on its own, a name quoted.
        assert_eq!(
            parse(r#"MATCH SET HOMENAME "Testby HC" HOMECODE TBY AWAYNAME Norrby"#).cmd,
            Ok(Command::Match(MatchOp::Set(MatchSet {
                home_name: Some("Testby HC".into()),
                home_code: Some("TBY".into()),
                away_name: Some("Norrby".into()),
                ..MatchSet::default()
            })))
        );
        assert_eq!(parse("MATCH SET AWAYCODE").cmd, Err(Refusal::Missing));
        assert_eq!(parse("MATCH GAME 1195846").cmd, Ok(Command::Match(MatchOp::Game(Some("1195846".into())))));
        assert_eq!(parse("MATCH GAME off").cmd, Ok(Command::Match(MatchOp::Game(None))));
        assert_eq!(parse("MATCH GAME ../x").cmd, Err(Refusal::Bad));
        assert_eq!(parse("MATCH OVR on").cmd, Ok(Command::Match(MatchOp::MatchData(Some(DataAdapter::Ovr)))));
        assert_eq!(parse("MATCH OVR OFF").cmd, Ok(Command::Match(MatchOp::MatchData(None))));
        assert_eq!(parse("match gametime ovr").cmd, Ok(Command::Match(MatchOp::GameTime(Some(TimeAdapter::Ovr)))));
        assert_eq!(parse("MATCH GAMETIME OFF").cmd, Ok(Command::Match(MatchOp::GameTime(None))));
        assert_eq!(parse("MATCH MATCHDATA OVR").cmd, Ok(Command::Match(MatchOp::MatchData(Some(DataAdapter::Ovr)))));
        assert_eq!(parse("MATCH MATCHDATA off").cmd, Ok(Command::Match(MatchOp::MatchData(None))));
        // By hand is no adapter, and the score table is not built yet.
        for bad in ["MATCH GAMETIME HAND", "MATCH GAMETIME RS232", "MATCH GAMETIME NONE", "MATCH MATCHDATA NONE", "MATCH MATCHDATA OVR OVR"] {
            assert_eq!(parse(bad).cmd, Err(Refusal::Bad), "{bad}");
        }
        assert_eq!((parse("MATCH GAMETIME").cmd, parse("MATCH MATCHDATA").cmd), (Err(Refusal::Missing), Err(Refusal::Missing)));
        assert_eq!(parse("MATCH OVR").cmd, Err(Refusal::Missing));
        assert_eq!(parse("MATCH OVR MAYBE").cmd, Err(Refusal::Bad));
        assert_eq!(parse("MATCH LOG 5").cmd, Ok(Command::Match(MatchOp::Log(Some(5)))));
        assert_eq!(parse("MATCH").cmd, Err(Refusal::Missing));
        assert_eq!(parse("MATCH SCORE").cmd, Err(Refusal::Bad));
        assert_eq!(parse("MATCH READ 0724-goal-PRV").cmd, Ok(Command::Match(MatchOp::Read("0724-goal-PRV".into(), true))));
        assert_eq!(parse("match unread 1200-penalty-X-2").cmd, Ok(Command::Match(MatchOp::Read("1200-penalty-X-2".into(), false))));
        assert_eq!(parse("MATCH READ").cmd, Err(Refusal::Missing));
        assert_eq!(parse("MATCH READ a b").cmd, Err(Refusal::Bad));
        assert_eq!(parse("MATCH GAMES").cmd, Ok(Command::Match(MatchOp::Games(None))));
        assert_eq!(parse("MATCH GAMES 2026-12-20").cmd, Ok(Command::Match(MatchOp::Games(Some("2026-12-20".into())))));
        for bad in ["MATCH GAMES 2026-13-01", "MATCH GAMES 20261220", "MATCH GAMES ../x", "MATCH GAMES 2026-12-20 x"] {
            assert_eq!(parse(bad).cmd, Err(Refusal::Bad), "{bad}");
        }
    }

    /// Requirements: RP-122.
    #[test]
    fn the_kits_network_takes_only_names_and_passwords_a_network_can_have() {
        let net = |t: &str| parse(t).cmd;
        assert_eq!(net("NETWORK"), Ok(Command::Network(NetworkOp::Info)));
        assert_eq!(net("network own"), Ok(Command::Network(NetworkOp::Own(None))));
        assert_eq!(net(r#"NETWORK OWN "Vår DJ" "abcd 1234""#), Ok(Command::Network(NetworkOp::Own(Some(("Vår DJ".into(), "abcd 1234".into()))))));
        assert_eq!(net("NETWORK JOIN Guest"), Ok(Command::Network(NetworkOp::Join("Guest".into(), None))));
        assert_eq!(net("NETWORK JOIN"), Err(Refusal::Missing));
        assert_eq!(net("NETWORK OWN Name"), Err(Refusal::Missing));
        for bad in ["NETWORK JOIN Arena short", "NETWORK JOIN Arena lösenord1", "NETWORK JOIN a;b", r#"NETWORK JOIN "" 12345678"#, "NETWORK UP"] {
            assert_eq!(net(bad), Err(Refusal::Bad), "{bad}");
        }
        assert_eq!(net(&format!("NETWORK JOIN {}", "å".repeat(17))), Err(Refusal::Bad), "34 bytes");
        let shown = format!("{:?} {:?}", net("NETWORK JOIN Arena hemligt12"), net("NETWORK OWN Arena hemligt12"));
        assert!(!shown.contains("hemligt"), "no password in a log: {shown}");
    }

    /// Requirements: RP-151.
    #[test]
    fn the_game_format_commands() {
        let p = |s: &str| parse(&format!("MATCH FORMAT{s}")).cmd;
        assert_eq!((p(""), p(" use F14")), (Ok(Command::Match(MatchOp::Formats)), Ok(Command::Match(MatchOp::UseFormat("F14".into())))));
        assert!(parse("MATCH FORMAT").cmd.unwrap().reads_only());
        let f = Format { name: "U12 cup".into(), periods: 2, length: 900, intermission: 600, overtime: Overtime::Length(300), shootout: false };
        assert_eq!(
            p(" SAVE \"U12 cup\" PERIODS 2 LENGTH 15:00 INTERMISSION 10:00 OVERTIME 5:00 SHOOTOUT OFF"),
            Ok(Command::Match(MatchOp::SaveFormat(f)))
        );
        for bad in [" F14", " SAVE x PERIODS two LENGTH 15:00", " SAVE x PERIODS 2 LENGTH 15", " SAVE x COLOR red", " USE a b"] {
            assert_eq!(p(bad), Err(Refusal::Bad), "{bad}");
        }
        for short in [" USE", " SAVE", " SAVE x", " SAVE x PERIODS 2", " SAVE x PERIODS"] {
            assert_eq!(p(short), Err(Refusal::Missing), "{short}");
        }
    }

    /// Requirements: RP-141, RP-142.
    #[test]
    fn the_play_log_commands() {
        let export = |s: &str| match parse(s).cmd {
            Ok(Command::PlayLog(PlayLogOp::Export(w))) => Ok(w),
            Ok(c) => panic!("{c:?}"),
            Err(e) => Err(e),
        };
        let w = export("PLAYLOG EXPORT GAME 7 FROM 2026-12-01 TO 2026-12-24 AS text").unwrap();
        assert_eq!((w.game, w.from.as_deref(), w.to.as_deref(), w.form), (Some(7), Some("2026-12-01"), Some("2026-12-24"), Form::Text));
        let w = export("PLAYLOG EXPORT SPONSOR \"The Ice Bakery\" IN en").unwrap();
        assert_eq!((w.sponsor.as_deref(), w.english), (Some("The Ice Bakery"), true));
        assert_eq!(export("PLAYLOG EXPORT SPONSOR *").unwrap().sponsor.as_deref(), Some("*"));
        assert!(matches!(parse("PLAYLOG SPONSORS GAME 7").cmd, Ok(Command::PlayLog(PlayLogOp::Sponsors(Wanted { game: Some(7), .. })))));
        assert_eq!(parse("PLAYLOG SPONSORS AS CSV").cmd, Err(Refusal::Bad));
        let of = |name| Ok(Command::Sponsor { clip: "sfx/a".into(), name });
        assert_eq!(parse("SPONSOR sfx/a").cmd, of(None));
        assert_eq!(parse("SPONSOR sfx/a none").cmd, of(Some(None)));
        assert_eq!(parse("SPONSOR sfx/a \" The Ice Bakery \"").cmd, of(Some(Some("The Ice Bakery".into()))));
        for bad in ["SPONSOR sfx/a \"\"", "SPONSOR sfx/a *", &format!("SPONSOR sfx/a {}", "x".repeat(61))] {
            assert_eq!(parse(bad).cmd, Err(Refusal::Bad), "{bad}");
        }
        for bad in ["STIM 1", "FROM yesterday", "AS PDF", "ALL", "IN fi", "SPONSOR \"\""] {
            assert_eq!(export(&format!("PLAYLOG EXPORT {bad}")), Err(Refusal::Bad), "{bad}");
        }
        assert_eq!(export("PLAYLOG EXPORT GAME"), Err(Refusal::Missing));
        assert_eq!(parse("ADMIN \"My phone\" ON").cmd, Ok(Command::Admin("My phone".into(), true)));
        assert_eq!(parse("ADMIN Phone").cmd, Err(Refusal::Missing));
    }

    /// Requirements: RP-162.
    #[test]
    fn automation_lines_have_their_json_last_as_it_was_typed() {
        let op = |l: &str| match parse(l).cmd {
            Ok(Command::Automation(op)) => Ok(op),
            Ok(c) => panic!("{l}: {c:?}"),
            Err(e) => Err(e.code()),
        };
        let params = |v: serde_json::Value| Some(v.as_object().unwrap().clone());
        assert_eq!(op("AUTOMATION"), Ok(AutomationOp::Info));
        assert_eq!(
            op(r#"AUTOMATION ADD "my own" NAME "PARAMS \" x" off params {"a": "two  spaces \"q\"", "b": 1}"#),
            Ok(AutomationOp::Add {
                script: "my own".into(),
                set: AutomationSet {
                    name: Some("PARAMS \" x".into()),
                    on: Some(false),
                    params: params(serde_json::json!({"a": "two  spaces \"q\"", "b": 1})),
                },
            })
        );
        assert_eq!(op("AUTOMATION SET 3 ON"), Ok(AutomationOp::Set { id: 3, set: AutomationSet { on: Some(true), ..Default::default() } }));
        for (l, code) in [
            ("AUTOMATION PARAMS {}", 403),
            ("AUTOMATION ADD", 402),
            ("AUTOMATION SET 3", 402),
            ("AUTOMATION RUN", 402),
            ("AUTOMATION RUN x", 403),
            ("AUTOMATION RUN 1 2", 403),
            ("AUTOMATION SET x ON", 403),
            ("AUTOMATION ADD x NAME", 402),
            ("AUTOMATION ADD x PARAMS []", 403),
            ("AUTOMATION ADD x PARAMS {", 403),
            ("AUTOMATION LIST PARAMS {}", 403),
            ("AUTOMATION LIST 1", 403),
            ("AUTOMATION MAKE", 403),
        ] {
            assert_eq!(op(l), Err(code), "{l}");
        }
    }
}
