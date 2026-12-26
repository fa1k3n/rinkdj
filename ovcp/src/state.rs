//! What the server keeps on disk: its state (DATA/ovcp-state.json, after every change), the saved sessions
//! (DATA/sessions/NAME.ovcp.json) and the streaming tracks it has learned (DATA/ovcp-streaming-tracks.json, #42). The files follow the save rules of `ovdj-store` (#2): written whole through a
//! temporary file, a `.bak` of the last but one, and a damaged file kept aside with the backup used instead.
//!
//! A session (a [`Show`]) holds the lanes (names, resume, AUTO and its MIX, LOOP, volume), what each has cued, what
//! waits behind the cue, Played, the start points, and the match's manual values and the OVR game followed; never names read from OVR. The state is a
//! show plus the mixer (master volume, duck, curve per channel), the OVR connection on or off, and which session it came from.
//!
//! Nothing plays after a restart or a SESSION LOAD: a song that was playing goes back to its lane as cued, at its
//! start point (what was cued before it goes first among the waiting ones).
//!
//! The hub reaches the disk through a [`Store`]: [`DiskStore`] for the server, [`MemStore`] for tests.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ovdj_store::{Loaded, Saver};
use serde::{Deserialize, Serialize};

use crate::automation::Saved;
use crate::core::{AUTO_MIX, Anchors, Audio, Core, Cue, Curve, Lane, Points, Shape, anchors};
use crate::game::{Adapters, DataAdapter, Format, Game, GameTime, OVR, TimeAdapter};
use crate::line::{Addr, MatchOp, MixerProp, PFL, Piece};
use crate::playlog::LogFile;

/// The format of the files; a file says which one it has.
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedCue {
    pub clip: String,
    #[serde(default)]
    pub seek: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mix: Option<u64>,
    /// How much of the song this entry plays (#98); without it the lane's end point counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u64>,
    /// It starts by itself after the one before (#98).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade: Option<u64>,
    /// How far its crossfade reaches past the cut it lies over (#341).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub past: Option<(u64, u64)>,
    /// Its place in the lane's plan, when the lane plays in another order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedLane {
    pub name: String,
    #[serde(default)]
    pub resume: bool,
    #[serde(default = "one")]
    pub volume: f64,
    /// Back to back; a file from before AUTO has none, and the lane gets what the lanes built in then
    /// had (see `old_default`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mix: Option<u64>,
    /// LOOP; a file from before LOOP has none: as AUTO.
    #[serde(rename = "loop", default, skip_serializing_if = "Option::is_none")]
    pub looping: Option<bool>,
    /// SHUFFLE, when it is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shuffle: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<bool>,
    /// `linear` or `cut` (#91); none: smooth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    /// The lane it hands over to (#220), as [`crate::line::Then::json`] writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then: Option<serde_json::Value>,
    /// The lanes a press of it starts too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<String>,
    #[serde(default)]
    pub cued: Option<SavedCue>,
    /// What waits behind the cue. Files from before the lane model call it `queue`.
    #[serde(default, alias = "queue")]
    pub waiting: Vec<SavedCue>,
    /// Newest first.
    #[serde(default)]
    pub played: Vec<SavedCue>,
    /// Each song's start point on the lane, in ms.
    #[serde(default)]
    pub starts: BTreeMap<String, u64>,
    /// Each song's end point on the lane, in ms (#77): left out when none, so older files and their fingerprints
    /// stay as they were.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ends: BTreeMap<String, u64>,
    /// The lane's look (#49): left out when not set, so older files and their fingerprints stay as they were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Files from before #264 only: a sound effect was a kind of its own, one sound for every press ([`SavedLane::lane`]).
    #[serde(default, skip_serializing)]
    pub pad: bool,
}

impl SavedLane {
    /// As a lane is now (#264): a sound effect's one sound is a song that LOOP gives again to the next press.
    fn lane(self) -> SavedLane {
        if !self.pad {
            return self;
        }
        let cued = self.cued.or(self.played.into_iter().next());
        SavedLane { cued, played: Vec::new(), auto: Some(false), looping: Some(true), pad: false, ..self }
    }
}

fn one() -> f64 {
    1.0
}

/// The match's own values: the game followed on OVR, and the score, period and clock as last set by hand.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedMatch {
    #[serde(default)]
    pub game: Option<String>,
    #[serde(default)]
    pub score: (u32, u32),
    #[serde(default)]
    pub period: u32,
    #[serde(default)]
    pub clock: Option<String>,
    /// The teams set by hand (#77); left out when none, so older files and their fingerprints stay as they were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<SavedTeam>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<SavedTeam>,
    /// How the game is played (#289); left out when as seniors do, for the same reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Format>,
}

impl SavedMatch {
    /// The next game from 0–0: the teams set by hand (#77) and the format stay.
    pub fn next(&self) -> SavedMatch {
        SavedMatch { home: self.home.clone(), away: self.away.clone(), format: self.format.clone(), ..SavedMatch::default() }
    }
}

/// A team's name and short form: set by hand in [`SavedMatch`], or as shown (also OVR's) in a session's list entry.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedTeam {
    pub name: String,
    #[serde(default)]
    pub code: String,
}

impl SavedTeam {
    pub fn from(t: &crate::ovr::Team) -> SavedTeam {
        SavedTeam { name: t.name.clone(), code: t.code.clone() }
    }
    pub fn team(&self) -> crate::ovr::Team {
        crate::ovr::Team { name: self.name.clone(), code: self.code.clone() }
    }
}

/// What a session holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Show {
    /// Channel → layer → lane.
    pub lanes: BTreeMap<u32, BTreeMap<u32, SavedLane>>,
    #[serde(rename = "match", default)]
    pub match_: SavedMatch,
    /// The automation's instances (#335); left out when none, so older files and their fingerprints stay as they were.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automation: Vec<Saved>,
    /// The sport (#441); left out when none, for the same reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sport: Option<String>,
}

/// The headphones: how much of the arena is in them, and how loud they are.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPfl {
    pub blend: f64,
    pub mastervolume: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedMixer {
    pub mastervolume: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    pub duck: f64,
    pub curve: String,
    /// LUFS; None: off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loudness: Option<f64>,
}

