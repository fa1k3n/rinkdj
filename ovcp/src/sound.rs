//! The sound edge: carries out the core's [`Audio`] instructions. One voice per lane; the lanes of a channel are
//! mixed and go to each of the channel's outputs (`[[channel]] outputs`, #58). Fades, pause and resume, duck, lane volume and master volume are levels; each moves in a
//! straight line, and the voice works out its gain for every sample ([`Gain`]): each level mapped to a gain through
//! the channel's [`Curve`], a fade's through its own [`Shape`], the gains multiplied. So a fade, a MIX crossfade or a duck is a smooth ramp with no
//! steps in it. A level set without a time still moves, over 5 ms, so it does not click.
//!
//! The timing comes from the audio: each voice counts the samples it played, and the playing lanes' positions go
//! back as [`Report::Position`] (with the file's real length) and a song whose sound ran out as [`Report::Ended`],
//! so the core ends songs on their real end. A Spotify voice counts from its first sound after a start or a
//! resume, so Spotify's start delay is not counted as played.
//!
//! The logic here has no device: [`Sound`] drives a [`Device`] and its [`Voice`]s, which are rodio in the server
//! (feature `sound`, [`crate::speakers::Speakers`]) and a fake in the tests. The time is milliseconds handed in, as in the core.
//!
//! Spotify tracks (`spotify:track:…`) are voices too ([`Device::open_spotify`]): their sound comes from Spotify's
//! one player, so only one can sound at a time. A Spotify voice that would start (or resume) while another still
//! sounds waits until that one's fade is over: the core's dip makes those fades short. The hot cue
//! ([`Audio::Cue`]) is loaded into the player, paused, whenever no Spotify voice sounds.
//!
//! A song that cannot play (no file, cannot be decoded) goes back as [`Report::Failed`], so the core ends the
//! lane `FAILED`. Each output's health goes back as [`Report::Output`]: `missing` (no device
//! yet), `lost` (gone while running), `ok`; a missing or lost device is tried again every 2 s. A channel's voices
//! play on while one of its outputs is `ok`, muted or not; when none is, they go, and the hub starts them again
//! where the clock says when one is back. Nothing here mutes, unmutes or moves an output by itself.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::audio::Audio;
use crate::grid::Meet;
use crate::line::{Addr, MixerProp};
use crate::line::{GAIN_MAX, GAIN_MIN};
use crate::spectrum;
use crate::words::{Anchors, Curve, Shape, anchored, is_spotify};

pub use crate::words::Hearing;

/// Clip names to files: the media scanner's index (`MediaIndex`), or [`Folder`] without it.
pub trait Locate: Send {
    fn path(&self, clip: &str) -> Option<PathBuf>;
    /// How loud the clip is; None: not measured.
    fn loudness(&self, _clip: &str) -> Option<Loudness> {
        None
    }
}

/// How loud a file is.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Loudness {
    /// The whole file's, LUFS.
    pub lufs: f64,
    /// Its highest true peak, dBTP.
    pub peak: f64,
}

impl Loudness {
    /// What silence is given: no loudness to match.
    pub const NONE: f64 = -70.0;
    /// A song raised to the target never peaks above this, dBTP.
    pub const CEILING: f64 = -1.0;

    /// The gain that brings the file to `target` LUFS. One that is louder is lowered all the way. A quieter one is raised
    /// only as far as its peaks have room: it stays quieter rather than distorted.
    pub fn gain(self, target: f64) -> f32 {
        if self.lufs <= Loudness::NONE {
            return 1.0;
        }
        let db = (target - self.lufs).min((Loudness::CEILING - self.peak).max(0.0));
        10f64.powf(db / 20.0) as f32
    }
}

/// The file types tried, in this order.
pub const EXTENSIONS: [&str; 6] = ["mp3", "flac", "ogg", "wav", "m4a", "opus"];

/// Clips in a folder: `clip` is the first of `DIR/clip.mp3`, `.flac`, … that exists.
pub struct Folder(pub PathBuf);

impl Locate for Folder {
    fn path(&self, clip: &str) -> Option<PathBuf> {
        // A clip name never leaves the folder.
        let rel = Path::new(clip);
        if clip.is_empty() || !rel.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
            return None;
        }
        EXTENSIONS.iter().map(|e| self.0.join(format!("{clip}.{e}"))).find(|p| p.is_file())
    }
}

/// One playing clip on the output.
pub trait Voice {
    /// Move the voice's levels: each from where the voice has it (the first time, from its `from`) to its `to` over
    /// its `ms`, sample by sample.
    fn levels(&mut self, l: &Levels);
    fn pause(&mut self);
    fn play(&mut self);
    fn stop(&mut self);
    /// Go on with another file by itself (#98): `next` is it and where in it, when this one is at `at` ms (None: at the end of
    /// its file), over the last `fade` ms in its shape; None calls it off. False: this voice cannot.
    fn follow(&mut self, _next: Option<(&Path, u64, f32)>, _at: Option<u64>, _fade: (u64, Shape)) -> Result<bool, String> {
        Ok(false)
    }
    /// It is in the headphones as well, before its fader (`MIXER ch-layer PFL`), or no longer.
    fn pfl(&mut self, _on: bool) {}
    /// The count of the frames it gave, and which of them has the song at `ms`; None when it cannot tell.
    fn place(&self, _ms: u64) -> Option<Place> {
        None
    }
    /// It went on with the other file since the last time this was asked.
    fn switched(&mut self) -> bool {
        false
    }
    /// What the voice played: where it is in the song, from the samples played.
    fn heard(&self) -> Heard;
}

/// Where a voice is, from the samples it played.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Heard {
    /// The position in the song, ms; none when the voice cannot tell.
    pub position: Option<u64>,
    /// The file's real length, ms, when the decoder knows it.
    pub length: Option<u64>,
    /// The song's sound has run out: all of it was played.
    pub ended: bool,
}

/// A moment of a playing song, to go by (#220): the frames its voice gave until now, the one meant, and how many there are a second.
#[derive(Clone)]
pub struct Place {
    pub given: Arc<AtomicU64>,
    pub at: u64,
    pub rate: u32,
}

/// The sound output: opens clips as voices and says how the device is.
pub trait Device {
    /// A voice for the file, from `from` ms, its sound times `gain`, silent until its first levels. `Ok(None)`: the file is good but there is no output now.
    /// The error is words for the operator.
    fn open(&mut self, channel: u32, path: &Path, from: u64, gain: f32) -> Result<Option<Box<dyn Voice>>, String>;
    /// As [`Device::open`], for a song that comes in on another's beat, played as `meet` says from the moment `place` on; at the
    /// latest after `wait` ms and a little. A device that cannot plays it from there at once.
    fn open_on_beat(
        &mut self,
        channel: u32,
        path: &Path,
        meet: &Meet,
        gain: f32,
        _place: Option<Place>,
        _wait: u64,
    ) -> Result<Option<Box<dyn Voice>>, String> {
        self.open(channel, path, meet.from, gain)
    }
    /// Called every few ms: the outputs whose health changed, as (channel, output from 1, health). A channel's
    /// voices are gone once none of its outputs is `ok`.
    fn check(&mut self, now: u64) -> Vec<(u32, usize, Health)>;
    /// The outputs whose sound had gaps since the last call (#279), as (channel, output from 1, how many).
    fn dropouts(&mut self) -> Vec<(u32, usize, u32)> {
        Vec::new()
    }
    /// Silence on output `output` of the channel, or sound again (`MIXER ch OUTPUT n MUTE`).
    fn mute(&mut self, _channel: u32, _output: usize, _muted: bool) {}
    /// A test tone on the channel's unmuted outputs, or on one output (`MIXER ch TEST`).
    fn test(&mut self, _channel: u32, _output: Option<usize>) {}
    /// A soft chime on the channel's outputs (#414): the headphones'.
    fn chime(&mut self, _channel: u32) {}
    /// The two sides of the headphones' mix (#215): what is listened to, and what the arena hears, each 0 to 1 and more.
    fn blend(&mut self, _channel: u32, _own: f32, _arena: f32) {}
    /// The speaker's voice on the channel's outputs (#158), at this level; None: no more.
    fn talk(&mut self, _channel: u32, _level: Option<f32>) {}
    /// Each channel's levels by band, for the screens to draw, and how loud it is; called every [`spectrum::EVERY`] ms.
    fn hear(&mut self) -> Vec<(u32, Hearing)> {
        Vec::new()
    }
    /// A voice for a Spotify track from `from` ms, silent until its first levels: it takes Spotify's one player. A voice that lost the
    /// player to another, then is told to play, loads its track again where it was.
    fn open_spotify(&mut self, _channel: u32, _uri: &str, _from: u64) -> Result<Option<Box<dyn Voice>>, String> {
        Err("could not be played: this server plays no Spotify".into())
    }
    /// Hold a Spotify track paused at `from` in the player, so that opening it starts it in ms.
    fn cue_spotify(&mut self, _uri: &str, _from: u64) {}
    /// Let the player play a track that nobody hears yet (#418); opening it then goes on with it. A track that sounds in a voice is
    /// heard until the player goes over. The error is words for the operator.
    fn ready_spotify(&mut self, _channel: u32, _uri: &str, _from: u64) -> Result<(), String> {
        Err("could not be played: this server plays no Spotify".into())
    }
    /// That track sounds in the player. `over`: another one of Spotify is heard, so the sound alone says nothing.
    fn spotify_sounds(&mut self, _over: bool) -> bool {
        false
    }
    /// It is not wanted after all.
    fn drop_spotify(&mut self) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Ok,
    /// No output device was found; tried again every 2 s.
    Missing,
    /// The device went away while running; tried again every 2 s.
    Lost,
    /// Nobody is there to hear it now: the desks' output (#90) while none listens.
    Off,
}

impl Output {
    pub fn as_str(self) -> &'static str {
        match self {
            Output::Ok => "ok",
            Output::Missing => "missing",
            Output::Lost => "lost",
            Output::Off => "off",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Health {
    pub output: Output,
    pub error: Option<ovdj_names::Message>,
    /// The device's description for people (`Scarlett 2i2 USB`), once found.
    pub name: Option<String>,
}

/// An output device the sound server has: its id (stable over reboots and re-plugging: what to put in
/// `default.toml`) and its description for people.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: String,
    pub description: String,
}

/// An output's name in `default.toml` to the device id to open: `default`, a device's id, or its description
/// (case is ignored). A name that is no device now is taken as an id when it looks like one (`alsa_output.…`,
/// `bluez_output.…`: a device that is not plugged in yet is `missing`), else it is an error that lists the outputs
/// found.
pub fn resolve(name: &str, found: &[Found]) -> Result<String, String> {
    if name == "default" || found.iter().any(|f| f.id == name) {
        return Ok(name.into());
    }
    if let Some(f) = found.iter().find(|f| f.description.eq_ignore_ascii_case(name.trim())) {
        return Ok(f.id.clone());
    }
    if !name.contains(char::is_whitespace) && (name.contains('.') || name.contains('_')) {
        return Ok(name.into());
    }
    let list: Vec<String> = found.iter().map(|f| format!("  {}  ({})", f.id, f.description)).collect();
    Err(format!(
        "no sound output is called {name:?}. The outputs found (put the first word, the id, in default.toml; \"default\" is the system's):\n{}",
        if list.is_empty() { "  none".into() } else { list.join("\n") }
    ))
}

/// What goes back to the hub. `take` counts the lane's `Audio::Start`s, as the hub does, so a report about a song
/// that has been replaced since is known for what it is.
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    /// The song in this lane cannot play; the core ends it `FAILED`.
    Failed { lane: Addr, take: u64, error: String },
    /// The Spotify song asked for with [`Audio::Ready`] sounds: it can be started.
    Sounds { lane: Addr, clip: String },
    /// It cannot be played.
    NoSound { lane: Addr, clip: String, error: String },
    /// Output `output` (from 1) of the channel changed.
    Output { channel: u32, output: usize, health: Health },
    /// Its samples came too late, so many times since the last report.
    Dropouts { channel: u32, output: usize, n: u32 },
    /// Where the lane's playing song is (every [`REPORT`] ms), and the file's real length when known.
    Position { lane: Addr, take: u64, ms: u64, length: Option<u64> },
    /// The lane's song played to its end.
    Ended { lane: Addr, take: u64 },
    /// The song told ahead ([`Audio::Next`]) started, at its exact moment: the lane plays it now.
    Switched { lane: Addr, take: u64 },
    /// The song told ahead cannot start by itself.
    NoNext { lane: Addr, take: u64 },
    /// What the channel sounds like now: the level of each band. Once with zeros when it goes silent.
    Spectrum { channel: u32, hearing: Hearing },
}

/// How often the playing lanes' positions go back, in ms.
pub const REPORT: u64 = 250;

/// A voice is paused or stopped this long after its fade is over, by the clock here: the voice's own ramp starts
/// when the output next asks it for sound, a little later.
pub const GRACE: u64 = 50;

