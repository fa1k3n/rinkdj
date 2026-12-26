//! What the rules tell the sound edge to do (#460). The core decides; an edge plays.

use crate::grid::Meet;
use crate::line::{Addr, MixerProp};
use crate::words::{Anchors, Curve, Shape};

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