/// What feeds the game time and the match data, as last switched; null: nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedAdapters {
    #[serde(default)]
    pub gametime: Option<TimeAdapter>,
    #[serde(default)]
    pub matchdata: Option<DataAdapter>,
}

/// DATA/ovcp-state.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub version: u32,
    /// The session loaded or saved last, if any.
    #[serde(default)]
    pub session: Option<String>,
    /// A fingerprint of the show as that session was loaded or saved: "unsaved changes" after a restart.
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub mixer: BTreeMap<u32, SavedMixer>,
    /// The master over all channels (#322); a file without: 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master: Option<f64>,
    /// The headphones' levels (#215).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pfl: Option<SavedPfl>,
    /// What feeds the game time and the match data (#191); not in sessions. A file without: as at the first start,
    /// what `default.toml` says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapters: Option<SavedAdapters>,
    /// While the clock by hand goes: when it was started, ms since 1970, and what it said then, ms (#459); not in sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub going: Option<(u64, u64)>,
    /// The venue's own game formats (#289).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<Format>,
    /// Only read, from a file from before #191: the OVR connection on (it fed both) or off.
    #[serde(default, skip_serializing)]
    pub ovr: Option<bool>,
    /// Each song's own in and out points (#122); not in sessions: they belong to the songs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub points: BTreeMap<String, Points>,
    /// Each song's own level, dB (`GAIN`, #92): the songs' own, as the media are; not in sessions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gains: BTreeMap<String, f64>,
    /// The sponsors of the songs (`SPONSOR`, #403); with the songs too.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sponsors: BTreeMap<String, String>,
    /// The points between which its level moves (`LEVELS`, #133); with the songs too.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub levels: BTreeMap<String, Anchors>,
    /// The songs of a plan made at home (#179) whose points are to be checked, and those the files here do not cover.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub check: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub uncovered: BTreeSet<String>,
    /// What renamed files were called before, and are called now (#383).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub renamed: BTreeMap<String, String>,
    pub show: Show,
}

/// A point of each song under the name the song has now; what is there under it already stays.
fn follow_points(points: &mut BTreeMap<String, u64>, core: &Core) {
    let old: Vec<String> = points.keys().filter(|c| core.renamed(c).is_some()).cloned().collect();
    for c in old {
        let ms = points.remove(&c).expect("a point");
        points.entry(core.renamed(&c).expect("renamed").clone()).or_insert(ms);
    }
}

impl SavedCue {
    /// The song by the name its file has now (#383).
    pub(crate) fn follow(&mut self, core: &Core) {
        if let Some(now) = core.renamed(&self.clip) {
            self.clip.clone_from(now);
        }
    }
}

impl Show {
    /// Its songs by the names their files have now (#383).
    pub fn follow(&mut self, core: &Core) {
        for l in self.lanes.values_mut().flat_map(|l| l.values_mut()) {
            l.cued.iter_mut().chain(&mut l.waiting).chain(&mut l.played).for_each(|c| c.follow(core));
            follow_points(&mut l.starts, core);
            follow_points(&mut l.ends, core);
        }
        self.automation.iter_mut().for_each(|a| {
            a.follow(|c| core.renamed(c));
        });
    }
}

impl State {
    /// The adapters saved, if any.
    pub fn adapters(&self) -> Option<Adapters> {
        let old = self.ovr.map(|on| if on { OVR } else { (None, None) });
        self.adapters.as_ref().map(|a| (a.gametime, a.matchdata)).or(old)
    }
}

/// DATA/sessions/NAME.ovcp.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionFile {
    pub version: u32,
    pub name: String,
    /// Seconds since 1970.
    #[serde(default)]
    pub saved: u64,
    pub show: Show,
    /// The teams shown when it was saved (#77), OVR's or set by hand, for `SESSION LIST` only: a session does not
    /// bring OVR's names back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teams: Option<(Option<SavedTeam>, Option<SavedTeam>)>,
}

pub(crate) fn cue(c: &Cue) -> SavedCue {
    let Piece { length, auto, delay, fade, past } = c.piece;
    SavedCue { clip: c.clip.clone(), seek: c.seek, mix: c.mix, length, auto, delay, fade, past, place: c.place }
}

fn unsave(c: &SavedCue) -> Cue {
    Cue {
        clip: c.clip.clone(),
        seek: c.seek,
        mix: c.mix,
        piece: Piece { length: c.length, auto: c.auto, delay: c.delay, fade: c.fade, past: c.past },
        place: c.place,
    }
}

/// A lane as it starts a new game: its plan from the first song on, nothing played.
pub fn restart(l: &SavedLane) -> SavedLane {
    let l = l.clone().lane();
    let mut all: Vec<SavedCue> = l.played.iter().rev().cloned().collect();
    all.extend(l.cued.iter().chain(&l.waiting).cloned());
    all.sort_by_key(|c| c.place); // stable: all None, as they are
    for c in &mut all {
        c.place = None;
    }
    let waiting = all.split_off(all.len().min(1));
    SavedLane { cued: all.pop(), waiting, played: Vec::new(), ..l }
}

/// A lane as saved: the song playing (or paused, or covered) is cued again at its start point.
pub fn save_lane(l: &Lane) -> SavedLane {
    let mut cued = l.bg.as_ref().map(cue);
    let mut waiting: Vec<SavedCue> = l.waiting.iter().map(cue).collect();
    // A preview leaves the lane as it was (#77): it is not cued again.
    if let Some(fg) = l.fg.as_ref().filter(|f| !f.preview && !f.once) {
        if let Some(c) = cued.take() {
            waiting.insert(0, c);
        }
        cued = Some(cue(&fg.played()));
    }
    SavedLane {
        name: l.name.clone(),
        resume: l.resume,
        auto: Some(l.auto),
        mix: Some(l.mix),
        looping: Some(l.looping),
        shuffle: l.shuffle.then_some(true),
        hold: l.hold.then_some(true),
        shape: (l.shape != Shape::Smooth).then(|| l.shape.name().to_lowercase()),
        then: l.then.map(|t| t.json()),
        with: l.with.iter().map(Addr::to_string).collect(),
        volume: l.volume,
        cued,
        waiting,
        played: l.played.iter().map(cue).collect(),
        starts: l.starts.clone(),
        ends: l.ends.clone(),
        color: l.color.clone(),
        icon: l.icon.clone(),
        pad: false,
    }
}