/// A level that changes "at once" moves over this many ms, so it does not click.
pub const DECLICK_MS: u64 = 5;

/// One level's move: from `from` (where it is now) to `to` over `ms`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Move {
    pub from: f32,
    pub to: f32,
    pub ms: u64,
}

impl Move {
    pub fn at(level: f32) -> Move {
        Move { from: level, to: level, ms: 0 }
    }
}

/// What makes a voice's gain: its fade through its [`Shape`], three levels through the channel's curve, and the song's
/// own level (`GAIN`, #92) as it is, a gain; the gains multiplied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    pub curve: Curve,
    pub shape: Shape,
    /// The voice's own fade (in, out, pause, resume): 0 to 1.
    pub fade: Move,
    /// The lane's volume.
    pub volume: Move,
    pub duck: Move,
    pub master: Move,
    /// The song's own level, a gain (1: 0 dB).
    pub song: Move,
    /// A fade in that a song's own fade out has begun in (#380), in its own shape; 1 without.
    pub rise: (Move, Shape),
    /// That is now: `fade` until this moment is the rise from here, and `fade` begins at 1.
    pub turned: bool,
}

impl Levels {
    fn moves(&self) -> [Move; 6] {
        [self.fade, self.volume, self.duck, self.master, self.song, self.rise.0]
    }
}

/// One level as it moves, a step per frame.
#[derive(Clone, Copy, Debug, Default)]
struct Slide {
    level: f64,
    step: f64,
    to: f64,
    left: u64,
}

/// A voice's gain, frame by frame (a frame is one sample of each channel): each level moves evenly towards its
/// target a step per frame, and the gain is worked out again from the levels at every frame while one moves. So a
/// ramp has no steps but the frames' own. Silent until [`Gain::set`].
#[derive(Clone, Debug, Default)]
pub struct Gain {
    slides: [Slide; 6],
    curve: Curve,
    /// Of the fade, and of the rise.
    shape: Shape,
    rise: Shape,
    gain: f32,
    /// Before the fader: the song's own level alone, 1 a frame while it sounds; and what it moves in a frame, 1 over the
    /// declick's frames.
    open: f32,
    step: f32,
    moving: bool,
    set: bool,
}

impl Gain {
    /// New targets: each level moves from where it is to its `to` over its `ms` (the first time from its `from`), at
    /// `rate` frames a second. A level that changes moves over [`DECLICK_MS`] at least.
    pub fn set(&mut self, l: &Levels, rate: u32) {
        let first = !self.set;
        if l.turned && !first {
            self.slides[5] = self.slides[0];
            self.slides[0].level = 1.0;
            self.shape = l.shape;
        }
        self.rise = l.rise.1;
        // A fade that changes its shape on the way goes on from the same gain.
        if self.shape != l.shape {
            self.slides[0].level = l.shape.level(self.shape.gain(self.slides[0].level));
            self.shape = l.shape;
        }
        for (s, m) in self.slides.iter_mut().zip(l.moves()) {
            if first {
                s.level = m.from as f64;
            }
            s.to = m.to as f64;
            let mut n = m.ms * rate as u64 / 1000;
            if s.to != s.level {
                n = n.max(DECLICK_MS * rate as u64 / 1000).max(1);
            }
            s.left = n;
            s.step = if n == 0 { 0.0 } else { (s.to - s.level) / n as f64 };
            if n == 0 {
                s.level = s.to;
            }
        }
        self.curve = l.curve;
        self.set = true;
        self.step = 1.0 / (DECLICK_MS as f32 * rate as f32 / 1000.0).max(1.0);
        self.update();
    }

    /// The gain before the fader for the frame that [`Gain::frame`] gives next: what the headphones hear with PFL. It is the
    /// song's own level, whatever the fades do, but for the last moment before the voice pauses or stops, and its first.
    pub fn before(&mut self) -> f32 {
        let fade = &self.slides[0];
        let ends = fade.to == 0.0 && fade.left as f32 * self.step <= 1.0;
        self.open = (self.open + if ends || !self.set { -self.step } else { self.step }).clamp(0.0, 1.0);
        self.open * self.slides[4].level.max(0.0) as f32
    }

    /// The gain for this frame; the levels move on one step.
    pub fn frame(&mut self) -> f32 {
        let g = self.gain;
        if self.moving {
            for s in &mut self.slides {
                if s.left > 0 {
                    s.left -= 1;
                    s.level = if s.left == 0 { s.to } else { s.level + s.step };
                }
            }
            self.update();
        }
        g
    }

    fn update(&mut self) {
        let c = self.curve;
        let [fade, rest @ .., song, rise] = &self.slides; // the order of `Levels::moves`
        self.gain = if self.set {
            (self.shape.gain(fade.level) * self.rise.gain(rise.level) * rest.iter().map(|s| c.gain(s.level)).product::<f64>() * song.level.max(0.0))
                as f32
        } else {
            0.0
        };
        self.moving = self.slides.iter().any(|s| s.left > 0);
    }
}

/// A level moving in a straight line from `from` to `to` over `ms`, from `t0`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ramp {
    from: f32,
    to: f32,
    t0: u64,
    ms: u64,
}

impl Ramp {
    fn at(level: f32) -> Ramp {
        Ramp { from: level, to: level, t0: 0, ms: 0 }
    }
    fn value(&self, now: u64) -> f32 {
        let t = now.saturating_sub(self.t0);
        if t >= self.ms { self.to } else { self.from + (self.to - self.from) * t as f32 / self.ms as f32 }
    }
    fn go(&mut self, to: f32, ms: u64, now: u64) {
        *self = Ramp { from: self.value(now), to, t0: now, ms };
    }
    /// Over, with [`GRACE`] after a fade that takes time.
    fn over(&self, now: u64) -> bool {
        now.saturating_sub(self.t0) >= self.ms + if self.ms > 0 { GRACE } else { 0 }
    }
    fn mv(&self, now: u64) -> Move {
        Move { from: self.value(now), to: self.to, ms: (self.t0 + self.ms).saturating_sub(now) }
    }
    /// Where it is going and when it gets there: what a voice was told.
    fn plan(&self) -> (f32, u64) {
        (self.to, self.t0 + self.ms)
    }
}

/// What a voice was last told of its levels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan(Curve, Shape, [(f32, u64); 6]);

/// What a voice does when its fade is over.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Then {
    Play,
    Pause,
    Stop,
}

/// A fade that begins later: where two songs meet.
#[derive(Clone, Copy)]
struct Later {
    at: u64,
    to: f32,
    ms: u64,
    /// The lane that comes in there.
    into: Addr,
}

struct Playing {
    voice: Box<dyn Voice>,
    fade: Ramp,
    /// Of the fade: SMOOTH or LINEAR; a CUT is no fade in, and out it is smooth.
    shape: Shape,
    /// The fade in that its own fade out began in, and its shape; the voice is told that once.
    rise: (Ramp, Shape),
    turned: bool,
    later: Option<Later>,
    then: Then,
    paused: bool,
    spotify: bool,
    /// A paused Spotify voice told to resume while another still sounds: when, and its fade in.
    wait: Option<(u64, u64)>,
    /// The levels it was told last.
    plan: Option<Plan>,
    /// It was told that it is in the headphones.
    pfl: bool,
    /// Its end went back to the hub.
    told_end: bool,
    /// The song, and the one it goes on with by itself ([`Audio::Next`]).
    clip: String,
    next: Option<String>,
    /// The song's own level, a gain.
    song: Ramp,
    /// When it is told next where its level goes, between its points (#133).
    next_level: u64,
}

impl Playing {
    fn new(voice: Box<dyn Voice>, fade: Ramp, then: Then, paused: bool, spotify: bool, clip: &str, song: f32) -> Playing {
        Playing {
            voice,
            fade,
            shape: Shape::Smooth,
            rise: (Ramp::at(1.0), Shape::Smooth),
            turned: false,
            later: None,
            then,
            paused,
            spotify,
            wait: None,
            plan: None,
            pfl: false,
            told_end: false,
            clip: clip.into(),
            next: None,
            song: Ramp::at(song),
            next_level: 0,
        }
    }
}

impl Playing {
    /// Fade to `to` over `ms` from now, in this shape, from the gain it has.
    fn fade_to(&mut self, to: f32, ms: u64, now: u64, shape: Shape) {
        let shape = if shape == Shape::Linear { shape } else { Shape::Smooth };
        self.fade.go(to, ms, now);
        if self.shape != shape {
            self.fade.from = shape.level(self.shape.gain(self.fade.from as f64)) as f32;
            self.shape = shape;
        }
    }
    /// The song's own fade out, over `ms` from now. A fade in goes on in it.
    fn fade_out(&mut self, ms: u64, now: u64, shape: Shape) {
        if self.fade.to == 1.0 && !self.fade.over(now) && self.rise.0.over(now) {
            self.rise = (self.fade, self.shape);
            self.fade = Ramp::at(1.0);
            self.turned = true;
        }
        self.fade_to(0.0, ms, now, shape);
    }
    /// A Spotify voice that has the player's sound now, or until its fade out is over.
    fn sounds_spotify(&self) -> bool {
        self.spotify && !self.paused && self.wait.is_none()
    }
}

/// A Spotify track waiting to start until the one that sounds has faded out.
struct Held {
    clip: String,
    from: u64,
    fade_in: u64,
    until: u64,
    paused: bool,
}

#[derive(Default)]
struct LaneSound {
    volume: Option<Ramp>,
    now: Option<Playing>,
    /// Voices fading out to stop, while a new song may already start in the lane.
    leaving: Vec<Playing>,
    held: Option<Held>,
    /// In the headphones as well, before the fader.
    pfl: bool,
    /// The `Audio::Start`s this lane was told: the song in `now` is the `take`-th.
    take: u64,
}

/// A hot cue whose start point moves is loaded once it has stayed this long: each press of a nudge loaded the track
/// again, and Spotify refused the many requests, then to play it at all (#94).
const SETTLE: u64 = 400;

/// The Spotify song that a press waits for (#418).
struct Coming {
    lane: Addr,
    clip: String,
    /// Another one of Spotify is heard until the player goes over to this.
    over: bool,
    /// The core knows that it sounds.
    told: bool,
}

/// The hot Spotify cue, and whether it is in the player.
struct Hot {
    lane: Addr,
    clip: String,
    from: u64,
    loaded: bool,
    /// Not before this: its start point is being moved ([`SETTLE`]).
    after: u64,
}

struct ChannelSound {
    /// How loud its songs should be, LUFS; None: as they are.
    target: Option<f64>,
    duck: Ramp,
    master: Ramp,
    curve: Curve,
    /// The PFL bus: how much of the arena is in the headphones (`MIXER PFL BLEND`), and their level.
    blend: f32,
    loud: f32,
}

pub struct Sound<D: Device> {
    pub device: D,
    locate: Box<dyn Locate>,
    lanes: HashMap<Addr, LaneSound>,
    channels: HashMap<u32, ChannelSound>,
    hot: Option<Hot>,
    coming: Option<Coming>,
    /// Each output that `check` told of, (channel, output): whether it is `ok`.
    up: HashMap<(u32, usize), bool>,
    /// When the positions last went back.
    reported: Option<u64>,
    /// When the spectrum was last taken, and the channels that sounded then.
    heard: Option<u64>,
    sounds: HashMap<u32, bool>,
    /// Each song's own level, dB (`GAIN`).
    gains: HashMap<String, f64>,
    /// The channel the speaker's voice goes to.
    talks: Option<u32>,
    /// The points between which songs' levels move (#133).
    levels: HashMap<String, Anchors>,
    /// Of the fades it is told now ([`Audio::Shape`]).
    shape: Shape,
}

/// How far a song's own level raises one whose peaks are not known (Spotify's, or a file not measured), dB.
const BLIND_RAISE: f64 = 6.0;
/// A song's own level that changes moves over this many ms.
const GAIN_MS: u64 = 300;
/// Between two points a level goes on in steps of this, each a straight line.
const LEVEL_MS: u64 = 100;

impl<D: Device> Sound<D> {
    pub fn new(device: D, locate: Box<dyn Locate>) -> Sound<D> {
        Sound {
            device,
            locate,
            lanes: HashMap::new(),
            channels: HashMap::new(),
            levels: HashMap::new(),
            shape: Shape::Smooth,
            hot: None,
            coming: None,
            up: HashMap::new(),
            reported: None,
            heard: None,
            sounds: HashMap::new(),
            gains: HashMap::new(),
            talks: None,
        }
    }

    /// The channel has an output that is `ok` (or none was told of yet).
    fn channel_up(&self, channel: u32) -> bool {
        let mut outs = self.up.iter().filter(|((c, _), _)| *c == channel).peekable();
        outs.peek().is_none() || outs.any(|(_, ok)| *ok)
    }