pub fn show(core: &Core, m: &SavedMatch) -> Show {
    Show {
        lanes: core.arena().map(|(c, ch)| (*c, ch.lanes.iter().map(|(n, l)| (*n, save_lane(l))).collect())).collect(),
        match_: m.clone(),
        automation: Vec::new(),
        sport: core.sport.clone(),
    }
}

pub fn mixer(core: &Core) -> BTreeMap<u32, SavedMixer> {
    core.arena()
        .map(|(c, ch)| {
            (
                *c,
                SavedMixer {
                    mastervolume: ch.master,
                    muted: ch.muted,
                    duck: core.duck_kept(*c),
                    curve: ch.curve.name().into(),
                    loudness: ch.loudness,
                },
            )
        })
        .collect()
}

/// A file from before AUTO (or LOOP) has none: its lane gets what the lanes built in then had. Intermission (1-10)
/// and Break music (1-20) were AUTO ON (MIX 2000) and LOOP ON, the others OFF.
fn old_default(channel: u32, layer: u32) -> bool {
    channel == 1 && (layer == 10 || layer == 20)
}

/// The channels a show has lanes on that the core (the venue) does not have.
pub fn channels_missing(core: &Core, show: &Show) -> Vec<u32> {
    show.lanes.iter().filter(|(c, l)| !l.is_empty() && !core.in_arena(**c)).map(|(c, _)| *c).collect()
}

/// Put a show's lanes in the core, nothing playing. A channel the core does not have is left out; a channel the
/// show does not have keeps its lanes. Gives what the audio engine must hear: every lane's volume.
pub fn apply_show(core: &mut Core, show: &Show) -> Vec<Audio> {
    core.hot = None;
    core.sport = show.sport.clone().filter(|s| crate::gametype::is_sport(s));
    for (c, lanes) in &show.lanes {
        let Some(ch) = core.channels.get_mut(c).filter(|_| *c != PFL) else { continue };
        ch.lanes = lanes
            .iter()
            .map(|(n, s)| {
                let s = s.clone().lane();
                let mut l = Lane::new(&s.name, s.resume);
                let old = old_default(*c, *n);
                l.auto = s.auto.unwrap_or(old);
                l.mix = s.mix.unwrap_or(if old && l.auto { AUTO_MIX } else { 0 });
                l.looping = s.looping.unwrap_or(old);
                l.shuffle = s.shuffle.unwrap_or(false);
                l.hold = s.hold.unwrap_or(false);
                l.shape = s.shape.as_deref().and_then(Shape::parse).unwrap_or_default();
                l.then = s.then.as_ref().and_then(crate::line::Then::read);
                l.with = s.with.iter().filter_map(|a| crate::line::parse_addr(a)).collect();
                l.volume = s.volume.clamp(0.0, 2.0);
                l.bg = s.cued.as_ref().map(unsave);
                l.waiting = s.waiting.iter().map(unsave).collect();
                // The first is the cue: an old file may have a queue and nothing cued.
                if l.bg.is_none() {
                    l.bg = l.waiting.pop_front();
                }
                l.played = s.played.iter().map(unsave).collect();
                l.starts = s.starts.clone();
                l.ends = s.ends.clone();
                // A look from a file is untrusted too: what is not a colour or a safe icon is left out.
                l.color = s.color.as_deref().and_then(crate::gametype::color);
                l.icon = s.icon.as_deref().and_then(crate::gametype::icon);
                (*n, l)
            })
            .collect();
    }
    core.drop_links();
    core.begin_rounds();
    // The first Spotify cue is the one held ready.
    let first = core
        .channels
        .iter()
        .flat_map(|(c, ch)| ch.lanes.iter().map(move |(n, l)| (Addr { channel: *c, layer: Some(*n) }, l)))
        .find(|(_, l)| l.bg.as_ref().is_some_and(|b| core.streams_here(&b.clip)))
        .map(|(a, _)| a);
    core.hot = first;
    let mut audio = core.trim_pfl();
    audio.extend(lane_levels(core));
    audio
}

fn lane_levels(core: &Core) -> Vec<Audio> {
    core.channels
        .iter()
        .flat_map(|(c, ch)| {
            ch.lanes.iter().map(move |(n, l)| Audio::Level {
                target: Addr { channel: *c, layer: Some(*n) },
                prop: MixerProp::Volume,
                level: l.volume,
                ms: 0,
            })
        })
        .collect()
}

/// Put the songs' own levels in the core; gives the audio instructions for them. One out of range is left out.
pub fn apply_gains(core: &mut Core, gains: &BTreeMap<String, f64>) -> Vec<Audio> {
    use crate::line::{GAIN_MAX, GAIN_MIN};
    core.gains = gains.iter().filter(|(_, g)| (GAIN_MIN..=GAIN_MAX).contains(*g) && **g != 0.0).map(|(c, g)| (c.clone(), *g)).collect();
    core.gains.iter().map(|(clip, g)| Audio::Gain { clip: clip.clone(), db: Some(*g) }).collect()
}

/// As [`apply_gains`], for the points between which the levels move.
pub fn apply_levels(core: &mut Core, levels: BTreeMap<String, Anchors>) -> Vec<Audio> {
    core.levels = levels.into_iter().filter_map(|(c, l)| Some((c, anchors(l)?))).collect();
    core.levels.iter().map(|(clip, l)| Audio::Levels { clip: clip.clone(), points: l.clone() }).collect()
}

pub fn pfl(core: &Core) -> Option<SavedPfl> {
    core.channels.get(&PFL).map(|c| SavedPfl { blend: c.blend, mastervolume: c.master })
}

/// The headphones' levels: the saved ones, else those of `default.toml`.
pub fn apply_pfl(core: &mut Core, saved: Option<SavedPfl>) -> Vec<Audio> {
    let Some(ch) = core.channels.get_mut(&PFL) else { return Vec::new() };
    if let Some(s) = saved {
        (ch.blend, ch.master) = (s.blend.clamp(0.0, 1.0), s.mastervolume.clamp(0.0, 2.0));
    }
    let level = |prop, level| Audio::Level { target: Addr { channel: PFL, layer: None }, prop, level, ms: 0 };
    vec![level(MixerProp::MasterVolume, ch.master), level(MixerProp::Blend, ch.blend)]
}

/// Put the saved mixer in the core; gives the audio instructions for it.
pub fn apply_mixer(core: &mut Core, mixer: &BTreeMap<u32, SavedMixer>) -> Vec<Audio> {
    let mut audio = Vec::new();
    for (c, m) in mixer {
        let Some(ch) = core.channels.get_mut(c) else { continue };
        ch.master = m.mastervolume.clamp(0.0, 2.0);
        ch.muted = m.muted;
        ch.duck = m.duck.clamp(0.0, 2.0);
        ch.curve = Curve::parse(&m.curve).unwrap_or_default();
        let target = Addr { channel: *c, layer: None };
        audio.push(Audio::Curve { channel: *c, curve: ch.curve });
        ch.loudness = m.loudness.filter(|t| (-30.0..=-8.0).contains(t));
        audio.push(Audio::Loudness { channel: *c, target: ch.loudness });
        audio.push(Audio::Level { target, prop: MixerProp::Duck, level: ch.duck, ms: 0 });
        audio.push(core.out_level(*c, 0));
    }
    audio
}

/// The master over all channels (#322), after [`apply_mixer`].
pub fn apply_master(core: &mut Core, saved: Option<f64>) -> Vec<Audio> {
    core.main = saved.unwrap_or(1.0).clamp(0.0, 1.0);
    if core.main == 1.0 {
        return Vec::new();
    }
    core.arena().map(|(c, _)| core.out_level(*c, 0)).collect()
}

/// The match's own values into the game: the game followed, then the values set by hand.
pub fn apply_match(game: &mut Game, m: &SavedMatch) -> Vec<crate::core::Event> {
    game.format = m.format.clone().unwrap_or_default();
    let events = game.apply(&MatchOp::Game(m.game.clone())).map(|(_, e)| e).unwrap_or_default();
    // While OVR gives the game time, its data rules.
    if game.gametime.is_none() || !game.connected {
        game.time = GameTime { score: m.score, period: m.period, clock: m.clock.clone(), ..GameTime::default() };
        game.from = None;
    }
    // OVR's names come before those by hand while it feeds a section, so they can come back as they were.
    game.hand = (m.home.as_ref().map(SavedTeam::team), m.away.as_ref().map(SavedTeam::team));
    events
}