    /// When the Spotify voices that sound (but in lane `except`'s `now`) are silent: `None` when none sounds, `MAX`
    /// when one plays on with no end.
    fn spotify_busy(&self, except: Addr, now: u64) -> Option<u64> {
        let mut until = None;
        for (a, l) in &self.lanes {
            let mine = l.now.iter().filter(|_| *a != except);
            for p in mine.chain(l.leaving.iter()).filter(|p| p.sounds_spotify()) {
                let end = if p.then == Then::Play { u64::MAX } else { p.fade.t0 + p.fade.ms };
                until = Some(until.unwrap_or(0).max(end.max(now)));
            }
        }
        until
    }

    /// Silence at once the Spotify voices that still sound, but lane `except`'s: they lose the player.
    fn cut_spotify(&mut self, except: Addr, now: u64) {
        for (a, l) in self.lanes.iter_mut() {
            if let Some(p) = l.now.as_mut().filter(|p| *a != except && p.sounds_spotify()) {
                p.voice.pause();
                p.fade = Ramp::at(0.0);
                p.paused = true;
                if p.then == Then::Play {
                    p.then = Then::Pause;
                }
            }
            l.leaving.retain_mut(|p| {
                if p.sounds_spotify() {
                    p.voice.stop();
                    return false;
                }
                true
            });
        }
        let _ = now;
    }

    /// A Spotify voice takes the player: the hot cue is used up when it is this track, else it must load again.
    fn took_player(&mut self, lane: Addr, clip: Option<(&str, u64)>) {
        if let Some(h) = &mut self.hot {
            if clip.is_some_and(|(c, f)| h.lane == lane && h.clip == c && h.from == f) {
                self.hot = None;
            } else {
                h.loaded = false;
            }
        }
    }

    /// Open a Spotify voice in `lane` now; a failure is reported.
    #[allow(clippy::too_many_arguments)]
    fn open_spotify(&mut self, lane: Addr, clip: &str, from: u64, fade_in: u64, paused: bool, now: u64, reports: &mut Vec<Report>) {
        self.cut_spotify(lane, now);
        self.took_player(lane, Some((clip, from)));
        match self.device.open_spotify(lane.channel, clip, from) {
            Ok(Some(mut voice)) => {
                let mut fade = Ramp::at(0.0);
                let then = if paused {
                    voice.pause();
                    Then::Pause
                } else {
                    fade.go(1.0, fade_in, now);
                    Then::Play
                };
                let song = self.song(lane.channel, clip, from);
                self.lanes.entry(lane).or_default().now = Some(Playing::new(voice, fade, then, paused, true, clip, song));
            }
            Ok(None) => {}
            Err(e) => reports.push(Report::Failed { lane, take: self.lanes.get(&lane).map_or(0, |l| l.take), error: format!("{clip} {e}") }),
        }
    }

    fn channel(&mut self, c: u32) -> &mut ChannelSound {
        self.channels.entry(c).or_insert(ChannelSound {
            target: None,
            duck: Ramp::at(1.0),
            master: Ramp::at(1.0),
            curve: Curve::default(),
            blend: 0.0,
            loud: 1.0,
        })
    }

    /// The speaker's voice is as loud as the channel's master volume says, and never ducked.
    fn voice_level(&mut self, channel: u32) {
        if self.talks == Some(channel) {
            let ch = self.channel(channel);
            let g = ch.curve.gain(ch.loud as f64) as f32;
            self.device.talk(channel, Some(g));
        }
    }