/// A fingerprint of a show, to tell whether it changed since it was saved (FNV-1a over its JSON).
pub fn fingerprint(show: &Show) -> String {
    let json = serde_json::to_string(show).unwrap_or_default();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in json.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Session names: 1 to 60 characters with a letter or digit, trimmed.
pub fn check_name(name: &str) -> Option<String> {
    crate::line::name_ok(name).filter(|n| !slug(n).is_empty())
}

/// A file name from a session name: lower-case letters and digits, the rest as single dashes.
pub fn slug(name: &str) -> String {
    let s: String = name.trim().to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
}

/// Where the hub keeps its state and sessions.
pub trait Store: Send {
    /// The latest state, as JSON; written when the store can, the latest one winning.
    fn put_state(&mut self, json: String);
    /// Write the latest state now (before the server stops).
    fn flush(&mut self) {}
    /// Every session that can be read, newest first.
    fn list(&mut self) -> Vec<SessionFile>;
    fn exists(&mut self, name: &str) -> bool;
    fn read(&mut self, name: &str) -> Loaded<SessionFile>;
    /// Write a session; the store sets when it was saved.
    fn write(&mut self, file: SessionFile) -> Result<(), String>;
    /// Delete a session: false when there is none of that name.
    fn delete(&mut self, name: &str) -> Result<bool, String>;
    /// What went wrong while writing in the background since last asked.
    fn take_warning(&mut self) -> Option<String> {
        None
    }
    /// The play log (#232).
    fn play_log(&self) -> LogFile {
        LogFile::default()
    }
    /// The paired screens, as JSON (see [`crate::pair`]); None when there are none yet.
    fn screens(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Keep the paired screens, at once: only the server's owner may read them.
    fn put_screens(&mut self, _json: String) -> Result<(), String> {
        Ok(())
    }
    /// The streaming tracks learned so far, as JSON (see [`Tracks`]); None when there are none yet.
    fn tracks(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Keep the streaming tracks learned, at once.
    fn put_tracks(&mut self, _json: String) -> Result<(), String> {
        Ok(())
    }
    /// The venues' lists, as JSON (see [`crate::venues::Venues`]); None when there are none yet.
    fn venues(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Keep them, at once.
    fn put_venues(&mut self, _json: String) -> Result<(), String> {
        Ok(())
    }
    /// The Spotify tracks confirmed for files, as JSON (see [`Matches`]); None when there are none yet.
    fn matches(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Keep them, at once.
    fn put_matches(&mut self, _json: String) -> Result<(), String> {
        Ok(())
    }
}

/// The streaming tracks the server has learned (from `STREAMING LINK`, and the lengths it asked for), so their
/// titles, artists and lengths are known after a restart too (#42): `STREAMING TRACKS` lists them, `CINF` knows them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tracks {
    pub version: u32,
    pub tracks: Vec<SavedTrack>,
}

/// The venue's own automation scripts (#335), every `*.lua` of the folder: ID and text, by name. One that cannot be read, or is
/// too large, is left out.
pub fn read_scripts(dir: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        let small = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= crate::automation::MAX_TEXT as u64);
        if path.extension().is_none_or(|x| x != "lua") || !small {
            continue;
        }
        if let (Some(id), Ok(text)) = (path.file_stem().and_then(|s| s.to_str()), std::fs::read_to_string(&path)) {
            out.push((id.to_string(), text));
        }
    }
    out.sort();
    out
}

/// The files whose Spotify track the DJ confirmed on this computer (#176): the file's mark → `spotify:track:…`, and nothing
/// else of Spotify's. It stays here: no session, game type or export has it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Matches {
    pub version: u32,
    pub matches: BTreeMap<String, String>,
    /// The marks of those whose track is not as long as the file, or may not be (#179).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub other: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTrack {
    pub clip: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    pub length: u64,
    /// The cover (#82); missing in files from before it, and fetched again once Spotify is ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<String>,
    /// When it was first seen (#134), seconds since 1970; 0 in files from before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub added: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The files in DATA.
pub struct DiskStore {
    data: PathBuf,
    sessions: PathBuf,
    saver: Saver,
    plays: LogFile,
    warnings: Arc<Mutex<Vec<String>>>,
}

pub const STATE_FILE: &str = "ovcp-state.json";
/// The paired screens and their tokens, readable by the server's user only.
pub const SCREENS_FILE: &str = "ovcp-screens.json";
/// The streaming tracks learned (#42).
pub const TRACKS_FILE: &str = "ovcp-streaming-tracks.json";
/// The files' Spotify tracks, confirmed here (#176).
pub const MATCHES_FILE: &str = "ovcp-spotify-matches.json";
/// The venues' lists of songs (#178).
pub const VENUES_FILE: &str = "ovcp-venues.json";
const SESSION_EXT: &str = ".ovcp.json";

/// The files of DATA from before the protocol's new name (#307), `rcp-*` and `sessions/*.rcp.json` with their backups, get
/// their new names once; one that is there under the new name already is left. What was done, to be told.
fn move_rcp_files(data: &Path) -> Vec<String> {
    let mut said = Vec::new();
    let mut moved = 0;
    for (dir, own) in [(data.to_path_buf(), true), (data.join("sessions"), false)] {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let new = match name.strip_prefix("rcp-") {
                Some(rest) if own => format!("ovcp-{rest}"),
                _ if !own && (name.ends_with(".rcp.json") || name.ends_with(".rcp.json.bak")) => {
                    let at = name.rfind(".rcp.json").unwrap_or(0);
                    format!("{}{SESSION_EXT}{}", &name[..at], &name[at + ".rcp.json".len()..])
                }
                _ => continue,
            };
            let to = dir.join(new);
            if to.exists() {
                continue;
            }
            match std::fs::rename(e.path(), &to) {
                Ok(()) => moved += 1,
                Err(err) => said.push(format!("could not move {} to {}: {err}", e.path().display(), to.display())),
            }
        }
    }
    if moved > 0 {
        said.push(format!("{moved} files in {} have their new names (rcp is ovcp now)", data.display()));
    }
    said
}

impl DiskStore {
    /// Open DATA (made if missing) and read the saved state.
    pub fn open(data: &Path) -> std::io::Result<(DiskStore, Loaded<State>)> {
        let sessions = data.join("sessions");
        std::fs::create_dir_all(&sessions)?;
        for m in move_rcp_files(data) {
            eprintln!("{m}");
        }
        let path = data.join(STATE_FILE);
        let loaded = ovdj_store::load::<State>(&path);
        let warnings: Arc<Mutex<Vec<String>>> = Arc::default();
        let w = warnings.clone();
        let saver = Saver::new(path, move |e| {
            eprintln!("{e}");
            w.lock().unwrap_or_else(|p| p.into_inner()).push(e);
        });
        let w = warnings.clone();
        let plays = LogFile::open(data, move |e| w.lock().unwrap_or_else(|p| p.into_inner()).push(e));
        Ok((DiskStore { data: data.to_path_buf(), sessions, saver, plays, warnings }, loaded))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.sessions.join(format!("{}{SESSION_EXT}", slug(name)))
    }
}

fn secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Store for DiskStore {
    fn put_state(&mut self, json: String) {
        self.saver.save(json);
    }

    fn flush(&mut self) {
        self.saver.flush();
        self.plays.flush();
    }

    fn play_log(&self) -> LogFile {
        self.plays.clone()
    }

    fn list(&mut self) -> Vec<SessionFile> {
        let mut out: Vec<SessionFile> = std::fs::read_dir(&self.sessions)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(SESSION_EXT))
            .filter_map(|e| {
                let text = std::fs::read_to_string(e.path()).ok()?;
                serde_json::from_str(&text).map_err(|err| eprintln!("skipping {}: {err}", e.path().display())).ok()
            })
            .collect();
        out.sort_by(|a, b| b.saved.cmp(&a.saved).then_with(|| a.name.cmp(&b.name)));
        out
    }

    fn exists(&mut self, name: &str) -> bool {
        let p = self.path(name);
        p.exists() || ovdj_store::backup_of(&p).exists()
    }

    fn read(&mut self, name: &str) -> Loaded<SessionFile> {
        ovdj_store::load(&self.path(name))
    }

    fn write(&mut self, mut file: SessionFile) -> Result<(), String> {
        file.saved = secs();
        let path = self.path(&file.name);
        let json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
        ovdj_store::write_atomic(&path, json.as_bytes(), true).map_err(|e| format!("cannot save {}: {e}", path.display()))
    }

    fn delete(&mut self, name: &str) -> Result<bool, String> {
        let p = self.path(name);
        let mut found = false;
        for f in [ovdj_store::backup_of(&p), p] {
            match std::fs::remove_file(&f) {
                Ok(()) => found = true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot delete {}: {e}", f.display())),
            }
        }
        Ok(found)
    }

    fn take_warning(&mut self) -> Option<String> {
        self.warnings.lock().unwrap_or_else(|p| p.into_inner()).pop()
    }

    fn screens(&mut self) -> Result<Option<String>, String> {
        match ovdj_store::load::<serde_json::Value>(&self.data.join(SCREENS_FILE)) {
            Loaded::Missing => Ok(None),
            Loaded::Ok(v) | Loaded::Recovered(v, _) => Ok(Some(v.to_string())),
            Loaded::Broken(why) => Err(why),
        }
    }

    fn put_screens(&mut self, json: String) -> Result<(), String> {
        let path = self.data.join(SCREENS_FILE);
        ovdj_store::write_private(&path, json.as_bytes()).map_err(|e| format!("cannot save {}: {e}", path.display()))
    }

    fn tracks(&mut self) -> Result<Option<String>, String> {
        match ovdj_store::load::<serde_json::Value>(&self.data.join(TRACKS_FILE)) {
            Loaded::Missing => Ok(None),
            Loaded::Ok(v) | Loaded::Recovered(v, _) => Ok(Some(v.to_string())),
            Loaded::Broken(why) => Err(why),
        }
    }

    fn put_tracks(&mut self, json: String) -> Result<(), String> {
        let path = self.data.join(TRACKS_FILE);
        ovdj_store::write_atomic(&path, json.as_bytes(), true).map_err(|e| format!("cannot save {}: {e}", path.display()))
    }

    fn venues(&mut self) -> Result<Option<String>, String> {
        match ovdj_store::load::<serde_json::Value>(&self.data.join(VENUES_FILE)) {
            Loaded::Missing => Ok(None),
            Loaded::Ok(v) | Loaded::Recovered(v, _) => Ok(Some(v.to_string())),
            Loaded::Broken(why) => Err(why),
        }
    }

    fn put_venues(&mut self, json: String) -> Result<(), String> {
        let path = self.data.join(VENUES_FILE);
        ovdj_store::write_atomic(&path, json.as_bytes(), true).map_err(|e| format!("cannot save {}: {e}", path.display()))
    }

    fn matches(&mut self) -> Result<Option<String>, String> {
        match ovdj_store::load::<serde_json::Value>(&self.data.join(MATCHES_FILE)) {
            Loaded::Missing => Ok(None),
            Loaded::Ok(v) | Loaded::Recovered(v, _) => Ok(Some(v.to_string())),
            Loaded::Broken(why) => Err(why),
        }
    }

    fn put_matches(&mut self, json: String) -> Result<(), String> {
        let path = self.data.join(MATCHES_FILE);
        ovdj_store::write_atomic(&path, json.as_bytes(), true).map_err(|e| format!("cannot save {}: {e}", path.display()))
    }
}

/// A store in memory, shared by its clones (so a test can restart the hub on the same "disk").
#[derive(Clone, Default)]
pub struct MemStore(Arc<Mutex<Mem>>);

#[derive(Default)]
struct Mem {
    state: Option<String>,
    screens: Option<String>,
    tracks: Option<String>,
    matches: Option<String>,
    venues: Option<String>,
    sessions: BTreeMap<String, SessionFile>,
    plays: LogFile,
    clock: u64,
}

impl MemStore {
    /// The state last put, as JSON.
    pub fn state(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).state.clone()
    }
    fn mem(&self) -> std::sync::MutexGuard<'_, Mem> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Store for MemStore {
    fn put_state(&mut self, json: String) {
        self.mem().state = Some(json);
    }
    fn play_log(&self) -> LogFile {
        self.mem().plays.clone()
    }
    fn screens(&mut self) -> Result<Option<String>, String> {
        Ok(self.mem().screens.clone())
    }
    fn put_screens(&mut self, json: String) -> Result<(), String> {
        self.mem().screens = Some(json);
        Ok(())
    }
    fn tracks(&mut self) -> Result<Option<String>, String> {
        Ok(self.mem().tracks.clone())
    }
    fn put_tracks(&mut self, json: String) -> Result<(), String> {
        self.mem().tracks = Some(json);
        Ok(())
    }
    fn venues(&mut self) -> Result<Option<String>, String> {
        Ok(self.mem().venues.clone())
    }
    fn put_venues(&mut self, json: String) -> Result<(), String> {
        self.mem().venues = Some(json);
        Ok(())
    }
    fn matches(&mut self) -> Result<Option<String>, String> {
        Ok(self.mem().matches.clone())
    }
    fn put_matches(&mut self, json: String) -> Result<(), String> {
        self.mem().matches = Some(json);
        Ok(())
    }
    fn list(&mut self) -> Vec<SessionFile> {
        let mut v: Vec<SessionFile> = self.mem().sessions.values().cloned().collect();
        v.sort_by(|a, b| b.saved.cmp(&a.saved).then_with(|| a.name.cmp(&b.name)));
        v
    }
    fn exists(&mut self, name: &str) -> bool {
        self.mem().sessions.contains_key(&slug(name))
    }
    fn read(&mut self, name: &str) -> Loaded<SessionFile> {
        match self.mem().sessions.get(&slug(name)) {
            Some(f) => Loaded::Ok(f.clone()),
            None => Loaded::Missing,
        }
    }
    fn write(&mut self, mut file: SessionFile) -> Result<(), String> {
        let mut m = self.mem();
        m.clock += 1;
        file.saved = m.clock;
        m.sessions.insert(slug(&file.name), file);
        Ok(())
    }
    fn delete(&mut self, name: &str) -> Result<bool, String> {
        Ok(self.mem().sessions.remove(&slug(name)).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ClipInfo;
    use crate::line::{Command, LaneOp};

    fn at(layer: u32) -> Addr {
        Addr { channel: 1, layer: Some(layer) }
    }

    fn core() -> Core {
        let mut c = crate::script::standard();
        for (n, len) in [("goals/a", 100_000), ("goals/b", 90_000), ("pause/p", 200_000)] {
            c.media.insert(n.into(), ClipInfo { length: len, title: None, artist: None, art: None, ..Default::default() });
        }
        c
    }

    /// Requirements: RP-32, RP-33.
    #[test]
    fn a_show_goes_round_and_what_played_comes_back_cued() {
        let mut c = core();
        let load = |layer, clip: &str, seek| Command::LoadBg {
            addr: at(layer),
            clip: clip.into(),
            seek,
            mix: None,
            at: None,
            replace: false,
            piece: Default::default(),
        };
        c.apply(&load(60, "goals/a", Some(24_000)), 0).unwrap();
        c.apply(&load(60, "goals/b", None), 0).unwrap();
        c.apply(
            &Command::Play {
                addr: at(20),
                clip: Some("pause/p".into()),
                seek: Some(5_000),
                mix: None,
                preview: false,
                once: false,
                shape: None,
                transition: None,
            },
            0,
        )
        .unwrap();
        c.apply(&load(20, "goals/b", None), 0).unwrap();
        c.apply(
            &Command::Lane(LaneOp::Set {
                addr: at(60),
                name: None,
                resume: None,
                auto: Some(true),
                mix: Some(0),
                looping: None,
                look: Default::default(),
            }),
            0,
        )
        .unwrap();
        c.apply(
            &Command::Lane(LaneOp::Set {
                addr: at(20),
                name: None,
                resume: None,
                auto: Some(false),
                mix: None,
                looping: Some(false),
                look: Default::default(),
            }),
            0,
        )
        .unwrap();
        c.apply(
            &Command::Lane(LaneOp::Set {
                addr: at(60),
                name: None,
                resume: None,
                auto: None,
                mix: None,
                looping: Some(true),
                look: Default::default(),
            }),
            0,
        )
        .unwrap();
        c.apply(&Command::Mixer { addr: at(60), prop: MixerProp::Volume, level: Some(0.7), ms: 0 }, 0).unwrap();
        c.apply(&Command::Curve { channel: 1, curve: Some(Curve::Log) }, 0).unwrap();
        c.apply(&Command::Loudness { channel: 1, target: Some(Some(-16.0)) }, 0).unwrap();
        let m = SavedMatch { game: None, score: (2, 1), period: 3, clock: Some("05:00".into()), ..SavedMatch::default() };
        let st = State {
            version: VERSION,
            session: Some("Final".into()),
            base: String::new(),
            mixer: mixer(&c),
            master: Some(0.5),
            pfl: Some(SavedPfl { blend: 0.4, mastervolume: 0.5 }),
            adapters: Some(SavedAdapters { gametime: None, matchdata: Some(DataAdapter::Ovr) }),
            going: Some((5, 6)),
            formats: vec![Format { name: "U12".into(), periods: 2, ..Format::default() }],
            ovr: None,
            points: BTreeMap::new(),
            gains: BTreeMap::new(),
            sponsors: BTreeMap::new(),
            levels: BTreeMap::new(),
            check: BTreeSet::new(),
            uncovered: BTreeSet::new(),
            renamed: BTreeMap::new(),
            show: show(&c, &m),
        };
        let json = serde_json::to_string(&st).unwrap();
        let back: State = serde_json::from_str(&json).unwrap();
        assert_eq!(back, st);

        let mut fresh = core();
        let audio = apply_mixer(&mut fresh, &back.mixer);
        assert!(audio.contains(&Audio::Curve { channel: 1, curve: Curve::Log }));
        let audio_mixer = audio;
        let audio = apply_show(&mut fresh, &back.show);
        assert!(audio.contains(&Audio::Level { target: at(60), prop: MixerProp::Volume, level: 0.7, ms: 0 }));
        assert!(fresh.running(1_000).is_empty(), "nothing plays");
        let pause = &fresh.channels[&1].lanes[&20];
        assert_eq!(
            pause.bg,
            Some(Cue { clip: "pause/p".into(), seek: 5_000, mix: None, piece: Default::default(), place: None }),
            "what played is cued at its start point"
        );
        assert_eq!(pause.waiting[0].clip, "goals/b", "what was cued goes first among the waiting");
        assert!(!pause.auto, "AUTO OFF is kept");
        assert_eq!(pause.mix, crate::core::AUTO_MIX, "and its MIX");
        assert!(!pause.looping, "LOOP OFF is kept");
        assert!(fresh.channels[&1].lanes[&60].looping, "LOOP ON is kept");
        assert!(fresh.channels[&1].lanes[&10].looping, "Intermission keeps its default LOOP");
        let goal = &fresh.channels[&1].lanes[&60];
        assert_eq!(goal.bg.as_ref().unwrap().seek, 24_000);
        assert_eq!(goal.waiting[0].clip, "goals/b");
        assert!(goal.auto && goal.mix == 0, "AUTO ON MIX 0 is kept");
        assert_eq!(goal.starts["goals/a"], 24_000);
        assert_eq!(fresh.channels[&1].curve, Curve::Log);
        assert_eq!(fresh.channels[&1].loudness, Some(-16.0));
        assert!(audio_mixer.contains(&Audio::Loudness { channel: 1, target: Some(-16.0) }));
        assert_eq!(show(&fresh, &m), back.show, "the same show again");
    }

    /// Requirements: RP-34.
    #[test]
    fn an_old_file_with_a_queue_loads_and_its_queue_waits() {
        // A state from before the lane model: `queue`, no AUTO; one lane with a queue and nothing cued.
        let old = r#"{"version":1,"show":{"lanes":{"1":{
            "20":{"name":"Break music","resume":true,"cued":{"clip":"pause/p"},"queue":[{"clip":"goals/a","seek":0},{"clip":"goals/b"}],"played":[]},
            "35":{"name":"Big save","cued":null,"queue":[{"clip":"goals/b"},{"clip":"goals/a"}]},
            "60":{"name":"Home goal","queue":[]}}}}}"#;
        let st: State = serde_json::from_str(old).unwrap();
        let mut c = core();
        apply_show(&mut c, &st.show);
        let pause = &c.channels[&1].lanes[&20];
        assert_eq!(pause.bg.as_ref().unwrap().clip, "pause/p");
        assert_eq!(pause.waiting.iter().map(|q| q.clip.as_str()).collect::<Vec<_>>(), ["goals/a", "goals/b"], "the queue waits");
        assert!(pause.auto && pause.mix == crate::core::AUTO_MIX, "Break music gets its default AUTO");
        let save = &c.channels[&1].lanes[&35];
        assert_eq!(save.bg.as_ref().unwrap().clip, "goals/b", "the first is the cue");
        assert_eq!(save.waiting.len(), 1);
        assert!(!save.auto && save.mix == 0, "a lane of its own is OFF");
        assert!(!c.channels[&1].lanes[&60].auto);
        assert!(pause.looping, "Break music gets its default LOOP");
        assert!(!save.looping && !c.channels[&1].lanes[&60].looping, "the others are LOOP OFF");
        // Saved again, it says `waiting` and AUTO.
        let json = serde_json::to_value(show(&c, &SavedMatch::default())).unwrap();
        assert_eq!(json["lanes"]["1"]["20"]["waiting"][0]["clip"], "goals/a");
        assert_eq!(json["lanes"]["1"]["20"]["auto"], true);
        assert_eq!(json["lanes"]["1"]["20"]["loop"], true);
        assert_eq!(json["lanes"]["1"]["35"]["loop"], false);
        assert!(json["lanes"]["1"]["20"].get("queue").is_none());
    }

    /// Requirements: RP-37.
    /// Requirements: RP-33, RP-34.
    #[test]
    fn a_saved_state_brings_its_lanes_into_a_venue_with_none_and_a_channel_it_lacks_is_named() {
        // A state from before #47, with the lanes that were built in then; the venue now has channel 1 only.
        let old = r#"{"version":1,"show":{"lanes":{
            "1":{"10":{"name":"Intermission","resume":true},"60":{"name":"Home goal","cued":{"clip":"goals/a"}}},
            "2":{"10":{"name":"Crowd SFX"}}}}}"#;
        let st: State = serde_json::from_str(old).unwrap();
        let mut c = Core::with_channels([1]);
        assert_eq!(channels_missing(&c, &st.show), [2]);
        apply_show(&mut c, &st.show);
        assert_eq!(c.channels[&1].lanes.keys().copied().collect::<Vec<_>>(), [10, 60], "the saved lanes win");
        assert!(c.channels[&1].lanes[&10].auto && c.channels[&1].lanes[&10].looping, "as the built-in Intermission was");
        assert_eq!(c.channels[&1].lanes[&60].bg.as_ref().unwrap().clip, "goals/a");
        assert!(!c.channels.contains_key(&2), "no channel 2 in this venue");
        assert!(channels_missing(&Core::with_channels([1, 2]), &st.show).is_empty());
    }

    #[test]
    fn a_fingerprint_follows_the_show() {
        let c = core();
        let m = SavedMatch::default();
        let a = fingerprint(&show(&c, &m));
        assert_eq!(a, fingerprint(&show(&c, &m)));
        assert_ne!(a, fingerprint(&show(&c, &SavedMatch { score: (1, 0), ..m })));
    }

    /// Requirements: RP-36.
    #[test]
    fn names_and_slugs() {
        assert_eq!(slug("  Final, game 3! "), "final-game-3");
        assert_eq!(check_name(" Final "), Some("Final".into()));
        assert_eq!(check_name("--"), None);
        assert_eq!(check_name(&"x".repeat(61)), None);
    }

    /// Requirements: RP-35, RP-36.
    #[test]
    fn the_disk_store_keeps_sessions_and_a_damaged_one_comes_from_its_backup() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("ovdj-state-{}-{n}", std::process::id()));
        let (mut s, loaded) = DiskStore::open(&d).unwrap();
        assert!(matches!(loaded, Loaded::Missing));
        let file = |score| SessionFile {
            version: VERSION,
            name: "Final 3".into(),
            saved: 0,
            show: Show { lanes: BTreeMap::new(), match_: SavedMatch { score, ..Default::default() }, ..Default::default() },
            teams: None,
        };
        s.write(file((1, 0))).unwrap();
        s.write(file((2, 0))).unwrap();
        assert!(s.exists("final 3"));
        assert_eq!(s.list().len(), 1);
        std::fs::write(d.join("sessions/final-3.ovcp.json"), "{").unwrap();
        match s.read("Final 3") {
            Loaded::Recovered(f, why) => {
                assert_eq!(f.show.match_.score, (1, 0));
                assert!(why.contains("damaged"), "{why}");
            }
            other => panic!("{other:?}"),
        }
        assert!(s.delete("Final 3").unwrap());
        assert!(!s.delete("Final 3").unwrap());
        assert!(!s.exists("Final 3"));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Requirements: RP-154.
    #[test]
    fn the_files_from_before_ovcp_are_taken_over_once() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("ovdj-names-{}-{n}", std::process::id()));
        std::fs::create_dir_all(d.join("sessions")).unwrap();
        let old = ["rcp-state.json", "rcp-state.json.bak", "rcp-play-log.txt", "rcp-play-log.head", "rcp-screens.json", "rcp-venues.json"];
        let sessions = ["sessions/my.rcp.json", "sessions/my.rcp.json.bak", "sessions/a.rcp.json.rcp.json"];
        for f in old.iter().chain(&sessions) {
            std::fs::write(d.join(f), *f).unwrap();
        }
        std::fs::write(d.join("media-index.json"), "other").unwrap();
        assert_eq!(move_rcp_files(&d).len(), 1);
        for f in old {
            assert_eq!(std::fs::read_to_string(d.join(f.replacen("rcp-", "ovcp-", 1))).unwrap(), f);
        }
        for f in ["sessions/my.ovcp.json", "sessions/my.ovcp.json.bak", "sessions/a.rcp.json.ovcp.json", "media-index.json"] {
            assert!(d.join(f).exists(), "{f}");
        }
        // once: never over the new ones
        std::fs::write(d.join("rcp-state.json"), "older").unwrap();
        assert!(move_rcp_files(&d).is_empty());
        assert_eq!(std::fs::read_to_string(d.join("ovcp-state.json")).unwrap(), "rcp-state.json");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Requirements: RP-103.
    #[test]
    fn a_new_game_starts_the_plan_again() {
        let mut c = core();
        let mut say = |l: &str| {
            let Ok(cmd) = crate::line::parse(l).cmd else { panic!("{l}") };
            c.apply(&cmd, 0).unwrap_or_else(|e| panic!("{l}: {e}"));
        };
        for l in
            ["LOADBG 1-60 goals/a", "LOADBG 1-60 goals/b", "LOADBG 1-60 pause/p", "LANE SET 1-60 SHUFFLE ON", "CUE 1-60 3", "PLAY 1-60", "STOP 1-60"]
        {
            say(l);
        }
        let l = restart(&save_lane(&c.channels[&1].lanes[&60]));
        let clips: Vec<_> = l.cued.iter().chain(&l.waiting).map(|c| c.clip.as_str()).collect();
        assert_eq!(clips, ["goals/a", "goals/b", "pause/p"], "every song, in the order of the plan");
        assert!(l.played.is_empty() && l.shuffle == Some(true));
        // a sound effect of an older file: its one sound, for every press (#264)
        let old = SavedLane { cued: None, waiting: Vec::new(), played: vec![l.cued.clone().unwrap()], looping: Some(false), pad: true, ..l };
        let new = restart(&old);
        assert_eq!((new.cued.map(|c| c.clip).as_deref(), new.looping, new.pad), (Some("goals/a"), Some(true), false));
    }
}