    /// The headphones' mix (#215), the same loudness all the way. A song that is listened to has the channel's level already.
    fn blend(&mut self, c: u32) {
        let ch = self.channel(c);
        let (sin, cos) = (ch.blend.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin_cos();
        let loud = ch.curve.gain(ch.loud as f64) as f32;
        self.device.blend(c, cos.max(0.0), sin * loud);
    }

    /// The gain that makes `clip` as loud as the channel wants its songs; 1 when it wants nothing, or does not know.
    fn matched(&self, channel: u32, clip: &str) -> f32 {
        let target = self.channels.get(&channel).and_then(|c| c.target);
        target.zip(self.locate.loudness(clip)).map_or(1.0, |(t, l)| l.gain(t))
    }

    /// The song's own level as a gain (#92). It lowers as far as it says; it raises a song whose peaks are known only
    /// as far as they have room after the matching (as [`Loudness::gain`]), and one whose peaks are not known (Spotify's
    /// are never measured) [`BLIND_RAISE`] dB at most: what stops a raised song from clipping.
    /// Between its points (#133) it is that of the place `ms` in it.
    fn song(&self, channel: u32, clip: &str, ms: u64) -> f32 {
        let mut db = self.gains.get(clip).copied().unwrap_or(0.0);
        if let Some(all) = self.levels.get(clip) {
            db = (db + anchored(all, ms)).clamp(GAIN_MIN, GAIN_MAX);
        }
        if db > 0.0 {
            let known = if is_spotify(clip) { None } else { self.locate.loudness(clip).filter(|l| l.lufs > Loudness::NONE) };
            let room = match known {
                Some(l) => (Loudness::CEILING - l.peak - 20.0 * (self.matched(channel, clip) as f64).log10()).max(0.0),
                None => BLIND_RAISE,
            };
            db = db.min(room);
        }
        10f64.powf(db / 20.0) as f32
    }

    /// The level of each song that has points for it (#133) goes on towards where it is in [`LEVEL_MS`]: a short straight line at a
    /// time, by the place its voice has reached. So it holds for every kind of voice, at any tempo, and in the headphones.
    fn move_levels(&mut self, now: u64) {
        let mut to = Vec::new();
        for (a, l) in &self.lanes {
            for (i, p) in l.now.iter().chain(&l.leaving).enumerate() {
                if now >= p.next_level && !p.paused && self.levels.contains_key(&p.clip) {
                    if let Some(ms) = p.voice.heard().position {
                        to.push((*a, i, self.song(a.channel, &p.clip, ms + LEVEL_MS)));
                    }
                }
            }
        }
        for (a, i, g) in to {
            let l = self.lanes.get_mut(&a).expect("lane");
            if let Some(p) = l.now.iter_mut().chain(l.leaving.iter_mut()).nth(i) {
                if p.song.to != g {
                    p.song.go(g, LEVEL_MS, now);
                }
                p.next_level = now + LEVEL_MS;
            }
        }
    }

    /// Carry out one instruction; a song that cannot play is reported.
    pub fn apply(&mut self, a: &Audio, now: u64) -> Vec<Report> {
        let mut reports = Vec::new();
        let shape = self.shape;
        // With CUT what comes in is at full at once.
        let full = |ms: u64| if shape == Shape::Cut { 0 } else { ms };
        match a {
            Audio::Start { lane, .. } | Audio::Match { lane, .. } => self.not_later(*lane, 0, now),
            Audio::Stop { lane, fade } | Audio::Pause { lane, fade } | Audio::FadeOut { lane, fade } => self.not_later(*lane, *fade, now),
            _ => {}
        }
        match a {
            Audio::Match { lane, clip, after, wait, meet } => {
                // By the song that goes, as far as its sound is; the fades go by the clock, which is near enough for them.
                let goes = self.lanes.get_mut(after).and_then(|l| l.now.take());
                let place = goes.as_ref().filter(|p| !p.paused).and_then(|p| p.voice.place(meet.at));
                let heard = goes.as_ref().and_then(|p| p.voice.heard().position);
                let wait = if goes.is_some() { heard.map_or(*wait, |ms| meet.at.saturating_sub(ms)) } else { 0 };
                let later = |to: f32| Later { at: now + wait, to, ms: meet.fade, into: *lane };
                if let Some(mut p) = goes {
                    (p.wait, p.then, p.later) = (None, Then::Stop, Some(later(0.0)));
                    self.lanes.get_mut(after).expect("lane").leaving.push(p);
                }
                let gain = self.matched(lane.channel, clip);
                let opened = match self.locate.path(clip) {
                    None => Err(format!("{clip} could not be played: no such file")),
                    Some(p) => self.device.open_on_beat(lane.channel, &p, meet, gain, place, wait).map_err(|e| format!("{clip} {e}")),
                };
                let song = self.song(lane.channel, clip, meet.from);
                let l = self.lanes.entry(*lane).or_default();
                l.take += 1;
                l.held = None;
                if let Some(mut old) = l.now.take() {
                    old.fade.go(0.0, 0, now);
                    old.then = Then::Stop;
                    l.leaving.push(old);
                }
                match opened {
                    Ok(Some(voice)) => {
                        let mut p = Playing::new(voice, Ramp::at(0.0), Then::Play, false, false, clip, song);
                        p.later = Some(later(1.0));
                        l.now = Some(p);
                    }
                    Ok(None) => {}
                    Err(error) => reports.push(Report::Failed { lane: *lane, take: l.take, error }),
                }
            }
            Audio::Shape(s) => self.shape = *s,
            Audio::Ready { lane, song: Some((clip, from)) } => {
                let over = self.spotify_busy(Addr { channel: 0, layer: None }, now).is_some_and(|u| u > now);
                self.took_player(*lane, None); // the hot cue is used up when it starts
                match self.device.ready_spotify(lane.channel, clip, *from) {
                    Ok(()) => self.coming = Some(Coming { lane: *lane, clip: clip.clone(), over, told: false }),
                    Err(error) => reports.push(Report::NoSound { lane: *lane, clip: clip.clone(), error }),
                }
            }
            Audio::Ready { song: None, .. } => {
                if let Some(c) = self.coming.take() {
                    self.device.drop_spotify();
                    // The one that sounded lost the player to it: it loads again where it was.
                    if c.over {
                        for p in self.lanes.values_mut().filter_map(|l| l.now.as_mut()).filter(|p| p.sounds_spotify() && p.then == Then::Play) {
                            p.voice.play();
                        }
                    }
                }
            }
            Audio::Start { lane, clip, from, fade_in } => {
                let l = self.lanes.entry(*lane).or_default();
                l.take += 1;
                l.held = None;
                if let Some(mut old) = l.now.take() {
                    old.fade.go(0.0, 0, now);
                    old.then = Then::Stop;
                    l.leaving.push(old);
                }
                if is_spotify(clip) {
                    // It sounds already (#418): over another of Spotify's it has taken its place in the player, with nothing left
                    // to fade out or in.
                    if let Some(c) = self.coming.take_if(|c| c.lane == *lane && c.clip == *clip) {
                        self.open_spotify(*lane, clip, *from, if c.over { 0 } else { full(*fade_in) }, false, now, &mut reports);
                        reports.extend(self.step(now));
                        return reports;
                    }
                    match self.spotify_busy(*lane, now) {
                        Some(until) if until > now && until != u64::MAX => {
                            let held = Held { clip: clip.clone(), from: *from, fade_in: full(*fade_in), until, paused: false };
                            self.lanes.get_mut(lane).expect("lane").held = Some(held);
                        }
                        _ => self.open_spotify(*lane, clip, *from, full(*fade_in), false, now, &mut reports),
                    }
                    reports.extend(self.step(now));
                    return reports;
                }
                let opened = match self.locate.path(clip) {
                    None => Err(format!("{clip} could not be played: no such file")),
                    Some(p) => self.device.open(lane.channel, &p, *from, self.matched(lane.channel, clip)).map_err(|e| format!("{clip} {e}")),
                };
                match opened {
                    Ok(Some(voice)) => {
                        let mut fade = Ramp::at(0.0);
                        fade.go(1.0, full(*fade_in), now);
                        let song = self.song(lane.channel, clip, *from);
                        let mut p = Playing::new(voice, fade, Then::Play, false, false, clip, song);
                        p.shape = if shape == Shape::Linear { shape } else { Shape::Smooth };
                        self.lanes.get_mut(lane).expect("lane").now = Some(p);
                    }
                    Ok(None) => {} // no output now; the hub replays it when the output is back
                    Err(error) => reports.push(Report::Failed { lane: *lane, take: self.lanes[lane].take, error }),
                }
            }
            Audio::Pfl { lane, on } => self.lanes.entry(*lane).or_default().pfl = *on,
            Audio::Next { lane, next } => {
                let path = next.as_ref().map(|n| (self.locate.path(&n.clip), n));
                let gain = next.as_ref().map_or(1.0, |n| self.matched(lane.channel, &n.clip));
                let Some(l) = self.lanes.get_mut(lane) else { return reports };
                let done = match (&path, l.now.as_mut()) {
                    (None, Some(p)) => p.voice.follow(None, None, (0, shape)),
                    (Some((Some(file), n)), Some(p)) => p.voice.follow(Some((file, n.from, gain)), n.at, (n.fade, shape)),
                    _ => Ok(false),
                };
                if let Some(p) = l.now.as_mut() {
                    p.next = next.as_ref().filter(|_| matches!(done, Ok(true))).map(|n| n.clip.clone());
                }
                // Then the lane goes on by the clock, and what is wrong with the file is said when it starts.
                if next.is_some() && !matches!(done, Ok(true)) {
                    reports.push(Report::NoNext { lane: *lane, take: l.take });
                }
            }
            Audio::Stop { lane, fade } => {
                if let Some(l) = self.lanes.get_mut(lane) {
                    l.held = None;
                    if let Some(mut p) = l.now.take() {
                        p.wait = None;
                        p.fade_to(0.0, *fade, now, shape);
                        p.then = Then::Stop;
                        l.leaving.push(p);
                    }
                }
            }
            Audio::Hush { fade } => {
                let end = now + fade;
                for l in self.lanes.iter_mut().filter(|(a, _)| a.channel != crate::line::PFL).map(|(_, l)| l) {
                    let out = l.now.iter_mut().filter(|p| p.then == Then::Pause && !p.paused).chain(&mut l.leaving);
                    for p in out.filter(|p| p.later.is_some() || p.fade.plan().1 > end) {
                        p.later = None;
                        p.fade.go(0.0, *fade, now);
                    }
                }
            }
            Audio::Pause { lane, fade } | Audio::FadeOut { lane, fade } => {
                if let Some(h) = self.lanes.get_mut(lane).and_then(|l| l.held.as_mut()) {
                    h.paused = true;
                }
                if let Some(p) = self.lanes.get_mut(lane).and_then(|l| l.now.as_mut()) {
                    p.wait = None;
                    match a {
                        Audio::FadeOut { .. } => p.fade_out(*fade, now, shape),
                        _ => p.fade_to(0.0, *fade, now, shape),
                    }
                    p.then = Then::Pause;
                }
            }
            Audio::Resume { lane, fade_in } => {
                if let Some(h) = self.lanes.get_mut(lane).and_then(|l| l.held.as_mut()) {
                    h.paused = false;
                    h.fade_in = full(*fade_in);
                }
                let spotify_paused = self.lanes.get(lane).and_then(|l| l.now.as_ref()).is_some_and(|p| p.spotify && p.paused);
                let busy = if spotify_paused { self.spotify_busy(*lane, now) } else { None };
                if let Some(until) = busy.filter(|u| *u > now && *u != u64::MAX) {
                    // Another Spotify track still fades out: this one goes on when it is silent.
                    if let Some(p) = self.lanes.get_mut(lane).and_then(|l| l.now.as_mut()) {
                        p.wait = Some((until, full(*fade_in)));
                        p.then = Then::Play;
                    }
                } else {
                    if spotify_paused {
                        self.cut_spotify(*lane, now);
                        self.took_player(*lane, None);
                    }
                    if let Some(p) = self.lanes.get_mut(lane).and_then(|l| l.now.as_mut()) {
                        if std::mem::take(&mut p.paused) {
                            p.voice.play();
                        }
                        p.fade_to(1.0, full(*fade_in), now, shape);
                        p.then = Then::Play;
                    }
                }
            }
            Audio::Cue { lane, clip, from } => {
                let moved = self.hot.as_ref().is_some_and(|h| h.lane == *lane && h.clip == *clip);
                self.hot = Some(Hot { lane: *lane, clip: clip.clone(), from: *from, loaded: false, after: if moved { now + SETTLE } else { now } });
            }
            Audio::Level { target, prop, level, ms } => {
                let level = *level as f32;
                match prop {
                    MixerProp::Volume => self.lanes.entry(*target).or_default().volume.get_or_insert(Ramp::at(1.0)).go(level, *ms, now),
                    MixerProp::Duck => self.channel(target.channel).duck.go(level, *ms, now),
                    MixerProp::MasterVolume => {
                        let ch = self.channel(target.channel);
                        ch.master.go(level, *ms, now);
                        ch.loud = level;
                        self.blend(target.channel);
                        self.voice_level(target.channel);
                    }
                    MixerProp::Blend => {
                        self.channel(target.channel).blend = level;
                        self.blend(target.channel);
                    }
                }
            }
            Audio::Curve { channel, curve } => {
                self.channel(*channel).curve = *curve;
                self.blend(*channel);
                self.voice_level(*channel);
            }
            Audio::Talk { channel } => {
                if let Some(c) = std::mem::replace(&mut self.talks, *channel) {
                    self.device.talk(c, None);
                }
                channel.iter().for_each(|c| self.voice_level(*c));
            }
            Audio::Loudness { channel, target } => self.channel(*channel).target = *target,
            Audio::Gain { clip, .. } | Audio::Levels { clip, .. } => {
                match a {
                    Audio::Gain { db: Some(g), .. } => {
                        self.gains.insert(clip.clone(), *g);
                    }
                    Audio::Levels { points, .. } if !points.is_empty() => {
                        self.levels.insert(clip.clone(), points.clone());
                    }
                    Audio::Levels { .. } => {
                        self.levels.remove(clip);
                    }
                    _ => {
                        self.gains.remove(clip);
                    }
                }
                // the songs that sound move to it
                let mut to = Vec::new();
                for (a, l) in &self.lanes {
                    for (i, p) in l.now.iter().chain(&l.leaving).enumerate() {
                        if p.clip == *clip {
                            to.push((*a, i, self.song(a.channel, clip, p.voice.heard().position.unwrap_or(0) + GAIN_MS)));
                        }
                    }
                }
                for (a, i, g) in to {
                    let l = self.lanes.get_mut(&a).expect("lane");
                    if let Some(p) = l.now.iter_mut().chain(l.leaving.iter_mut()).nth(i) {
                        p.song.go(g, GAIN_MS, now);
                        p.next_level = now + GAIN_MS;
                    }
                }
            }
            Audio::Rename { clip, to } => {
                if let Some(g) = self.gains.remove(clip) {
                    self.gains.insert(to.clone(), g);
                }
                let follow = |c: &mut String| {
                    if c == clip {
                        c.clone_from(to);
                    }
                };
                for l in self.lanes.values_mut() {
                    for p in l.now.iter_mut().chain(&mut l.leaving) {
                        follow(&mut p.clip);
                        p.next.iter_mut().for_each(follow);
                    }
                }
            }
            Audio::Mute { channel, output, muted } => self.device.mute(*channel, *output, *muted),
            Audio::Chime => self.device.chime(crate::line::PFL),
            Audio::Test { channel, output } => self.device.test(*channel, *output),
        }
        reports.extend(self.step(now));
        reports
    }

    /// Lane `lane` is told something else before the songs met: what waits for that does not. The song that was to go into it fades out
    /// now, as does one that was to leave the lane.
    fn not_later(&mut self, lane: Addr, fade: u64, now: u64) {
        for (a, l) in self.lanes.iter_mut() {
            if let Some(p) = l.now.as_mut().filter(|_| *a == lane) {
                p.later = None;
            }
            for p in l.leaving.iter_mut().filter(|p| p.later.is_some_and(|w| w.into == lane || *a == lane)) {
                p.later = None;
                p.fade.go(0.0, fade, now);
            }
        }
    }

    /// Spotify voices whose turn has come, now that the one before is silent; and the hot cue, when no Spotify voice
    /// sounds.
    fn spotify_turns(&mut self, now: u64, reports: &mut Vec<Report>) {
        let due: Vec<Addr> = self.lanes.iter().filter(|(_, l)| l.held.as_ref().is_some_and(|h| h.until <= now)).map(|(a, _)| *a).collect();
        for a in due {
            match self.spotify_busy(a, now) {
                Some(u) if u > now && u != u64::MAX => self.lanes.get_mut(&a).expect("lane").held.as_mut().expect("held").until = u,
                _ => {
                    let h = self.lanes.get_mut(&a).expect("lane").held.take().expect("held");
                    self.open_spotify(a, &h.clip, h.from, h.fade_in, h.paused, now, reports);
                }
            }
        }
        let waking: Vec<Addr> =
            self.lanes.iter().filter(|(_, l)| l.now.as_ref().and_then(|p| p.wait).is_some_and(|(u, _)| u <= now)).map(|(a, _)| *a).collect();
        for a in waking {
            match self.spotify_busy(a, now) {
                Some(u) if u > now && u != u64::MAX => {
                    let p = self.lanes.get_mut(&a).and_then(|l| l.now.as_mut()).expect("voice");
                    p.wait = p.wait.map(|(_, f)| (u, f));
                }
                _ => {
                    self.cut_spotify(a, now);
                    self.took_player(a, None);
                    let p = self.lanes.get_mut(&a).and_then(|l| l.now.as_mut()).expect("voice");
                    let (_, fade_in) = p.wait.take().expect("wait");
                    p.paused = false;
                    p.voice.play();
                    p.fade.go(1.0, fade_in, now);
                }
            }
        }
        let hot_up = self.hot.as_ref().is_some_and(|h| self.channel_up(h.lane.channel));
        let quiet = hot_up
            && self.spotify_busy(Addr { channel: 0, layer: None }, now).is_none_or(|u| u <= now)
            && self.coming.is_none()
            && self.lanes.values().all(|l| l.held.is_none());
        if let Some(h) = self.hot.as_mut().filter(|h| quiet && !h.loaded && h.after <= now) {
            h.loaded = true;
            self.device.cue_spotify(&h.clip, h.from);
        }
    }

    /// Move the gains to where they are at `now`, pause or stop voices whose fade is over, and look at the device.
    pub fn step(&mut self, now: u64) -> Vec<Report> {
        let mut reports = Vec::new();
        for (channel, output, h) in self.device.check(now) {
            let was = self.channel_up(channel);
            self.up.insert((channel, output), h.output == Output::Ok);
            if was && !self.channel_up(channel) {
                // The voices went with the channel's last output.
                for (_, l) in self.lanes.iter_mut().filter(|(a, _)| a.channel == channel) {
                    l.now = None;
                    l.leaving.clear();
                    l.held = None;
                }
                if let Some(h) = self.hot.as_mut().filter(|h| h.lane.channel == channel) {
                    h.loaded = false;
                }
            }
            reports.push(Report::Output { channel, output, health: h });
        }
        reports.extend(self.device.dropouts().into_iter().map(|(channel, output, n)| Report::Dropouts { channel, output, n }));
        self.spotify_turns(now, &mut reports);
        if let Some(c) = self.coming.as_mut().filter(|c| !c.told) {
            if self.device.spotify_sounds(c.over) {
                c.told = true;
                reports.push(Report::Sounds { lane: c.lane, clip: c.clip.clone() });
            }
        }
        if self.heard.is_none_or(|t| now.saturating_sub(t) >= spectrum::EVERY) {
            // Even steps, also when a step here was late.
            self.heard = Some(self.heard.map_or(now, |t| if now - t < 2 * spectrum::EVERY { t + spectrum::EVERY } else { now }));
            for (channel, hearing) in self.device.hear() {
                let sounds = hearing.bands.iter().any(|b| *b > 0);
                if std::mem::replace(self.sounds.entry(channel).or_default(), sounds) || sounds {
                    reports.push(Report::Spectrum { channel, hearing });
                }
            }
        }
        let report = self.reported.is_none_or(|t| now.saturating_sub(t) >= REPORT);
        if report {
            self.reported = Some(now);
        }
        self.move_levels(now);
        let mut switched = Vec::new();
        for (a, l) in self.lanes.iter_mut() {
            let ch = self.channels.get(&a.channel);
            let curve = ch.map_or(Curve::default(), |c| c.curve);
            let one = Ramp::at(1.0);
            let (duck, master) = ch.map_or((one, one), |c| (c.duck, c.master));
            let volume = l.volume.unwrap_or(one);
            for p in l.now.iter_mut().chain(l.leaving.iter_mut()) {
                if let Some(w) = p.later.filter(|w| w.at <= now) {
                    p.fade_to(w.to, w.ms, now, Shape::Smooth);
                    p.later = None;
                }
                if std::mem::replace(&mut p.pfl, l.pfl) != l.pfl {
                    p.voice.pfl(l.pfl);
                }
                // A voice hears of its levels when where they go changes; it ramps them itself.
                let plan = Plan(curve, p.shape, [p.fade.plan(), volume.plan(), duck.plan(), master.plan(), p.song.plan(), p.rise.0.plan()]);
                if p.plan != Some(plan) {
                    // A new voice starts silent, so even a start at once is a short ramp up (the declick).
                    let mut fade = p.fade.mv(now);
                    let mut rise = p.rise.0.mv(now);
                    if p.plan.replace(plan).is_none() {
                        *if p.turned { &mut rise.from } else { &mut fade.from } = 0.0;
                    }
                    p.voice.levels(&Levels {
                        curve,
                        shape: p.shape,
                        fade,
                        volume: volume.mv(now),
                        duck: duck.mv(now),
                        master: master.mv(now),
                        song: p.song.mv(now),
                        rise: (rise, p.rise.1),
                        turned: std::mem::take(&mut p.turned),
                    });
                }
                if p.fade.over(now) && p.then == Then::Pause && !p.paused {
                    p.voice.pause();
                    p.paused = true;
                }
            }
            l.leaving.retain_mut(|p| {
                let done = p.later.is_none() && p.fade.over(now);
                if done {
                    p.voice.stop();
                }
                !done
            });
            // The timing, from what the playing voice played.
            if let Some(p) = l.now.as_mut().filter(|p| p.then == Then::Play && !p.paused && p.wait.is_none()) {
                if p.voice.switched() {
                    // the song it went on with has its own level: the move takes a second, over the crossfade
                    if let Some(next) = p.next.take() {
                        p.clip = next;
                        switched.push((*a, p.clip.clone(), p.voice.heard().position.unwrap_or(0)));
                    }
                    reports.push(Report::Switched { lane: *a, take: l.take });
                }
                let h = p.voice.heard();
                if h.ended {
                    if !std::mem::replace(&mut p.told_end, true) {
                        reports.push(Report::Ended { lane: *a, take: l.take });
                    }
                } else if let Some(ms) = h.position.filter(|_| report) {
                    reports.push(Report::Position { lane: *a, take: l.take, ms, length: h.length });
                }
            }
        }
        for (a, clip, starts) in switched {
            let g = self.song(a.channel, &clip, starts + 1_000);
            if let Some(p) = self.lanes.get_mut(&a).and_then(|l| l.now.as_mut()) {
                p.song.go(g, 1_000, now);
                p.next_level = now + 1_000;
            }
        }
        reports
    }
}

/// The sound edge on its own thread: send it instructions; what it reports goes to `report`.
#[derive(Clone)]
pub struct Handle {
    tx: mpsc::Sender<Audio>,
}

impl Handle {
    pub fn send(&self, a: Audio) {
        let _ = self.tx.send(a);
    }
}

/// How often the gains move.
pub const STEP: Duration = Duration::from_millis(10);

/// Start the sound thread. The device is made on the thread, because an audio stream may not move between threads.
pub fn spawn<D: Device + 'static>(
    device: impl FnOnce() -> D + Send + 'static,
    locate: Box<dyn Locate>,
    mut report: impl FnMut(Report) + Send + 'static,
) -> Handle {
    let (tx, rx) = mpsc::channel::<Audio>();
    std::thread::Builder::new()
        .name("sound".into())
        .spawn(move || {
            let t0 = Instant::now();
            let now = || t0.elapsed().as_millis() as u64;
            let mut sound = Sound::new(device(), locate);
            loop {
                let rs = match rx.recv_timeout(STEP) {
                    Ok(a) => sound.apply(&a, now()),
                    Err(mpsc::RecvTimeoutError::Timeout) => sound.step(now()),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                rs.into_iter().for_each(&mut report);
            }
        })
        .expect("sound thread");
    Handle { tx }
}

/// Words for a file that cannot be opened, after the clip's name.
pub fn file_problem(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "could not be played: the file is missing".into(),
        std::io::ErrorKind::PermissionDenied => "could not be played: the file cannot be read (permission)".into(),
        _ => format!("could not be played: the file cannot be read ({e})"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// What the fake voices did: (voice number, what).
    type Log = Arc<Mutex<Vec<(usize, String)>>>;
    /// Each fake voice's gain at 1000 frames a second (a frame a ms), and the ms it is at.
    type Gains = Arc<Mutex<HashMap<usize, (Gain, u64)>>>;

    /// Move voice `v`'s gain on to `now`: a frame per ms.
    fn catch_up(gains: &Gains, v: usize, now: u64) -> f32 {
        let mut g = gains.lock().unwrap();
        let (gain, at) = g.entry(v).or_default();
        while *at < now {
            gain.frame();
            *at += 1;
        }
        *at = (*at).max(now);
        gain.clone().frame()
    }

    struct FakeVoice {
        n: usize,
        log: Log,
        gains: Gains,
        clock: Arc<Mutex<u64>>,
        heard: Arc<Mutex<HashMap<usize, Heard>>>,
    }
    impl Voice for FakeVoice {
        fn levels(&mut self, l: &Levels) {
            let now = *self.clock.lock().unwrap();
            catch_up(&self.gains, self.n, now);
            self.gains.lock().unwrap().get_mut(&self.n).unwrap().0.set(l, 1000);
            self.log.lock().unwrap().push((self.n, "levels".into()));
        }
        fn pause(&mut self) {
            self.log.lock().unwrap().push((self.n, "pause".into()));
        }
        fn play(&mut self) {
            self.log.lock().unwrap().push((self.n, "play".into()));
        }
        fn stop(&mut self) {
            self.log.lock().unwrap().push((self.n, "stop".into()));
        }
        fn pfl(&mut self, on: bool) {
            self.log.lock().unwrap().push((self.n, format!("pfl {on}")));
        }
        fn heard(&self) -> Heard {
            self.heard.lock().unwrap().get(&self.n).copied().unwrap_or_default()
        }
    }

    #[derive(Default)]
    struct FakeDevice {
        log: Log,
        gains: Gains,
        /// The time `check` last had, which is when a voice is told its levels.
        clock: Arc<Mutex<u64>>,
        /// What each voice says it played.
        heard: Arc<Mutex<HashMap<usize, Heard>>>,
        voices: usize,
        /// The gain each file was opened with.
        opened: Vec<f32>,
        /// Files that cannot be decoded.
        bad: Vec<PathBuf>,
        /// No output now.
        none: bool,
        /// The next healths to report: (channel, output, health).
        health: Vec<(u32, usize, Health)>,
        /// Outputs with no voices: the channels whose every output is down.
        down: Vec<u32>,
        /// How long Spotify takes to sound, and when what is made ready does.
        slow: u64,
        ready: Option<u64>,
    }
    impl FakeDevice {
        fn voice(&mut self) -> Box<dyn Voice> {
            self.voices += 1;
            let (log, gains, clock, heard) = (self.log.clone(), self.gains.clone(), self.clock.clone(), self.heard.clone());
            Box::new(FakeVoice { n: self.voices, log, gains, clock, heard })
        }
    }
    impl Device for FakeDevice {
        fn open(&mut self, _channel: u32, path: &Path, _from: u64, gain: f32) -> Result<Option<Box<dyn Voice>>, String> {
            if self.bad.iter().any(|b| b == path) {
                return Err("could not be played: the file cannot be decoded".into());
            }
            if self.none || self.down.contains(&_channel) {
                return Ok(None);
            }
            self.opened.push(gain);
            Ok(Some(self.voice()))
        }
        fn check(&mut self, now: u64) -> Vec<(u32, usize, Health)> {
            *self.clock.lock().unwrap() = now;
            std::mem::take(&mut self.health)
        }
        fn mute(&mut self, channel: u32, output: usize, muted: bool) {
            self.log.lock().unwrap().push((0, format!("mute {channel} {output} {muted}")));
        }
        fn blend(&mut self, channel: u32, own: f32, arena: f32) {
            self.log.lock().unwrap().push((0, format!("blend {channel} {own:.2} {arena:.2}")));
        }
        fn test(&mut self, channel: u32, output: Option<usize>) {
            self.log.lock().unwrap().push((0, format!("test {channel} {output:?}")));
        }
        fn chime(&mut self, channel: u32) {
            self.log.lock().unwrap().push((0, format!("chime {channel}")));
        }
        fn open_spotify(&mut self, _channel: u32, uri: &str, from: u64) -> Result<Option<Box<dyn Voice>>, String> {
            if uri.ends_with(":bad") {
                return Err("could not be played: Spotify refused to stream it".into());
            }
            let v = self.voice();
            self.log.lock().unwrap().push((self.voices, format!("open {uri} {from}")));
            Ok(Some(v))
        }
        fn ready_spotify(&mut self, _channel: u32, uri: &str, from: u64) -> Result<(), String> {
            self.log.lock().unwrap().push((0, format!("ready {uri} {from}")));
            self.ready = Some(*self.clock.lock().unwrap() + self.slow);
            Ok(())
        }
        fn spotify_sounds(&mut self, _over: bool) -> bool {
            self.ready.is_some_and(|t| *self.clock.lock().unwrap() >= t)
        }
        fn drop_spotify(&mut self) {
            self.ready = None;
        }
        fn cue_spotify(&mut self, uri: &str, from: u64) {
            self.log.lock().unwrap().push((0, format!("cue {uri} {from}")));
        }
    }

    /// Every clip is `/media/clip.wav`, but `missing/…`.
    struct Fake;
    impl Locate for Fake {
        fn path(&self, clip: &str) -> Option<PathBuf> {
            (!clip.starts_with("missing/")).then(|| PathBuf::from(format!("/media/{clip}.wav")))
        }
        fn loudness(&self, clip: &str) -> Option<Loudness> {
            match clip {
                "loud" => Some(Loudness { lufs: -8.0, peak: 0.0 }),
                "quiet" => Some(Loudness { lufs: -20.0, peak: -10.0 }),
                "peaky" => Some(Loudness { lufs: -20.0, peak: -3.0 }),
                "over" => Some(Loudness { lufs: -16.0, peak: 0.5 }),
                "silent" => Some(Loudness { lufs: Loudness::NONE, peak: Loudness::NONE }),
                _ => None,
            }
        }
    }

    /// With LINEAR curves, so the gains are the levels.
    fn sound() -> Sound<FakeDevice> {
        let mut s = Sound::new(FakeDevice::default(), Box::new(Fake));
        for channel in [1, 2] {
            s.apply(&Audio::Curve { channel, curve: Curve::Linear }, 0);
        }
        s
    }
    fn at(layer: u32) -> Addr {
        Addr { channel: 1, layer: Some(layer) }
    }
    fn start(layer: u32, clip: &str, fade_in: u64) -> Audio {
        Audio::Start { lane: at(layer), clip: clip.into(), from: 0, fade_in }
    }
    /// Voice `v`'s gain at `now`, as its samples have it.
    fn gain(s: &Sound<FakeDevice>, v: usize, now: u64) -> String {
        format!("gain {:.2}", catch_up(&s.device.gains, v, now))
    }
    /// The last thing voice `v` was told, and clear the log.
    fn last(s: &Sound<FakeDevice>, v: usize) -> String {
        let mut log = s.device.log.lock().unwrap();
        let r = log.iter().rev().find(|(n, _)| *n == v).map(|(_, w)| w.clone()).unwrap_or_default();
        log.clear();
        r
    }
    fn said(s: &Sound<FakeDevice>, v: usize, what: &str) -> bool {
        s.device.log.lock().unwrap().iter().any(|(n, w)| *n == v && w == what)
    }
    fn channel() -> Addr {
        Addr { channel: 1, layer: None }
    }

    /// Requirements: RP-19.
    #[test]
    fn a_fade_in_is_a_ramp() {
        let mut s = sound();
        assert!(s.apply(&start(60, "goals/a", 1000), 0).is_empty());
        assert_eq!(gain(&s, 1, 0), "gain 0.00");
        assert_eq!(gain(&s, 1, 250), "gain 0.38");
        assert_eq!(gain(&s, 1, 500), "gain 0.71");
        last(&s, 1);
        s.step(500);
        assert_eq!(last(&s, 1), "", "the voice ramps on its own: nothing more to tell it");
        assert_eq!(gain(&s, 1, 2000), "gain 1.00");
    }

    /// Between its points (#133) a song's level follows the place its voice has reached, on top of its own level.
    /// Requirements: RP-145.
    #[test]
    fn a_songs_level_moves_between_its_points() {
        let mut s = sound();
        let lane = Addr { channel: 1, layer: Some(60) };
        let at = |s: &mut Sound<FakeDevice>, ms: u64, now: u64| {
            s.device.heard.lock().unwrap().insert(1, Heard { position: Some(ms), length: None, ended: false });
            *s.device.clock.lock().unwrap() = now;
            s.step(now);
        };
        s.apply(&Audio::Levels { clip: "goals/a".into(), points: vec![(1_000, 0.0), (3_000, -20.0)] }, 0);
        s.apply(&Audio::Start { lane, clip: "goals/a".into(), from: 0, fade_in: 0 }, 0);
        for now in (0..=1_900).step_by(10) {
            at(&mut s, now, now);
        }
        // at 2 s it is half way: -10 dB
        let half = catch_up(&s.device.gains, 1, 2_000);
        assert!((20.0 * half.log10() + 10.0).abs() < 0.3, "{half}");
        for now in (1_910..=3_500).step_by(10) {
            at(&mut s, now, now);
        }
        assert_eq!(gain(&s, 1, 3_600), "gain 0.10", "after the last point it stays as that one");
        // taken away while it plays: back to its own level
        s.apply(&Audio::Levels { clip: "goals/a".into(), points: vec![] }, 3_600);
        assert_eq!(gain(&s, 1, 4_000), "gain 1.00");
    }

    /// Started in the middle of a song, it is at that place's level from the first moment.
    /// Requirements: RP-145.
    #[test]
    fn a_song_started_in_the_middle_has_the_level_of_that_place() {
        let mut s = sound();
        s.apply(&Audio::Gain { clip: "goals/a".into(), db: Some(-3.0) }, 0);
        s.apply(&Audio::Levels { clip: "goals/a".into(), points: vec![(0, 0.0), (10_000, -10.0)] }, 0);
        s.apply(&Audio::Start { lane: Addr { channel: 1, layer: Some(60) }, clip: "goals/a".into(), from: 5_000, fade_in: 0 }, 0);
        let db = 20.0 * catch_up(&s.device.gains, 1, 10).log10();
        assert!((db + 8.0).abs() < 0.05, "-3 dB of its own and -5 dB of the place: {db}");
    }

    /// Requirements: RP-105.
    #[test]
    fn songs_are_brought_to_the_channels_loudness() {
        let mut s = sound();
        let db = |s: &mut Sound<FakeDevice>, channel, clip: &str| {
            s.apply(&Audio::Start { lane: Addr { channel, layer: Some(60) }, clip: clip.into(), from: 0, fade_in: 0 }, 0);
            format!("{:.1}", 20.0 * s.device.opened.last().unwrap().log10())
        };
        assert_eq!(db(&mut s, 1, "loud"), "0.0", "off until told");
        s.apply(&Audio::Loudness { channel: 1, target: Some(-14.0) }, 0);
        assert_eq!(db(&mut s, 1, "loud"), "-6.0");
        assert_eq!(db(&mut s, 1, "quiet"), "6.0");
        assert_eq!(db(&mut s, 1, "peaky"), "2.0", "no further than its peaks have room, 1 dB under full");
        assert_eq!(db(&mut s, 1, "over"), "0.0", "no room at all: as it is, not lower");
        assert_eq!(db(&mut s, 1, "silent"), "0.0");
        assert_eq!(db(&mut s, 1, "goals/a"), "0.0", "not measured yet");
        assert_eq!(db(&mut s, 2, "loud"), "0.0", "another channel has its own");
        s.apply(&Audio::Loudness { channel: 1, target: None }, 0);
        assert_eq!(db(&mut s, 1, "loud"), "0.0");
    }

    /// A song's own level (#92): on top of the other levels, also while it plays and for Spotify; a raise stops where
    /// the peaks would clip, or at 6 dB when they are not known.
    /// Requirements: RP-108.
    #[test]
    fn a_song_has_its_own_level_and_a_raise_does_not_clip() {
        let mut s = sound();
        let set = |s: &mut Sound<FakeDevice>, clip: &str, db, now| {
            s.apply(&Audio::Gain { clip: clip.into(), db }, now);
            s.step(now);
        };
        set(&mut s, "goals/a", Some(-6.0), 0);
        s.apply(&start(60, "goals/a", 0), 0);
        s.step(0);
        assert_eq!(gain(&s, 1, 100), "gain 0.50");
        set(&mut s, "goals/a", Some(6.0), 200);
        assert_eq!(gain(&s, 1, 350), "gain 1.25", "it moves while it plays, over 300 ms");
        assert_eq!(gain(&s, 1, 600), "gain 2.00");
        set(&mut s, "goals/a", Some(10.0), 600);
        assert_eq!(gain(&s, 1, 1000), "gain 2.00", "peaks not known: 6 dB at most");
        set(&mut s, "goals/a", None, 1000);
        assert_eq!(gain(&s, 1, 1400), "gain 1.00");
        set(&mut s, "goals/b", Some(-6.0), 1400);
        assert_eq!(gain(&s, 1, 1800), "gain 1.00", "another song's level");
        // peaks 10 dB under full: 9 dB of room, 1 dB under full
        set(&mut s, "quiet", Some(10.0), 2000);
        s.apply(&start(50, "quiet", 0), 2000);
        s.step(2000);
        assert_eq!(gain(&s, 2, 2100), "gain 2.82");
        // a Spotify track too, its sound never measured
        set(&mut s, "spotify:track:x", Some(-6.0), 3000);
        s.apply(&start(40, "spotify:track:x", 0), 3000);
        s.step(3000);
        assert_eq!(gain(&s, 3, 3100), "gain 0.50");
    }

    /// Requirements: RP-20.
    #[test]
    fn the_curve_maps_every_level_but_not_a_fade() {
        // SQUARE by default.
        let mut s = Sound::new(FakeDevice::default(), Box::new(Fake));
        s.apply(&start(20, "pause/p", 1000), 0);
        assert_eq!(gain(&s, 1, 500), "gain 0.71", "a fade has its own shape, not the curve");
        s.apply(&Audio::Level { target: channel(), prop: MixerProp::Duck, level: 0.5, ms: 0 }, 1000);
        s.apply(&Audio::Level { target: channel(), prop: MixerProp::MasterVolume, level: 2.0, ms: 0 }, 1000);
        assert_eq!(gain(&s, 1, 1010), "gain 1.00", "0.5² × 2.0²");
        // LOG: the levels' dB add up.
        s.apply(&Audio::Curve { channel: 1, curve: Curve::Log }, 1010);
        s.apply(&Audio::Level { target: channel(), prop: MixerProp::MasterVolume, level: 0.9, ms: 0 }, 1010);
        assert_eq!(gain(&s, 1, 1020), "gain 0.02", "-30 dB and -6 dB");
        s.apply(&Audio::Level { target: channel(), prop: MixerProp::Duck, level: 0.0, ms: 0 }, 1020);
        assert_eq!(gain(&s, 1, 1030), "gain 0.00", "0 is silence");
    }

    /// Requirements: RP-19.
    #[test]
    fn a_start_without_a_fade_is_at_full_gain_after_the_declick() {
        let mut s = sound();
        s.apply(&start(60, "goals/a", 0), 0);
        assert_eq!(gain(&s, 1, 2), "gain 0.59", "5 ms up, not a jump");
        assert_eq!(gain(&s, 1, DECLICK_MS), "gain 1.00");
    }

    /// Requirements: RP-19.
    #[test]
    fn duck_volume_and_master_multiply() {
        let mut s = sound();
        s.apply(&start(20, "pause/p", 0), 0);
        s.apply(&Audio::Level { target: channel(), prop: MixerProp::Duck, level: 0.5, ms: 0 }, 0);
        s.apply(&Audio::Level { target: at(20), prop: MixerProp::Volume, level: 0.5, ms: 0 }, 0);
        s.apply(&Audio::Level { target: channel(), prop: MixerProp::MasterVolume, level: 0.8, ms: 0 }, 0);
        assert_eq!(gain(&s, 1, 10), "gain 0.20");
        // The duck comes back over 1 s.
        s.apply(&Audio::Level { target: channel(), prop: MixerProp::Duck, level: 1.0, ms: 1000 }, 100);
        assert_eq!(gain(&s, 1, 600), "gain 0.30");
        // A lane volume set before its song starts still counts.
        s.apply(&Audio::Level { target: at(60), prop: MixerProp::Volume, level: 0.5, ms: 0 }, 2000);
        s.apply(&start(60, "goals/a", 0), 2000);
        assert_eq!(gain(&s, 2, 2010), "gain 0.40");
        // Another channel is not ducked.
        s.apply(&Audio::Start { lane: Addr { channel: 2, layer: Some(10) }, clip: "sfx/x".into(), from: 0, fade_in: 0 }, 2000);
        assert_eq!(gain(&s, 3, 2010), "gain 1.00");
    }

    #[test]
    fn a_voice_that_starts_during_a_duck_ramp_joins_it_where_it_is() {
        let mut s = sound();
        s.apply(&Audio::Level { target: channel(), prop: MixerProp::Duck, level: 0.0, ms: 1000 }, 0);
        s.apply(&start(60, "goals/a", 0), 500);
        assert_eq!(gain(&s, 1, 510), "gain 0.49");
        assert_eq!(gain(&s, 1, 750), "gain 0.25");
        assert_eq!(gain(&s, 1, 1000), "gain 0.00");
    }

    /// Requirements: RP-02.
    #[test]
    fn a_covered_lane_fades_then_pauses_and_comes_back() {
        let mut s = sound();
        s.apply(&start(20, "pause/p", 0), 0);
        s.apply(&Audio::Pause { lane: at(20), fade: 800 }, 1000);
        s.step(1400);
        assert_eq!(gain(&s, 1, 1400), "gain 0.71", "half way down, still playing");
        s.step(1800);
        assert!(!said(&s, 1, "pause"), "silent, but its ramp may still be on its way out");
        s.step(1800 + GRACE);
        assert!(said(&s, 1, "pause"), "paused once silent");
        last(&s, 1);
        s.step(1900);
        assert!(!said(&s, 1, "pause"), "paused only once");
        s.apply(&Audio::Resume { lane: at(20), fade_in: 800 }, 3000);
        assert!(said(&s, 1, "play"));
        assert_eq!(gain(&s, 1, 3400), "gain 0.71");
    }

    /// Requirements: RP-03.
    #[test]
    fn a_resume_during_the_fade_out_turns_it_round() {
        let mut s = sound();
        s.apply(&start(20, "pause/p", 0), 0);
        s.apply(&Audio::Pause { lane: at(20), fade: 1000 }, 100);
        s.step(600);
        s.apply(&Audio::Resume { lane: at(20), fade_in: 1000 }, 600);
        assert!(!said(&s, 1, "pause") && !said(&s, 1, "play"));
        assert_eq!(gain(&s, 1, 1100), "gain 0.92", "from 0.5 back up, no jump");
    }

    /// #380: a short part with a long FADE, that is faded in, comes up and goes down. Requirements: RP-171.
    #[test]
    fn a_fade_in_goes_on_in_the_songs_own_fade_out() {
        for at_once in [false, true] {
            let mut s = sound();
            s.apply(&start(60, "goals/a", 500), 0);
            if !at_once {
                s.step(0);
                s.step(20);
            }
            s.apply(&Audio::FadeOut { lane: at(60), fade: 3_980 }, 20);
            s.step(20);
            let g: Vec<f32> = [20, 250, 500, 2_000, 3_000, 4_000].map(|t| catch_up(&s.device.gains, 1, t)).into();
            assert!(g[0] < 0.1 && g[1] > 0.3 && g[2] > 0.95 && (0.6..0.8).contains(&g[3]) && g[4] < 0.5 && g[5] < 0.01, "{g:?}");
            // Paused on the way down, it goes down from there; and it comes back whole.
            s.apply(&Audio::Resume { lane: at(60), fade_in: 0 }, 4_000);
            s.step(4_000);
            assert_eq!(gain(&s, 1, 4_100), "gain 1.00");
        }
        // A pause that is pressed in the fade in goes down from where it is.
        let mut s = sound();
        s.apply(&start(60, "goals/a", 500), 0);
        s.step(0);
        s.step(100);
        s.apply(&Audio::Pause { lane: at(60), fade: 3_000 }, 100);
        s.step(100);
        assert!([200, 500, 1_000].iter().all(|t| catch_up(&s.device.gains, 1, *t) < 0.32));
    }

    /// Requirements: RP-11.
    #[test]
    fn a_stopped_song_fades_out_while_the_next_starts() {
        let mut s = sound();
        s.apply(&start(60, "goals/a", 0), 0);
        s.apply(&Audio::Stop { lane: at(60), fade: 1000 }, 100);
        s.apply(&start(60, "goals/b", 0), 100);
        s.step(600);
        assert_eq!((gain(&s, 1, 600), gain(&s, 2, 600)), ("gain 0.71".into(), "gain 1.00".into()));
        s.step(1100 + GRACE);
        assert!(said(&s, 1, "stop") && !said(&s, 2, "stop"));
        // A stop without a fade stops at once.
        s.apply(&Audio::Stop { lane: at(60), fade: 0 }, 2000);
        assert!(said(&s, 2, "stop"));
    }

    /// Requirements: RP-148.
    #[test]
    fn a_hush_ends_the_fades_that_last_longer() {
        let mut s = sound();
        s.apply(&start(20, "a", 0), 0);
        s.apply(&start(60, "b", 0), 0);
        s.apply(&Audio::Stop { lane: at(20), fade: 10_000 }, 100);
        s.apply(&Audio::Stop { lane: at(60), fade: 300 }, 100);
        s.apply(&Audio::Hush { fade: 800 }, 200);
        s.step(400 + GRACE);
        assert!(said(&s, 2, "stop"), "a shorter fade keeps its own time");
        assert!(!said(&s, 1, "stop"));
        s.step(1_000 + GRACE);
        assert!(said(&s, 1, "stop"));
        // Stop now: at once, and a held song that still fades too.
        s.apply(&start(20, "a", 0), 2_000);
        s.apply(&start(60, "b", 0), 2_000);
        s.apply(&Audio::Stop { lane: at(20), fade: 10_000 }, 2_100);
        s.apply(&Audio::Pause { lane: at(60), fade: 10_000 }, 2_100);
        s.apply(&Audio::Hush { fade: 0 }, 2_200);
        assert!(said(&s, 3, "stop") && said(&s, 4, "pause"));
    }

    /// Requirements: RP-138.
    #[test]
    fn where_two_songs_meet_the_fades_begin_then_and_a_stop_before_it_ends_both() {
        let meet = Meet { at: 5_000, from: 700, fade: 1_000, knots: vec![(0, 0), (1_000, 1_000)] };
        let on = |wait: u64| Audio::Match { lane: at(20), clip: "b".into(), after: at(60), wait, meet: meet.clone() };
        let mut s = sound();
        s.apply(&start(60, "a", 0), 0);
        s.step(100);
        assert_eq!(gain(&s, 1, 100), "gain 1.00");
        // The song that goes says that it is 300 ms before: that counts, not what the clock says.
        s.device.heard.lock().unwrap().insert(1, Heard { position: Some(4_700), length: None, ended: false });
        s.apply(&on(400), 1_000);
        s.step(1_290);
        assert_eq!((gain(&s, 1, 1_290), gain(&s, 2, 1_290)), ("gain 1.00".into(), "gain 0.00".into()));
        s.step(1_300);
        s.step(1_800);
        assert_eq!((gain(&s, 1, 1_800), gain(&s, 2, 1_800)), ("gain 0.71".into(), "gain 0.71".into()));
        s.step(2_300);
        s.step(2_300 + GRACE);
        assert_eq!((said(&s, 1, "stop"), gain(&s, 2, 2_300 + GRACE)), (true, "gain 1.00".into()));
        // Stopped before they met: both are over.
        let mut s = sound();
        s.apply(&start(60, "a", 0), 0);
        s.apply(&on(400), 1_000);
        s.apply(&Audio::Stop { lane: at(20), fade: 0 }, 1_100);
        s.step(1_200);
        assert!(said(&s, 1, "stop") && said(&s, 2, "stop"));
    }

    /// Requirements: RP-17.
    #[test]
    fn a_song_that_cannot_play_is_reported() {
        let mut s = sound();
        s.device.bad.push(PathBuf::from("/media/goals/bad.wav"));
        let r = s.apply(&start(60, "missing/x", 0), 0);
        assert!(matches!(&r[..], [Report::Failed { lane, take: 1, error }] if *lane == at(60) && error.contains("no such file")), "{r:?}");
        let r = s.apply(&start(60, "goals/bad", 0), 0);
        assert!(matches!(&r[..], [Report::Failed { error, .. }] if error.contains("decoded")), "{r:?}");
        // With no output, a good file is no failure: the hub replays it when the output is back.
        s.device.none = true;
        assert!(s.apply(&start(60, "goals/a", 0), 0).is_empty());
    }

    /// Requirements: RP-77.
    #[test]
    fn an_output_is_named_by_its_id_or_its_description_and_a_bad_name_lists_the_outputs() {
        let found = [
            Found { id: "alsa_output.usb-Focusrite_Scarlett_2i2_USB-00.analog-stereo".into(), description: "Scarlett 2i2 USB".into() },
            Found { id: "bluez_output.00_11_22_33_44_55.1".into(), description: "JBL Charge 5".into() },
        ];
        assert_eq!(resolve("default", &found).unwrap(), "default");
        assert_eq!(resolve("bluez_output.00_11_22_33_44_55.1", &found).unwrap(), "bluez_output.00_11_22_33_44_55.1");
        assert_eq!(resolve("scarlett 2i2 usb", &found).unwrap(), found[0].id, "the description is kept as the stable id");
        assert_eq!(resolve("alsa_output.usb-Other", &found).unwrap(), "alsa_output.usb-Other", "an id not plugged in now is missing, not an error");
        let e = resolve("Scarlet 2i2", &found).unwrap_err();
        assert!(e.contains("\"Scarlet 2i2\"") && e.contains("bluez_output.00_11_22_33_44_55.1  (JBL Charge 5)"), "{e}");
        assert!(resolve("Speaker", &[]).unwrap_err().contains("none"));
    }

    fn health(output: Output) -> Health {
        Health { output, error: (output != Output::Ok).then(|| "gone".into()), name: Some("Scarlett 2i2 USB".into()) }
    }

    /// Requirements: RP-42.
    #[test]
    fn a_lost_output_drops_the_voices_and_is_reported() {
        let mut s = sound();
        s.apply(&start(60, "goals/a", 0), 0);
        let lost = health(Output::Lost);
        s.device.health = vec![(1, 1, lost.clone())];
        assert_eq!(s.step(10), [Report::Output { channel: 1, output: 1, health: lost }]);
        last(&s, 1);
        s.step(20);
        assert_eq!(last(&s, 1), "", "the voice is gone");
    }

    /// Requirements: RP-72, RP-74.
    #[test]
    fn the_voices_play_on_while_one_output_of_the_channel_is_ok() {
        let mut s = sound();
        s.device.health = vec![(1, 1, health(Output::Ok)), (1, 2, health(Output::Ok)), (2, 1, health(Output::Ok))];
        s.step(0);
        s.apply(&start(60, "goals/a", 0), 0);
        s.apply(&Audio::Start { lane: Addr { channel: 2, layer: Some(10) }, clip: "sfx/x".into(), from: 0, fade_in: 0 }, 0);
        // Output 1 of channel 1 goes: each output is reported on its own, and the voice plays on (on output 2).
        s.device.health = vec![(1, 1, health(Output::Lost))];
        assert_eq!(s.step(10), [Report::Output { channel: 1, output: 1, health: health(Output::Lost) }]);
        s.apply(&Audio::Pause { lane: at(60), fade: 0 }, 20);
        s.step(20 + GRACE);
        assert!(said(&s, 1, "pause"), "the voice is still there");
        // Its last output goes too: channel 1's voices go, channel 2's play on.
        s.device.health = vec![(1, 2, health(Output::Lost))];
        s.step(100);
        last(&s, 1);
        s.apply(&Audio::Resume { lane: at(60), fade_in: 0 }, 200);
        s.apply(&Audio::Stop { lane: Addr { channel: 2, layer: Some(10) }, fade: 0 }, 200);
        assert!(!said(&s, 1, "play") && said(&s, 2, "stop"), "channel 1's voice is gone, channel 2's is not");
    }

    /// Requirements: RP-73, RP-75.
    #[test]
    fn mute_and_the_test_tone_go_to_the_device() {
        let mut s = sound();
        s.apply(&Audio::Mute { channel: 1, output: 2, muted: false }, 0);
        s.apply(&Audio::Test { channel: 2, output: None }, 0);
        assert!(said(&s, 0, "mute 1 2 false") && said(&s, 0, "test 2 None"));
    }

    /// Requirements: RP-127.
    #[test]
    fn the_headphones_mix_is_as_loud_all_the_way_and_follows_their_level() {
        let mut s = sound();
        let set = |prop, level| Audio::Level { target: Addr { channel: 9, layer: None }, prop, level, ms: 0 };
        for (level, is) in [(0.0, "1.00 0.00"), (0.5, "0.71 0.71"), (1.0, "0.00 1.00"), (0.5, "0.71 0.71")] {
            s.apply(&set(MixerProp::Blend, level), 0);
            assert!(said(&s, 0, &format!("blend 9 {is}")), "{level}");
        }
        s.apply(&set(MixerProp::MasterVolume, 0.5), 0); // SQUARE: a quarter
        assert!(said(&s, 0, "blend 9 0.71 0.18"));
    }

    /// Requirements: RP-133.
    #[test]
    fn a_lanes_voices_hear_that_it_is_in_the_headphones() {
        let mut s = sound();
        let pfl = |on| Audio::Pfl { lane: at(60), on };
        s.apply(&pfl(true), 0);
        // the song that starts later, and the one that takes over
        s.apply(&start(60, "goals/a", 0), 0);
        assert!(said(&s, 1, "pfl true"));
        s.apply(&start(60, "goals/b", 0), 100);
        assert!(said(&s, 2, "pfl true"));
        s.apply(&pfl(false), 200);
        assert!(said(&s, 2, "pfl false"));
        s.apply(&start(20, "goals/a", 0), 300);
        assert!(!said(&s, 3, "pfl true") && !said(&s, 3, "pfl false"), "another lane");
    }

    /// Requirements: RP-39.
    #[test]
    fn the_playing_lanes_positions_and_real_lengths_go_back() {
        let mut s = sound();
        s.apply(&start(60, "goals/a", 0), 0);
        s.device.heard.lock().unwrap().insert(1, Heard { position: Some(240), length: Some(93_000), ended: false });
        assert_eq!(s.step(250), [Report::Position { lane: at(60), take: 1, ms: 240, length: Some(93_000) }]);
        assert!(s.step(300).is_empty(), "every REPORT ms");
        // A paused song says nothing; the next song in the lane is take 2.
        s.apply(&Audio::Pause { lane: at(60), fade: 0 }, 400);
        assert!(s.step(600).is_empty());
        s.apply(&start(60, "goals/b", 0), 700);
        s.device.heard.lock().unwrap().insert(2, Heard { position: Some(0), length: None, ended: false });
        assert_eq!(s.step(900), [Report::Position { lane: at(60), take: 2, ms: 0, length: None }]);
    }

    #[test]
    fn a_song_whose_sound_ran_out_is_reported_once() {
        let mut s = sound();
        s.apply(&start(60, "goals/a", 0), 0);
        s.device.heard.lock().unwrap().insert(1, Heard { position: Some(93_000), length: Some(93_000), ended: true });
        assert_eq!(s.step(93_010), [Report::Ended { lane: at(60), take: 1 }]);
        assert!(s.step(93_500).is_empty(), "once");
    }

    #[test]
    fn the_folder_finds_the_first_file_and_stays_inside() {
        let dir = std::env::temp_dir().join(format!("ovcp-folder-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("goals")).unwrap();
        std::fs::write(dir.join("goals/a.wav"), b"").unwrap();
        std::fs::write(dir.join("goals/a.flac"), b"").unwrap();
        let f = Folder(dir.clone());
        assert_eq!(f.path("goals/a"), Some(dir.join("goals/a.flac")));
        assert_eq!(f.path("goals/b"), None);
        assert_eq!(f.path("../goals/a"), None);
        assert_eq!(f.path("/etc/passwd"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    const SA: &str = "spotify:track:a";
    const SB: &str = "spotify:track:b";

    /// Requirements: RP-53.
    #[test]
    fn a_spotify_track_waits_for_the_one_that_fades_out() {
        let mut s = sound();
        s.apply(&start(20, SA, 0), 0);
        assert!(said(&s, 1, &format!("open {SA} 0")));
        // The dip: lane 20 fades out over 500 ms, then lane 60's track takes the player.
        s.apply(&Audio::Pause { lane: at(20), fade: 500 }, 1000);
        s.apply(&Audio::Start { lane: at(60), clip: SB.into(), from: 0, fade_in: 500 }, 1000);
        s.step(1250);
        assert_eq!(s.device.voices, 1, "not yet: lane 20 still sounds");
        s.step(1500);
        assert!(said(&s, 1, "pause") && said(&s, 2, &format!("open {SB} 0")));
        assert_eq!(gain(&s, 2, 1750), "gain 0.71", "then it fades in");
        // When lane 60 ends, lane 20 comes back (its voice loads its track again where it was).
        s.apply(&Audio::Stop { lane: at(60), fade: 0 }, 3000);
        s.apply(&Audio::Resume { lane: at(20), fade_in: 800 }, 3000);
        assert!(said(&s, 1, "play"));
    }

    /// Requirements: RP-186.
    #[test]
    fn with_a_spotify_that_takes_two_seconds_there_is_no_gap() {
        use crate::core::{ClipInfo, Core};
        let mut s = sound();
        s.device.slow = 2_000;
        let mut c: Core = crate::script::standard();
        c.slow = Some(|_| true);
        for n in ["pause", SA, SB] {
            c.media.insert(n.into(), ClipInfo { length: 200_000, ..Default::default() });
        }
        // From the press on, 10 ms at a time, as the server does it: when each voice was told to go, and at last that it goes.
        let mut go = |s: &mut Sound<FakeDevice>, line: &str, from: u64, to: u64| {
            let cmd = crate::line::parse(line).cmd.unwrap();
            let mut audio = c.apply(&cmd, from).unwrap().1.audio;
            let mut at = None;
            for now in (from..to).step_by(10) {
                let mut reports = s.step(now);
                for a in std::mem::take(&mut audio) {
                    reports.extend(s.apply(&a, now));
                }
                for r in reports {
                    if let Report::Sounds { lane, clip } = r {
                        at = Some(now);
                        audio.extend(c.sounds(lane, &clip, now).audio);
                    }
                }
            }
            at
        };
        assert_eq!(go(&mut s, "LANE SET 1-20 RESUME ON", 0, 10), None);
        go(&mut s, "PLAY 1-20 pause", 10, 1_000);
        s.device.log.lock().unwrap().clear();
        let at = go(&mut s, &format!("PLAY 1-60 {SB}"), 1_000, 2_900);
        assert_eq!(at, None);
        assert_eq!((gain(&s, 1, 2_900).as_str(), s.device.voices), ("gain 1.00", 1), "1.9 s after the press: as loud as before");
        // it sounds
        let r = s.step(3_000);
        assert!(matches!(&r[..], [Report::Sounds { lane, clip }, ..] if *lane == self::at(60) && clip == SB), "{r:?}");
        for a in c.sounds(self::at(60), SB, 3_000).audio {
            s.apply(&a, 3_000);
        }
        assert_eq!(s.device.voices, 2);
        assert!(said(&s, 2, &format!("open {SB} 0")) && !said(&s, 1, "pause"), "the break music fades out from now");
        s.step(3_900);
        assert!(said(&s, 1, "pause"));
    }

    /// Requirements: RP-186.
    #[test]
    fn a_spotify_song_over_another_takes_its_place_at_once_and_gives_it_back() {
        let mut s = sound();
        s.apply(&start(20, SA, 0), 0);
        s.apply(&Audio::Ready { lane: at(60), song: Some((SB.into(), 0)) }, 1_000);
        assert!(!said(&s, 1, "pause"));
        // Not after all: the first loads again where it was.
        s.apply(&Audio::Ready { lane: at(60), song: None }, 1_500);
        assert!(said(&s, 1, "play"));
        s.apply(&Audio::Ready { lane: at(60), song: Some((SB.into(), 0)) }, 2_000);
        s.apply(&Audio::Pause { lane: at(20), fade: 500 }, 2_500);
        s.apply(&Audio::Start { lane: at(60), clip: SB.into(), from: 0, fade_in: 500 }, 2_500);
        assert!(said(&s, 1, "pause") && said(&s, 2, &format!("open {SB} 0")), "no fade between them: the player has gone over");
    }

    /// Requirements: RP-53.
    #[test]
    fn a_spotify_resume_waits_too() {
        let mut s = sound();
        s.apply(&start(20, SA, 0), 0);
        s.apply(&Audio::Pause { lane: at(20), fade: 0 }, 0);
        s.apply(&start(60, SB, 0), 100);
        s.apply(&Audio::Stop { lane: at(60), fade: 1000 }, 1000);
        s.apply(&Audio::Resume { lane: at(20), fade_in: 800 }, 1000);
        last(&s, 1);
        s.step(1500);
        assert!(!said(&s, 1, "play"), "lane 60 still fades out");
        s.step(2000);
        assert!(said(&s, 1, "play") && said(&s, 2, "stop"));
    }

    /// Requirements: RP-54.
    #[test]
    fn the_hot_cue_loads_when_no_spotify_track_sounds() {
        let mut s = sound();
        s.apply(&start(20, SA, 0), 0);
        s.apply(&Audio::Cue { lane: at(60), clip: SB.into(), from: 24_000 }, 0);
        assert!(!said(&s, 0, &format!("cue {SB} 24000")), "lane 20's track has the player");
        s.apply(&Audio::Stop { lane: at(20), fade: 0 }, 1000);
        assert!(said(&s, 0, &format!("cue {SB} 24000")));
        last(&s, 0);
        s.step(1100);
        assert!(!said(&s, 0, &format!("cue {SB} 24000")), "loaded once");
        s.apply(&Audio::Start { lane: at(60), clip: SB.into(), from: 24_000, fade_in: 0 }, 2000);
        s.apply(&Audio::Stop { lane: at(60), fade: 0 }, 3000);
        assert!(!said(&s, 0, &format!("cue {SB} 24000")), "a cue starts once");
    }

    /// Requirements: RP-54.
    #[test]
    fn a_start_point_that_moves_loads_the_hot_cue_once_it_stays() {
        let mut s = sound();
        let cue = |from| Audio::Cue { lane: at(60), clip: SB.into(), from };
        s.apply(&cue(24_000), 0);
        assert!(said(&s, 0, &format!("cue {SB} 24000")), "a new cue at once");
        for i in 1..=20 {
            s.apply(&cue(24_000 - i * 500), i * 150);
            s.step(i * 150 + 100);
        }
        assert!(!s.device.log.lock().unwrap().iter().any(|(_, w)| w.starts_with("cue") && !w.ends_with(" 24000")), "none while it moves");
        s.step(3000 + SETTLE);
        s.step(3100 + SETTLE);
        let cues = s.device.log.lock().unwrap().iter().filter(|(_, w)| w.starts_with("cue")).count();
        assert!(said(&s, 0, &format!("cue {SB} 14000")) && cues == 2, "only the last");
    }

    /// Requirements: RP-55.
    #[test]
    fn a_spotify_track_that_cannot_play_is_reported() {
        let mut s = sound();
        let r = s.apply(&start(60, "spotify:track:bad", 0), 0);
        assert!(matches!(&r[..], [Report::Failed { lane, error, .. }] if *lane == at(60) && error.contains("refused")), "{r:?}");
        // Without Spotify in the device, every Spotify track fails.
        struct NoSpotify;
        impl Device for NoSpotify {
            fn open(&mut self, _: u32, _: &Path, _: u64, _: f32) -> Result<Option<Box<dyn Voice>>, String> {
                Ok(None)
            }
            fn check(&mut self, _: u64) -> Vec<(u32, usize, Health)> {
                Vec::new()
            }
        }
        let r = Sound::new(NoSpotify, Box::new(Fake)).apply(&start(60, SA, 0), 0);
        assert!(matches!(&r[..], [Report::Failed { error, .. }] if error.contains("no Spotify")), "{r:?}");
    }

    // The gain, sample by sample.

    fn levels(curve: Curve, fade: Move) -> Levels {
        Levels {
            curve,
            shape: Shape::Smooth,
            fade,
            volume: Move::at(1.0),
            duck: Move::at(1.0),
            master: Move::at(1.0),
            song: Move::at(1.0),
            rise: (Move::at(1.0), Shape::Smooth),
            turned: false,
        }
    }
    /// The lane's volume moves, the song sounds: the curve alone.
    fn volume(curve: Curve, volume: Move) -> Levels {
        Levels { volume, ..levels(curve, Move::at(1.0)) }
    }
    fn frames(g: &mut Gain, n: usize) -> Vec<f32> {
        (0..n).map(|_| g.frame()).collect()
    }

    #[test]
    fn a_ramp_moves_every_frame_by_the_same_step() {
        let mut g = Gain::default();
        assert_eq!(g.frame(), 0.0, "silent before its levels");
        g.set(&volume(Curve::Linear, Move { from: 0.0, to: 1.0, ms: 1000 }), 48_000);
        let v = frames(&mut g, 48_100);
        assert_eq!(v[0], 0.0);
        assert!((v[24_000] - 0.5).abs() < 1e-4);
        assert_eq!(v[48_000], 1.0);
        let steps: Vec<f32> = v.windows(2).map(|w| w[1] - w[0]).take(48_000).collect();
        let (lo, hi) = steps.iter().fold((f32::MAX, f32::MIN), |(lo, hi), d| (lo.min(*d), hi.max(*d)));
        assert!(lo > 0.0 && hi - lo < 1e-6, "no steps: every frame moves by 1/48000 ({lo} to {hi})");
    }

    /// Requirements: RP-19.
    #[test]
    fn a_crossfade_keeps_its_loudness_whatever_the_curve() {
        for curve in [Curve::Linear, Curve::Square, Curve::Log] {
            let (mut out, mut into) = (Gain::default(), Gain::default());
            out.set(&levels(curve, Move { from: 1.0, to: 0.0, ms: 1000 }), 1000);
            into.set(&levels(curve, Move { from: 0.0, to: 1.0, ms: 1000 }), 1000);
            for (i, (a, b)) in frames(&mut out, 1001).iter().zip(frames(&mut into, 1001)).enumerate() {
                assert!((a * a + b * b - 1.0).abs() < 1e-5, "{curve:?}, frame {i}: {a} and {b}");
            }
        }
    }

    #[test]
    fn a_linear_fade_is_a_straight_line_and_a_new_shape_goes_on_from_the_same_gain() {
        let mut g = Gain::default();
        let linear = |fade| Levels { shape: Shape::Linear, ..levels(Curve::Square, fade) };
        g.set(&linear(Move { from: 0.0, to: 1.0, ms: 1000 }), 1000);
        let v = frames(&mut g, 501);
        assert!((v[250] - 0.25).abs() < 1e-5 && (v[500] - 0.5).abs() < 1e-5);
        g.set(&levels(Curve::Square, Move { from: 0.0, to: 0.0, ms: 1000 }), 1000);
        let v = frames(&mut g, 2);
        assert!((v[0] - 0.5).abs() < 5e-3, "no jump: {}", v[0]);
    }

    #[test]
    fn with_cut_the_next_song_is_at_full_at_once_while_the_last_fades() {
        let mut s = sound();
        s.apply(&start(20, "pause/p", 0), 0);
        s.apply(&Audio::Shape(Shape::Cut), 1_000);
        s.apply(&Audio::Stop { lane: at(20), fade: 1_000 }, 1_000);
        s.apply(&start(60, "goals/a", 1_000), 1_000);
        s.apply(&Audio::Shape(Shape::Smooth), 1_000);
        assert_eq!(gain(&s, 2, 1_000 + DECLICK_MS), "gain 1.00");
        assert_eq!(gain(&s, 1, 1_500), "gain 0.71", "smoothly");
        // Only what was told in between has the shape.
        s.apply(&start(60, "goals/b", 1_000), 3_000);
        assert_eq!(gain(&s, 3, 3_500), "gain 0.71");
        s.apply(&Audio::Shape(Shape::Linear), 5_000);
        s.apply(&Audio::Stop { lane: at(60), fade: 1_000 }, 5_000);
        s.apply(&Audio::Shape(Shape::Smooth), 5_000);
        assert_eq!(gain(&s, 3, 5_500), "gain 0.50");
    }

    #[test]
    fn the_curve_maps_the_level_of_every_frame() {
        let mut g = Gain::default();
        g.set(&volume(Curve::Square, Move { from: 0.0, to: 1.0, ms: 1000 }), 1000);
        let v = frames(&mut g, 1001);
        assert!((v[500] - 0.25).abs() < 1e-6 && (v[100] - 0.01).abs() < 1e-6);
        // LOG: even in dB, so each frame's step down is the same number of dB.
        g.set(&volume(Curve::Log, Move { from: 1.0, to: 0.5, ms: 500 }), 1000);
        let v = frames(&mut g, 500);
        let db: Vec<f64> = v.windows(2).map(|w| 20.0 * (w[1] as f64 / w[0] as f64).log10()).collect();
        assert!(db.iter().all(|d| (d - db[0]).abs() < 1e-3), "{} … {}", db[0], db[db.len() - 1]);
        assert!((db.iter().sum::<f64>() + 30.0).abs() < 0.1, "0.5 is -30 dB");
    }

    #[test]
    fn the_levels_gains_multiply_and_each_moves_on_its_own() {
        let mut g = Gain::default();
        let l = Levels {
            curve: Curve::Linear,
            shape: Shape::Smooth,
            fade: Move::at(1.0),
            volume: Move::at(0.5),
            duck: Move { from: 1.0, to: 0.5, ms: 100 },
            master: Move::at(0.8),
            song: Move::at(1.0),
            rise: (Move::at(1.0), Shape::Smooth),
            turned: false,
        };
        g.set(&l, 1000);
        let v = frames(&mut g, 200);
        assert!((v[0] - 0.4).abs() < 1e-6 && (v[50] - 0.3).abs() < 1e-6 && (v[150] - 0.2).abs() < 1e-6, "{} {} {}", v[0], v[50], v[150]);
    }

    #[test]
    fn new_targets_turn_a_ramp_round_from_where_it_is() {
        let mut g = Gain::default();
        g.set(&volume(Curve::Linear, Move { from: 0.0, to: 1.0, ms: 1000 }), 1000);
        frames(&mut g, 600);
        // The `from` is only for a voice's first levels: a later move starts where the gain is.
        g.set(&volume(Curve::Linear, Move { from: 0.9, to: 0.0, ms: 600 }), 1000);
        let v = frames(&mut g, 601);
        assert!((v[0] - 0.6).abs() < 1e-6 && (v[300] - 0.3).abs() < 1e-6 && v[600] == 0.0, "{} {}", v[0], v[300]);
    }

    #[test]
    fn a_change_at_once_moves_over_the_declick() {
        let mut g = Gain::default();
        g.set(&volume(Curve::Linear, Move::at(1.0)), 1000);
        g.set(&volume(Curve::Linear, Move { from: 1.0, to: 0.0, ms: 0 }), 1000);
        let v = frames(&mut g, 7);
        assert_eq!(v[..6].iter().map(|x| (x * 10.0).round() / 10.0).collect::<Vec<_>>(), [1.0, 0.8, 0.6, 0.4, 0.2, 0.0]);
    }

    /// Requirements: RP-108 (#160): a renamed song keeps its level, the one that plays too.
    #[test]
    fn a_renamed_song_keeps_its_own_level() {
        let mut s = sound();
        s.apply(&Audio::Gain { clip: "quiet".into(), db: Some(-20.0) }, 0);
        s.apply(&start(60, "quiet", 0), 0);
        s.apply(&Audio::Rename { clip: "quiet".into(), to: "slow".into() }, 100);
        assert_eq!(gain(&s, 1, 1_000), "gain 0.10", "nothing is heard of it");
        s.apply(&start(50, "slow", 0), 1_000);
        assert_eq!(gain(&s, 2, 1_100), "gain 0.10");
        s.apply(&Audio::Gain { clip: "slow".into(), db: None }, 2_000);
        assert_eq!((gain(&s, 1, 3_000), gain(&s, 2, 3_000)), ("gain 1.00".into(), "gain 1.00".into()));
    }
}
