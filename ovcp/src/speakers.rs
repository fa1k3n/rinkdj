//! The real sound output (feature `sound`): each channel's mix on each of its outputs (#58).
//!
//! A voice is decoded once. Its samples, with the voice's gain ([`Mixed`]), go through a [`Tee`] to one [`Leg`]
//! per output of its channel: each leg is a source on that output's stream, so every output plays the same voices,
//! and an output that is lost takes only its own legs with it. A leg of a muted output plays silence (it pulls the
//! samples as the others do), so the device stays open and in step, and unmuting it makes the song heard there from
//! where it is. Each output has its own clock: the output that asks first moves the voice on and the others take
//! the same samples from their queue, a little later; a queue holds half a second at most.
//!
//! The devices come from a [`Backend`]: the sound server's (cpal's PulseAudio host, which lists the sinks of
//! PipeWire or PulseAudio by name, Bluetooth speakers included; ALSA's when there is no sound server) in the server,
//! a fake in the tests. Channels on the same device share its one stream and are mixed there, each with its own
//! master volume and duck (in its voices' gain). An output whose device is not there is `missing`, one that goes
//! away `lost` (its stream says so, or the device is no longer in the list, looked at every [`LIST`] ms); both are
//! tried again every [`RETRY`] ms. When an output is back, the voices of its channel that still play (on another
//! output) get a leg on it, from where they are.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ovdj_names::{Message, msg};
use ovdj_stretch::{Knot, Warp};
use rodio::{ChannelCount, Decoder, Sample, SampleRate, Source};

use crate::desks::{DeskStream, Desks};
use crate::grid::Meet;
use crate::line::PFL;
use crate::mic::{Among, Mic, Mouth};
use crate::sound::{DECLICK_MS, Device, Found, Gain, Health, Heard, Hearing, Levels, Output, Place, Voice, file_problem};
use crate::spectrum::{self, Ear};
use crate::words::Shape;

/// How long between tries when a device is not there, ms.
pub const RETRY: u64 = 2_000;
/// How often the devices are listed, to see one go that its stream does not tell of, ms.
pub const LIST: u64 = 500;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Between a voice and its source on an output's thread.
#[derive(Default)]
pub struct Ctl {
    /// New levels for the source to take.
    levels: Mutex<Option<Levels>>,
    /// The time played, in ns (frames over the rate).
    played: AtomicU64,
    /// The source ran out: its song played to the end.
    ended: AtomicBool,
    /// Not counting until the first sound (a Spotify voice after a start or a resume).
    gate: AtomicBool,
}

impl Ctl {
    pub fn set(&self, l: &Levels) {
        *lock(&self.levels) = Some(*l);
    }
    /// The ms played.
    pub fn played(&self) -> u64 {
        self.played.load(Ordering::Relaxed) / 1_000_000
    }
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }
    /// Count again only from the next sound.
    pub fn gate(&self) {
        self.gate.store(true, Ordering::Relaxed);
    }
}

/// Quieter than this is no sound yet, for the gate (−80 dBFS).
const SOUND: Sample = 1e-4;
/// How often, in frames, the source looks for new levels.
const POLL: u16 = 32;

/// A source with its voice's gain applied to every sample ([`Gain`]), counting the time it played.
pub struct Mixed<S> {
    inner: S,
    ctl: Arc<Ctl>,
    gain: Gain,
    /// This frame's gains, and how many of its samples are still to come.
    g: f32,
    before: f32,
    left: u16,
    poll: u16,
    played: u64,
}

impl<S: Source> Mixed<S> {
    pub fn new(inner: S, ctl: Arc<Ctl>) -> Mixed<S> {
        Mixed { inner, ctl, gain: Gain::default(), g: 0.0, before: 0.0, left: 0, poll: 0, played: 0 }
    }
}

/// A sample of a voice: after its faders, as the arena hears it, and before them.
type Both = (Sample, Sample);

/// What a [`Tee`] takes its samples from.
pub trait Feed: Source {
    fn both(&mut self) -> Option<Both>;
}

impl<S: Source> Iterator for Mixed<S> {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        self.both().map(|x| x.0)
    }
}

impl<S: Source> Feed for Mixed<S> {
    fn both(&mut self) -> Option<Both> {
        let Some(x) = self.inner.next() else {
            self.ctl.ended.store(true, Ordering::Relaxed);
            return None;
        };
        if self.left == 0 {
            // A new frame.
            let rate = self.inner.sample_rate().get();
            if self.poll == 0 {
                self.poll = POLL;
                if let Ok(mut l) = self.ctl.levels.try_lock() {
                    if let Some(l) = l.take() {
                        self.gain.set(&l, rate);
                    }
                }
            }
            self.poll -= 1;
            self.before = self.gain.before();
            self.g = self.gain.frame();
            self.left = self.inner.channels().get();
            if self.ctl.gate.load(Ordering::Relaxed) && x.abs() > SOUND {
                self.ctl.gate.store(false, Ordering::Relaxed);
            }
            if !self.ctl.gate.load(Ordering::Relaxed) {
                self.played += 1_000_000_000 / rate as u64;
                self.ctl.played.store(self.played, Ordering::Relaxed);
            }
        }
        self.left -= 1;
        Some((x * self.g, x * self.before))
    }
}

impl<S: Source> Source for Mixed<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }
    fn channels(&self) -> ChannelCount {
        self.inner.channels()
    }
    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

/// The song a [`Splice`] goes on with.
struct Follow {
    src: Box<dyn Source + Send>,
    /// The frame of the splice where the song before is over; None: where its file ends.
    at: Option<u64>,
    /// The frames of the crossfade before that; 0 is a cut.
    fade: u64,
    shape: Shape,
    /// It starts inside its file, so its first moment is ramped up.
    inside: bool,
}

/// Between a file's voice and its [`Splice`].
#[derive(Default)]
struct SpliceCtl {
    /// What it goes on with, to take; `Some(None)` calls it off.
    next: Mutex<Option<Option<Follow>>>,
    /// The frame at which it went on, plus one; 0: it did not since it was asked.
    switched: AtomicU64,
    /// The frames it gave.
    given: Arc<AtomicU64>,
}

/// One file after another, each starting at the exact sample (#98): a cut, or a crossfade with the same loudness all through.
struct Splice {
    cur: Box<dyn Source + Send>,
    channels: ChannelCount,
    rate: SampleRate,
    ctl: Arc<SpliceCtl>,
    next: Option<Follow>,
    /// The song before, in the crossfade.
    old: Option<Box<dyn Source + Send>>,
    /// The ramp up of `cur`: the frames done and in all; `old` goes down by it.
    ramp: (u64, u64),
    /// The crossfade's.
    shape: Shape,
    frames: u64,
    poll: u16,
    buf: Vec<Sample>,
    i: usize,
}

impl Splice {
    /// A song cut in its middle is ramped so that it does not click, ms: out before the cut, and in after it, short enough to
    /// keep the attack of a beat.
    const OUT_MS: u64 = 3;
    const IN_MS: u64 = 1;

    fn new(cur: Box<dyn Source + Send>, ctl: Arc<SpliceCtl>) -> Splice {
        let (channels, rate) = (cur.channels(), cur.sample_rate());
        Splice { cur, channels, rate, ctl, next: None, old: None, ramp: (0, 0), shape: Shape::Smooth, frames: 0, poll: 0, buf: Vec::new(), i: 0 }
    }

    fn go_on(&mut self, n: Follow) {
        let old = std::mem::replace(&mut self.cur, n.src);
        self.old = (n.fade > 0).then_some(old);
        self.shape = n.shape;
        self.ramp = (
            0,
            if n.fade > 0 {
                n.fade
            } else if n.inside {
                Self::IN_MS * self.rate.get() as u64 / 1000
            } else {
                0
            },
        );
        self.ctl.switched.store(self.frames + 1, Ordering::Release);
    }

    /// The next frame, in `buf`; false at the end.
    fn frame(&mut self) -> bool {
        if self.poll == 0 {
            self.poll = POLL;
            if let Ok(mut n) = self.ctl.next.try_lock() {
                if let Some(n) = n.take() {
                    self.next = n;
                }
            }
        }
        self.poll -= 1;
        if self.next.as_ref().is_some_and(|n| n.at.is_some_and(|at| self.frames + n.fade >= at)) {
            let n = self.next.take().expect("next");
            self.go_on(n);
        }
        let ch = self.channels.get() as usize;
        self.i = 0;
        loop {
            self.buf.clear();
            self.buf.extend(self.cur.by_ref().take(ch));
            if self.buf.len() == ch {
                break;
            }
            // Its file is over: the next one goes on in the same frame.
            let Some(mut n) = self.next.take() else {
                self.buf.clear();
                return false;
            };
            n.fade = 0;
            self.go_on(n);
        }
        if let Some(Follow { at: Some(at), fade: 0, .. }) = self.next {
            let out = (Self::OUT_MS * self.rate.get() as u64 / 1000).max(1);
            let left = at - self.frames;
            if left < out {
                self.buf.iter_mut().for_each(|x| *x *= left as f32 / out as f32);
            }
        }
        let (done, all) = self.ramp;
        if done < all {
            let t = done as f64 / all as f64;
            let up = match self.old {
                // At full at once, but for the click.
                Some(_) if self.shape == Shape::Cut => done as f64 / (Self::IN_MS * self.rate.get() as u64 / 1000).max(1) as f64,
                Some(_) => self.shape.gain(t),
                None => t,
            }
            .min(1.0) as f32;
            self.buf.iter_mut().for_each(|x| *x *= up);
            if let Some(old) = &mut self.old {
                let down = self.shape.gain(1.0 - t) as f32;
                self.buf.iter_mut().for_each(|x| *x += old.next().unwrap_or(0.0) * down);
            }
            self.ramp.0 += 1;
        } else {
            self.old = None;
        }
        self.frames += 1;
        self.ctl.given.store(self.frames, Ordering::Relaxed);
        true
    }
}

impl Iterator for Splice {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        if self.i >= self.buf.len() && !self.frame() {
            return None;
        }
        self.i += 1;
        Some(self.buf[self.i - 1])
    }
}

impl Source for Splice {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        self.channels
    }
    fn sample_rate(&self) -> SampleRate {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// What a [`Gate`] tells of itself.
#[derive(Default)]
struct GateCtl {
    /// The frames of silence it gave, less those of the song that it left out.
    waited: AtomicI64,
    open: AtomicBool,
}

/// A song that comes in on another's beat (#220): silence until that song's voice is there, then the song, to the frame. Both
/// voices are taken 64 frames at a time, so that is how exact it is.
struct Gate<I> {
    song: I,
    channels: ChannelCount,
    rate: SampleRate,
    /// What it waits for; None: nothing.
    place: Option<Place>,
    ctl: Arc<GateCtl>,
    /// It waits no longer than this many frames: the other song may be gone.
    patience: u64,
    waited: u64,
    /// The samples of silence left of this frame.
    left: u16,
}

impl<I: Iterator<Item = Sample>> Gate<I> {
    /// How late it may be told and still fall in where the song would be by then, ms. Later than that it starts from its beat.
    const LATE_MS: u64 = 500;

    fn ready(&mut self) -> bool {
        let Some(p) = &self.place else { return true };
        let given = p.given.load(Ordering::Relaxed);
        if given >= p.at {
            let late = (given - p.at) * u64::from(self.rate.get()) / u64::from(p.rate);
            if late <= Self::LATE_MS * u64::from(self.rate.get()) / 1000 {
                self.song.by_ref().take(late as usize * self.channels.get() as usize).for_each(drop);
                self.ctl.waited.fetch_sub(late as i64, Ordering::Relaxed);
            }
            return true;
        }
        self.waited >= self.patience
    }
}

impl<I: Iterator<Item = Sample>> Iterator for Gate<I> {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        if self.left == 0 && !self.ctl.open.load(Ordering::Relaxed) {
            if self.ready() {
                self.ctl.open.store(true, Ordering::Release);
            } else {
                self.waited += 1;
                self.ctl.waited.fetch_add(1, Ordering::Relaxed);
                self.left = self.channels.get();
            }
        }
        if self.left > 0 {
            self.left -= 1;
            return Some(0.0);
        }
        self.song.next()
    }
}

impl<I: Iterator<Item = Sample>> Source for Gate<I> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        self.channels
    }
    fn sample_rate(&self) -> SampleRate {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Both sides (all channels) of a song to one: the mean of each frame (`mono = true`, for a PA with one input).
pub struct Mono<S> {
    inner: S,
}

impl<S: Source> Mono<S> {
    pub fn new(inner: S) -> Mono<S> {
        Mono { inner }
    }
}

impl<S: Source> Iterator for Mono<S> {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        let n = self.inner.channels().get();
        let mut sum = 0.0;
        for _ in 0..n {
            sum += self.inner.next()?;
        }
        Some(sum / n as Sample)
    }
}

impl<S: Source> Source for Mono<S> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(1).expect("one")
    }
    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

/// Frames taken from the voice at a time.
const CHUNK: usize = 64;

/// One voice's samples to each of its legs: whichever leg asks first takes them from the voice, and every leg
/// gets the same in its own queue.
pub struct Tee {
    inner: Mutex<TeeIn>,
    channels: ChannelCount,
    rate: SampleRate,
    /// What goes out, for the screens to draw.
    ear: Mutex<Ear>,
}

struct TeeIn {
    src: Box<dyn Feed + Send>,
    /// A queue per leg; `None` once the leg is gone.
    queues: Vec<Option<VecDeque<Both>>>,
    ended: bool,
}

impl Tee {
    pub fn new(src: Box<dyn Feed + Send>) -> Arc<Tee> {
        let (channels, rate) = (src.channels(), src.sample_rate());
        Arc::new(Tee { inner: Mutex::new(TeeIn { src, queues: Vec::new(), ended: false }), channels, rate, ear: Mutex::new(Ear::new(rate.get())) })
    }

    /// A queue for a new leg: it gets the samples from now.
    fn join(&self) -> usize {
        let mut t = lock(&self.inner);
        t.queues.push(Some(VecDeque::new()));
        t.queues.len() - 1
    }

    fn leave(&self, i: usize) {
        if let Some(q) = lock(&self.inner).queues.get_mut(i) {
            *q = None;
        }
    }

    /// How many samples wait for leg `i`, and whether the voice is over.
    fn waits(&self, i: usize) -> (usize, bool) {
        let t = lock(&self.inner);
        (t.queues.get(i).and_then(|q| q.as_ref()).map_or(0, |q| q.len()), t.ended)
    }

    /// Up to `n` of the samples that wait for leg `i`: the voice is not asked for more.
    fn follow(&self, i: usize, n: usize, out: &mut VecDeque<Both>) {
        if let Some(Some(q)) = lock(&self.inner).queues.get_mut(i) {
            let n = n.min(q.len());
            out.extend(q.drain(..n));
        }
    }

    /// Leaves out the `n` oldest that wait for leg `i`.
    fn skip(&self, i: usize, n: usize) {
        let ch = self.channels.get() as usize;
        if let Some(Some(q)) = lock(&self.inner).queues.get_mut(i) {
            let n = n.min(q.len()) / ch * ch;
            q.drain(..n);
        }
    }

    /// Up to `n` samples (whole frames) for leg `i`; none when the voice is over and the queue empty.
    fn take(&self, i: usize, n: usize, out: &mut VecDeque<Both>) {
        let ch = self.channels.get() as usize;
        // At most half a second waits for a leg that is behind (or stalled): the oldest frames go.
        let cap = (self.rate.get() as usize / 2).max(CHUNK) * ch;
        let mut t = lock(&self.inner);
        let TeeIn { src, queues, ended } = &mut *t;
        while !*ended && queues.get(i).and_then(|q| q.as_ref()).is_some_and(|q| q.len() < n) {
            let mut frames = Vec::with_capacity(CHUNK * ch);
            'pull: for _ in 0..CHUNK {
                for _ in 0..ch {
                    match src.both() {
                        Some(x) => frames.push(x),
                        None => {
                            *ended = true;
                            break 'pull;
                        }
                    }
                }
            }
            frames.truncate(frames.len() - frames.len() % ch);
            // what the arena hears
            lock(&self.ear).write(&frames.iter().map(|x| x.0).collect::<Vec<_>>(), ch);
            for q in queues.iter_mut().flatten() {
                q.extend(&frames);
                if q.len() > cap {
                    let over = q.len() - cap;
                    q.drain(..over.div_ceil(ch) * ch);
                }
            }
        }
        if let Some(Some(q)) = queues.get_mut(i) {
            let n = n.min(q.len());
            out.extend(q.drain(..n));
        }
    }
}

/// A voice on one output: its samples from the [`Tee`], silent while the output is muted. Muting and unmuting
/// move over [`DECLICK_MS`].
pub struct Leg {
    tee: Arc<Tee>,
    i: usize,
    mute: Arc<AtomicBool>,
    /// How loud it is while not muted; None: as the voice.
    level: Option<Arc<Knob>>,
    local: VecDeque<Both>,
    g: f32,
    step: f32,
    left: u16,
}

impl Leg {
    /// A leg on the tee; `fade_in`: it joins a voice that plays, so it comes up from silence.
    pub fn new(tee: Arc<Tee>, mute: Arc<AtomicBool>, fade_in: bool) -> Leg {
        let i = tee.join();
        let g = if fade_in || mute.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
        let step = 1.0 / (tee.rate.get() as f32 * DECLICK_MS as f32 / 1000.0).max(1.0);
        Leg { tee, i, mute, level: None, local: VecDeque::new(), g, step, left: 0 }
    }

    /// At a level of its output's own: what is listened to in the headphones.
    fn at(mut self, level: Option<Arc<Knob>>) -> Leg {
        self.g = self.g.min(level.as_ref().map_or(1.0, |l| l.get()));
        self.level = level;
        self
    }
}

impl Drop for Leg {
    fn drop(&mut self) {
        self.tee.leave(self.i);
    }
}

impl Iterator for Leg {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        if self.local.is_empty() {
            self.tee.take(self.i, CHUNK * self.tee.channels.get() as usize, &mut self.local);
        }
        let (x, _) = self.local.pop_front()?;
        if self.left == 0 {
            self.left = self.tee.channels.get();
            let to = if self.mute.load(Ordering::Relaxed) { 0.0 } else { self.level.as_ref().map_or(1.0, |l| l.get()) };
            self.g = if self.g < to { (self.g + self.step).min(to) } else { (self.g - self.step).max(to) };
        }
        self.left -= 1;
        Some(x * self.g)
    }
}

impl Source for Leg {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        self.tee.channels
    }
    fn sample_rate(&self) -> SampleRate {
        self.tee.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// A level that its legs move to.
struct Knob(AtomicU32);

impl Knob {
    fn new(x: f32) -> Arc<Knob> {
        Arc::new(Knob(AtomicU32::new(x.to_bits())))
    }
    fn set(&self, x: f32) {
        self.0.store(x.to_bits(), Ordering::Relaxed);
    }
    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// A song of the arena in the headphones: as much of it as is mixed in (`MIXER PFL BLEND`), and with PFL on its lane also what
/// it is before its fader. Both from one place in the song, so that they are one sound and no echo. It takes what the arena's legs have pulled from the voice and never pulls
/// itself, so it cannot move the arena's song, whatever its own clock does. It stays `lag` behind: without that, an output
/// that reads in larger pieces than this one would leave it dry between them. Dry, it waits until there is `lag` again, twice
/// as much as before; too far behind (its clock is the slower one), it leaves some out. Both under a short ramp.
struct Follower {
    tee: Arc<Tee>,
    i: usize,
    mute: Arc<AtomicBool>,
    /// How much of the arena is in the headphones.
    arena: Arc<Knob>,
    /// With PFL on its lane ([`Legs::pfl`]), how much of what is listened to.
    own: Arc<Knob>,
    pfl: Arc<AtomicBool>,
    local: VecDeque<Both>,
    /// How far behind it is, in samples, and at most.
    lag: usize,
    most: usize,
    state: Follows,
    last: Vec<Both>,
    /// How loud the two are now.
    g: [f32; 2],
    step: f32,
    left: u16,
}

#[derive(Clone, Copy, PartialEq)]
enum Follows {
    /// Until there is `lag` to play.
    Waits,
    Plays,
    /// Going silent, to leave out what is too old.
    Skips,
}

impl Follower {
    /// How far behind the arena, ms, at first; at most four times that.
    const LAG: usize = 60;

    /// The same for outputs that are given `buffer` samples at a time (#279): 60 ms goes with the usual 2048, and the arena's
    /// pieces are what it has to last between. Never under 15, as threads are late now and then.
    fn lag(buffer: Option<u32>) -> usize {
        buffer.map_or(Self::LAG, |n| (n as usize * Self::LAG / 2048).clamp(15, 240))
    }

    fn new(legs: &Legs, mute: Arc<AtomicBool>, phones: &Phones) -> Follower {
        let (tee, pfl, arena, own) = (legs.tee.clone(), legs.pfl.clone(), phones.arena.clone(), phones.own.clone());
        let (i, ch, rate) = (tee.join(), tee.channels.get() as usize, tee.rate.get());
        let step = 1.0 / (rate as f32 * DECLICK_MS as f32 / 1000.0).max(1.0);
        let lag = phones.lag * rate as usize / 1000 * ch;
        Follower {
            tee,
            i,
            mute,
            arena,
            own,
            pfl,
            local: VecDeque::new(),
            lag,
            most: lag * 4,
            state: Follows::Waits,
            last: vec![(0.0, 0.0); ch],
            g: [0.0; 2],
            step,
            left: 0,
        }
    }

    /// The next samples to `local`; false when the voice is over.
    fn fill(&mut self) -> bool {
        let ch = self.tee.channels.get() as usize;
        let (has, ended) = self.tee.waits(self.i);
        if self.state == Follows::Skips && self.g == [0.0; 2] {
            self.tee.skip(self.i, has.saturating_sub(self.lag));
            self.state = Follows::Plays;
        }
        match self.state {
            Follows::Waits if has >= self.lag || (ended && has > 0) => self.state = Follows::Plays,
            Follows::Plays if has == 0 && !ended => {
                self.state = Follows::Waits;
                self.lag = (self.lag * 2).min(self.most);
            }
            Follows::Plays if has > self.lag * 2 => self.state = Follows::Skips,
            _ => {}
        }
        if self.state == Follows::Waits {
            if ended {
                return false;
            }
            // from where it was to silence, not at once
            for _ in 0..CHUNK {
                self.last.iter_mut().for_each(|x| *x = (x.0 * 0.95, x.1 * 0.95));
                self.local.extend(&self.last);
            }
            return true;
        }
        self.tee.follow(self.i, CHUNK * ch, &mut self.local);
        if self.local.len() >= ch {
            let from = self.local.len() - ch;
            self.last.iter_mut().zip(self.local.range(from..)).for_each(|(l, x)| *l = *x);
        }
        !self.local.is_empty()
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.tee.leave(self.i);
    }
}

impl Iterator for Follower {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        if self.local.is_empty() && !self.fill() {
            return None;
        }
        let x = self.local.pop_front()?;
        if self.left == 0 {
            self.left = self.tee.channels.get();
            let heard = self.state == Follows::Plays && !self.mute.load(Ordering::Relaxed);
            let own = if self.pfl.load(Ordering::Relaxed) { self.own.get() } else { 0.0 };
            for (g, to) in self.g.iter_mut().zip([self.arena.get(), own]) {
                let to = if heard { to } else { 0.0 };
                *g = if *g < to { (*g + self.step).min(to) } else { (*g - self.step).max(to) };
            }
        }
        self.left -= 1;
        Some(x.0 * self.g[0] + x.1 * self.g[1])
    }
}

impl Source for Follower {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        self.tee.channels
    }
    fn sample_rate(&self) -> SampleRate {
        self.tee.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// The test tone (`MIXER ch TEST`): 440 Hz at −12 dBFS for 1.5 s, in and out over 20 ms.
pub struct Tone {
    n: u32,
}

impl Tone {
    pub const RATE: u32 = 48_000;
    pub const MS: u32 = 1_500;
    pub fn new() -> Tone {
        Tone { n: 0 }
    }
}

impl Default for Tone {
    fn default() -> Self {
        Tone::new()
    }
}

impl Iterator for Tone {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        let total = Tone::RATE * Tone::MS / 1000;
        if self.n >= total {
            return None;
        }
        let ramp = (Tone::RATE / 50) as f32;
        let edge = (self.n.min(total - self.n) as f32 / ramp).min(1.0);
        let t = self.n as f32 / Tone::RATE as f32;
        self.n += 1;
        Some(0.25 * edge * (2.0 * std::f32::consts::PI * 440.0 * t).sin())
    }
}

impl Source for Tone {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(1).expect("one")
    }
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(Tone::RATE).expect("a rate")
    }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_millis(Tone::MS as u64))
    }
}

/// An alert's chime (#414): two soft notes, a third apart, at −20 dBFS, that ring out.
#[derive(Default)]
pub struct Chime {
    n: u32,
}

impl Chime {
    pub const MS: u32 = 1_200;
}

impl Iterator for Chime {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        if self.n >= Tone::RATE * Chime::MS / 1000 {
            return None;
        }
        let t = self.n as f32 / Tone::RATE as f32;
        self.n += 1;
        let note = |hz: f32, from: f32| {
            let t = t - from;
            if t < 0.0 { 0.0 } else { (t / 0.01).min(1.0) * (-t * 5.0).exp() * (2.0 * std::f32::consts::PI * hz * t).sin() }
        };
        let out = ((Chime::MS as f32 / 1000.0 - t) / 0.05).min(1.0);
        Some(0.1 * out * (note(659.3, 0.0) + note(784.0, 0.18)))
    }
}

impl Source for Chime {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(1).expect("one")
    }
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(Tone::RATE).expect("a rate")
    }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_millis(Chime::MS as u64))
    }
}

/// Where the output devices come from.
pub trait Backend {
    /// The output devices there are now.
    fn list(&mut self) -> Result<Vec<Found>, String>;
    /// A stream on a device (`None`: the system's default), and the device's description. The error is words for
    /// the operator.
    fn open(&mut self, id: Option<&str>) -> Result<(Box<dyn Stream>, String), String>;
    /// The speaker's voice on the device, through a stream of its own with a short buffer, until what this gives is dropped.
    fn speak(&mut self, _id: Option<&str>, _mouth: Arc<Mouth>) -> Result<Box<dyn std::any::Any>, String> {
        Err("no second stream".into())
    }
}

/// An open output stream: sources added to it are mixed.
pub trait Stream {
    /// Play a source here, paused until told.
    fn add(&self, src: Box<dyn Source + Send>) -> Box<dyn Play>;
    /// Why the device went away, once it did.
    fn gone(&self) -> Option<String>;
    /// How many times the sound had a gap, as the next samples came too late (#279).
    fn dropouts(&self) -> u32 {
        0
    }
}

/// A source on a stream.
pub trait Play {
    fn play(&self);
    fn pause(&self);
    fn stop(&self);
}

/// One voice on the outputs of its channel: a leg per output, all paused, played and stopped together. A voice
/// waits, paused, for its first levels, so the song starts at the gain it should. It stays on the sound thread.
struct Legs {
    tee: Arc<Tee>,
    ctl: Arc<Ctl>,
    legs: Mutex<Vec<(usize, Box<dyn Play>)>>,
    /// (it had its first levels, it should play)
    run: Mutex<(bool, bool)>,
    /// In the headphones as well, before its fader.
    pfl: Arc<AtomicBool>,
    /// Never over the network: Spotify, whose rules do not let its sound be passed on.
    here: bool,
}

impl Legs {
    fn new(src: Box<dyn Source + Send>, ctl: Arc<Ctl>, here: bool) -> Rc<Legs> {
        let tee = Tee::new(Box::new(Mixed::new(src, ctl.clone())));
        Rc::new(Legs { tee, ctl, legs: Mutex::default(), run: Mutex::new((false, true)), pfl: Arc::default(), here })
    }
    /// A leg on device `dev`'s stream.
    fn add(&self, dev: usize, stream: &dyn Stream, leg: impl Source + Send + 'static) {
        let p = stream.add(Box::new(leg));
        if *lock(&self.run) == (true, true) {
            p.play();
        }
        lock(&self.legs).push((dev, p));
    }
    fn drop_dev(&self, dev: usize) {
        lock(&self.legs).retain(|(d, _)| *d != dev);
    }
    fn each(&self, f: impl Fn(&dyn Play)) {
        lock(&self.legs).iter().for_each(|(_, p)| f(p.as_ref()));
    }
    fn levels(&self, l: &Levels) {
        self.ctl.set(l);
        let mut run = lock(&self.run);
        if !std::mem::replace(&mut run.0, true) && run.1 {
            self.each(|p| p.play());
        }
    }
    fn pause(&self) {
        lock(&self.run).1 = false;
        self.each(|p| p.pause());
    }
    fn play(&self) {
        let mut run = lock(&self.run);
        run.1 = true;
        if run.0 {
            self.each(|p| p.play());
        }
    }
    fn stop(&self) {
        self.each(|p| p.stop());
    }
}

/// A file.
struct FileVoice {
    legs: Rc<Legs>,
    splice: Arc<SpliceCtl>,
    channels: ChannelCount,
    rate: SampleRate,
    from: u64,
    length: Option<u64>,
    /// The frame of the splice at which this file started.
    base: u64,
    /// Where the file told ahead starts, and its length.
    next: Option<(u64, Option<u64>)>,
    /// It came in on another song's beat.
    bent: Option<Bent>,
}

/// How a song that came in on another's beat goes.
struct Bent {
    gate: Arc<GateCtl>,
    /// How many frames further the song is than what was heard of it.
    ahead: Arc<AtomicI64>,
    /// Where in the song it has its own tempo again, ms, and how far ahead it is from there on.
    own_from: u64,
    own: i64,
}

impl FileVoice {
    fn frames(&self, ms: u64) -> u64 {
        ms * u64::from(self.rate.get()) / 1000
    }

    /// The frame of the splice that has the song at `ms`; None while it does not go at its own tempo there.
    fn frame_of(&self, ms: u64) -> Option<u64> {
        let at = self.base + self.frames(ms.saturating_sub(self.from));
        match &self.bent {
            None => Some(at),
            Some(b) if ms < b.own_from || !b.gate.open.load(Ordering::Acquire) => None,
            Some(b) => Some((at as i64 + b.gate.waited.load(Ordering::Relaxed) - b.own).max(0) as u64),
        }
    }
}

/// A file's sound from `from` ms, and its length.
fn open_file(path: &Path, from: u64) -> Result<(Decoder<std::io::BufReader<std::fs::File>>, Option<u64>), String> {
    open_at(path, |_| Duration::from_millis(from))
}

/// A file's sound from where `from` says, given its sound's frames a second, and its length.
fn open_at(path: &Path, from: impl Fn(&dyn Source) -> Duration) -> Result<(Decoder<std::io::BufReader<std::fs::File>>, Option<u64>), String> {
    let file = std::fs::File::open(path).map_err(|e| file_problem(&e))?;
    let mut dec = Decoder::try_from(file).map_err(|e| format!("could not be played: the file cannot be decoded ({e})"))?;
    let length = dec.total_duration().map(|d| d.as_millis() as u64);
    let from = from(&dec);
    if !from.is_zero() {
        if let Err(e) = dec.try_seek(from) {
            eprintln!("sound: {}: cannot seek to {} ms: {e}", path.display(), from.as_millis());
        }
    }
    Ok((dec, length))
}

impl Voice for FileVoice {
    fn levels(&mut self, l: &Levels) {
        self.legs.levels(l);
    }
    fn pause(&mut self) {
        self.legs.pause();
    }
    fn play(&mut self) {
        self.legs.play();
    }
    fn stop(&mut self) {
        self.legs.stop();
    }
    fn pfl(&mut self, on: bool) {
        self.legs.pfl.store(on, Ordering::Relaxed);
    }
    fn heard(&self) -> Heard {
        let frames = self.legs.ctl.played.load(Ordering::Relaxed) / (1_000_000_000 / self.rate.get() as u64);
        let mut frames = frames.saturating_sub(self.base) as i64;
        if let Some(b) = &self.bent {
            frames = (frames - b.gate.waited.load(Ordering::Relaxed)).max(0) + b.ahead.load(Ordering::Relaxed);
        }
        let ms = frames.max(0) as u64 * 1000 / self.rate.get() as u64;
        Heard { position: Some(self.from + ms), length: self.length, ended: self.legs.ctl.ended() }
    }
    fn follow(&mut self, next: Option<(&Path, u64, f32)>, at: Option<u64>, (fade, shape): (u64, Shape)) -> Result<bool, String> {
        let at = match at {
            Some(ms) if next.is_some() => match self.frame_of(ms) {
                Some(f) => Some(f),
                None => return Ok(false), // still at another song's tempo there
            },
            _ => None,
        };
        let (told, next) = match next {
            None => (None, None),
            Some((path, from, gain)) => {
                let (dec, length) = open_file(path, from)?;
                let dec = dec.amplify(gain);
                let same = dec.channels() == self.channels && dec.sample_rate() == self.rate;
                let src: Box<dyn Source + Send> =
                    if same { Box::new(dec) } else { Box::new(rodio::source::UniformSourceIterator::new(dec, self.channels, self.rate)) };
                (Some(Follow { src, at, fade: self.frames(fade), shape, inside: from > 0 }), Some((from, length)))
            }
        };
        self.next = next;
        *lock(&self.splice.next) = Some(told);
        Ok(true)
    }
    fn switched(&mut self) -> bool {
        let at = self.splice.switched.swap(0, Ordering::Acquire);
        if at == 0 {
            return false;
        }
        self.base = at - 1;
        self.bent = None;
        if let Some((from, length)) = self.next.take() {
            (self.from, self.length) = (from, length);
        }
        true
    }
    fn place(&self, ms: u64) -> Option<Place> {
        Some(Place { given: self.splice.given.clone(), at: self.frame_of(ms)?, rate: self.rate.get() })
    }
}

impl Drop for FileVoice {
    fn drop(&mut self) {
        self.legs.stop();
    }
}

/// A Spotify track: the tapped sound of Spotify's player, while this voice has the player. It keeps where it
/// is (from the samples played, counted from the first sound after each start or resume, so the player's
/// delay is not counted), so that it can load its track again there when another voice took the player. Its
/// sound goes to every output of its channel, as a file's does.
#[cfg(feature = "spotify")]
struct SpotifyVoice {
    legs: Rc<Legs>,
    sp: Arc<spotify::Spotify>,
    uri: String,
    take: u64,
    from: u64,
}

#[cfg(feature = "spotify")]
impl SpotifyVoice {
    fn position(&self) -> u64 {
        self.from + self.legs.ctl.played()
    }
}

#[cfg(feature = "spotify")]
impl Voice for SpotifyVoice {
    fn levels(&mut self, l: &Levels) {
        self.legs.levels(l);
    }
    fn pause(&mut self) {
        self.legs.pause();
        self.sp.pause_take(self.take);
    }
    fn play(&mut self) {
        match self.sp.resume_take(self.take, &self.uri, self.position()) {
            Ok(n) => self.take = n,
            Err(e) => eprintln!("sound: {} {e}", self.uri),
        }
        self.legs.ctl.gate();
        self.legs.play();
    }
    fn stop(&mut self) {
        self.legs.stop();
        self.sp.stop_take(self.take);
    }
    fn pfl(&mut self, on: bool) {
        self.legs.pfl.store(on, Ordering::Relaxed);
    }
    fn heard(&self) -> Heard {
        Heard { position: Some(self.position()), length: None, ended: false }
    }
}

#[cfg(feature = "spotify")]
impl Drop for SpotifyVoice {
    fn drop(&mut self) {
        self.legs.stop();
        self.sp.stop_take(self.take);
    }
}

/// A channel's outputs, as `default.toml` has them: the device ids (`default`, or as [`crate::sound::resolve`]
/// gives them) and whether each starts muted.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub channel: u32,
    pub outputs: Vec<(String, bool)>,
    pub mono: bool,
}

/// A device, opened once for every output on it.
struct Dev {
    id: String,
    stream: Option<Box<dyn Stream>>,
    output: Output,
    error: Option<Message>,
    name: Option<String>,
    tried: Option<u64>,
    /// The gaps it had that were told of, of the stream it has now.
    gaps: u32,
}

/// The id of the desks' output ([`crate::desks`], `{ network = "desks" }`): no device of the sound server has it.
pub const DESKS: &str = "(desks)";

impl Dev {
    fn new(id: &str) -> Dev {
        Dev { id: id.into(), stream: None, output: Output::Missing, error: None, name: None, tried: None, gaps: 0 }
    }
    /// Its stream, for a voice that may be heard on it.
    fn for_voice(&self, here: bool) -> Option<&dyn Stream> {
        self.stream.as_deref().filter(|_| !(here && self.id == DESKS))
    }
}

/// An output of a channel.
struct Out {
    dev: usize,
    mute: Arc<AtomicBool>,
    told: Option<Health>,
}

/// The two sides of the headphones' blend.
struct Phones {
    /// What is listened to.
    own: Arc<Knob>,
    /// What the arena hears.
    arena: Arc<Knob>,
    /// How far behind the arena, ms ([`Follower::lag`]).
    lag: usize,
}

/// The outputs of every channel.
pub struct Speakers<B: Backend> {
    backend: B,
    devs: Vec<Dev>,
    outs: BTreeMap<(u32, usize), Out>,
    mono: Vec<u32>,
    phones: Option<Phones>,
    /// The desks that listen over the network, when that is served.
    desks: Option<Arc<Desks>>,
    /// The speaker's voice (#158), and what plays it, by device.
    mic: Arc<Mic>,
    speaks: HashMap<usize, Speak>,
    /// The channel it goes to, at what level.
    talks: Option<(u32, f32)>,
    /// What still goes silent, and until when.
    falls: Vec<(u64, Box<dyn std::any::Any>)>,
    /// Each channel's voices, to give them a leg on an output that is back.
    voices: HashMap<u32, Vec<Weak<Legs>>>,
    /// Each channel's last 3 s of loudness, a look at a time (#109).
    short: HashMap<u32, VecDeque<f32>>,
    /// Test tones that sound, and until when.
    tones: Vec<(u64, Box<dyn Play>)>,
    listed: Option<u64>,
    now: u64,
    /// Spotify's player, whose sound is one more source (feature `spotify`).
    #[cfg(feature = "spotify")]
    spotify: Option<Arc<spotify::Spotify>>,
}

impl<B: Backend> Speakers<B> {
    pub fn new(backend: B, routes: &[Route]) -> Speakers<B> {
        let mut devs: Vec<Dev> = Vec::new();
        let mut outs = BTreeMap::new();
        for r in routes {
            for (n, (id, muted)) in r.outputs.iter().enumerate() {
                let dev = devs.iter().position(|d| d.id == *id).unwrap_or_else(|| {
                    devs.push(Dev::new(id));
                    devs.len() - 1
                });
                outs.insert((r.channel, n + 1), Out { dev, mute: Arc::new(AtomicBool::new(*muted)), told: None });
            }
        }
        Speakers {
            backend,
            devs,
            outs,
            mono: routes.iter().filter(|r| r.mono).map(|r| r.channel).collect(),
            phones: routes.iter().any(|r| r.channel == PFL).then(|| Phones { own: Knob::new(1.0), arena: Knob::new(0.0), lag: Follower::LAG }),
            desks: None,
            mic: Arc::default(),
            speaks: HashMap::new(),
            talks: None,
            falls: Vec::new(),
            voices: HashMap::new(),
            short: HashMap::new(),
            tones: Vec::new(),
            listed: None,
            now: 0,
            #[cfg(feature = "spotify")]
            spotify: None,
        }
    }

    /// With outputs that are given `buffer` samples at a time: the headphones are as close to the arena as that lets them.
    pub fn with_buffer(mut self, buffer: Option<u32>) -> Speakers<B> {
        if let Some(p) = &mut self.phones {
            p.lag = Follower::lag(buffer);
        }
        self
    }

    /// With the desks, for the output that is them, if there is one: open while one listens.
    pub fn with_desks(mut self, desks: Arc<Desks>) -> Speakers<B> {
        for d in self.devs.iter_mut().filter(|d| d.id == DESKS) {
            (d.output, d.name) = (Output::Off, Some("Desks on the network".into()));
        }
        self.desks = Some(desks);
        self
    }

    /// With the speaker's voice from `mic`.
    pub fn with_mic(mut self, mic: Arc<Mic>) -> Speakers<B> {
        self.mic = mic;
        self
    }

    /// A short stream for the voice on each output of the arena that has none, once a desk with a microphone is there.
    fn mouths(&mut self) {
        if !self.mic.wanted() {
            return;
        }
        for d in 0..self.devs.len() {
            let arena = self.outs.iter().any(|((c, _), o)| o.dev == d && *c != PFL);
            if !arena || self.devs[d].stream.is_none() || self.speaks.contains_key(&d) {
                continue;
            }
            let (mouth, id) = (Arc::new(Mouth::default()), self.devs[d].id.clone());
            let id = (id != "default").then_some(id.as_str());
            // the desks have one stream, so it is among the music there
            let play = if self.devs[d].id == DESKS { Err(String::new()) } else { self.backend.speak(id, mouth.clone()) };
            if let Some(e) = play.as_ref().err().filter(|e| !e.is_empty()) {
                eprintln!("sound: a voice on {} would go among the music, and be later for it: {e}", self.devs[d].id);
            }
            self.speaks.insert(d, Speak { mouth, short: play.is_ok(), play: play.ok(), on: false });
            self.speak(d);
        }
    }

    /// The speaker's voice on device `d`, when it is one of its channel's and someone talks.
    fn speak(&mut self, d: usize) {
        let Some((channel, level)) = self.talks else { return };
        let Some(o) = self.outs.range((channel, 0)..=(channel, usize::MAX)).map(|(_, o)| o).find(|o| o.dev == d) else { return };
        let (Some(stream), Some(s)) = (&self.devs[d].stream, self.speaks.get_mut(&d)) else { return };
        self.mic.open(&s.mouth, o.mute.clone(), level);
        s.on = true;
        if !s.short {
            let p = stream.add(Box::new(Among::new(s.mouth.clone())));
            p.play();
            s.play = Some(Box::new(p));
        }
    }

    /// With Spotify tracks played through `sp`.
    #[cfg(feature = "spotify")]
    pub fn with_spotify(mut self, sp: Arc<spotify::Spotify>) -> Speakers<B> {
        self.spotify = Some(sp);
        self
    }

    /// A voice on every output of the channel that is open now; `None` when none is.
    /// `here`: not over the network.
    fn voice(&mut self, channel: u32, src: Box<dyn Source + Send>, ctl: Arc<Ctl>, here: bool) -> Option<Rc<Legs>> {
        let src: Box<dyn Source + Send> = if self.mono.contains(&channel) { Box::new(Mono::new(src)) } else { src };
        let legs = Legs::new(src, ctl, here);
        let own = self.phones.as_ref().filter(|_| channel == PFL).map(|p| p.own.clone());
        for (_, o) in self.outs.range((channel, 0)..=(channel, usize::MAX)) {
            if let Some(s) = self.devs[o.dev].for_voice(here) {
                legs.add(o.dev, s, Leg::new(legs.tee.clone(), o.mute.clone(), false).at(own.clone()));
            }
        }
        // the headphones are no output of the arena: without one of its own there is no voice
        if lock(&legs.legs).is_empty() {
            return None;
        }
        if let Some(p) = self.phones.as_ref().filter(|_| channel != PFL) {
            for (_, o) in self.outs.range((PFL, 0)..=(PFL, usize::MAX)) {
                if let Some(s) = self.devs[o.dev].for_voice(here) {
                    legs.add(o.dev, s, Follower::new(&legs, o.mute.clone(), p));
                }
            }
        }
        let list = self.voices.entry(channel).or_default();
        list.retain(|w| w.strong_count() > 0);
        list.push(Rc::downgrade(&legs));
        Some(legs)
    }

    /// Device `d` is open: the voices of its channels that play on get a leg on it, from where they are.
    fn dev_up(&mut self, d: usize) {
        let Some(stream) = &self.devs[d].stream else { return };
        let may = |l: &Rc<Legs>| self.devs[d].for_voice(l.here).is_some();
        for ((c, _), o) in self.outs.iter().filter(|(_, o)| o.dev == d) {
            let phones = self.phones.as_ref().filter(|_| *c == PFL);
            for legs in self.voices.get(c).into_iter().flatten().filter_map(Weak::upgrade).filter(may) {
                legs.add(d, stream.as_ref(), Leg::new(legs.tee.clone(), o.mute.clone(), true).at(phones.map(|p| p.own.clone())));
            }
            let Some(p) = phones else { continue };
            for legs in self.voices.iter().filter(|(v, _)| *v != c).flat_map(|(_, v)| v).filter_map(Weak::upgrade).filter(may) {
                legs.add(d, stream.as_ref(), Follower::new(&legs, o.mute.clone(), p));
            }
        }
    }

    fn dev_down(&mut self, d: usize, why: Message) {
        let mic = self.mic.clone();
        if let Some(s) = self.speaks.remove(&d) {
            mic.close(&s.mouth);
        }
        let dev = &mut self.devs[d];
        dev.stream = None;
        dev.output = Output::Lost;
        dev.error = Some(why);
        dev.tried = Some(self.now);
        for legs in self.voices.values().flatten().filter_map(Weak::upgrade) {
            legs.drop_dev(d);
        }
    }
}

impl<B: Backend> Device for Speakers<B> {
    fn open(&mut self, channel: u32, path: &Path, from: u64, gain: f32) -> Result<Option<Box<dyn Voice>>, String> {
        // The file is checked even without a device, so a missing file shows before the match.
        let (dec, length) = open_file(path, from)?;
        let (channels, rate, splice) = (dec.channels(), dec.sample_rate(), Arc::<SpliceCtl>::default());
        let src = Splice::new(Box::new(dec.amplify(gain)), splice.clone());
        let Some(legs) = self.voice(channel, Box::new(src), Arc::default(), false) else { return Ok(None) };
        Ok(Some(Box::new(FileVoice { legs, splice, channels, rate, from, length, base: 0, next: None, bent: None })))
    }

    fn open_on_beat(
        &mut self,
        channel: u32,
        path: &Path,
        meet: &Meet,
        gain: f32,
        place: Option<Place>,
        wait: u64,
    ) -> Result<Option<Box<dyn Voice>>, String> {
        // A little before it comes in: the stretching needs that for a clean start.
        let at = |d: &dyn Source| meet.from * u64::from(d.sample_rate().get()) / 1000;
        let before =
            |d: &dyn Source| Warp::<Decoder<std::io::BufReader<std::fs::File>>>::before(d.channels().get(), d.sample_rate().get()).min(at(d));
        let (dec, length) = open_at(path, |d| Duration::from_secs_f64((at(d) - before(d)) as f64 / f64::from(d.sample_rate().get())))?;
        let (channels, rate, lead) = (dec.channels(), dec.sample_rate(), before(&dec));
        let frames = |ms: u32| u64::from(ms) * u64::from(rate.get()) / 1000;
        let knots: Vec<Knot> = meet.knots.iter().map(|(heard, song)| Knot { heard: frames(*heard), song: frames(*song) }).collect();
        let own = knots.last().map_or(0, |k| k.song as i64 - k.heard as i64);
        let song = Warp::new(dec.amplify(gain), channels.get(), rate.get(), lead, knots);
        let (ahead, gate) = (song.ahead(), Arc::<GateCtl>::default());
        let patience = (wait + 300) * u64::from(rate.get()) / 1000;
        let song = Gate { song, channels, rate, place, ctl: gate.clone(), patience, waited: 0, left: 0 };
        let splice = Arc::<SpliceCtl>::default();
        let src = Splice::new(Box::new(song), splice.clone());
        let Some(legs) = self.voice(channel, Box::new(src), Arc::default(), false) else { return Ok(None) };
        let bent = Some(Bent { gate, ahead, own_from: meet.own_from(), own });
        Ok(Some(Box::new(FileVoice { legs, splice, channels, rate, from: meet.from, length, base: 0, next: None, bent })))
    }

    #[cfg(feature = "spotify")]
    fn open_spotify(&mut self, channel: u32, uri: &str, from: u64) -> Result<Option<Box<dyn Voice>>, String> {
        let Some(sp) = self.spotify.clone() else { return Err("could not be played: this server plays no Spotify".into()) };
        let up = |here| self.outs.iter().any(|((c, _), o)| *c == channel && self.devs[o.dev].for_voice(here).is_some());
        if !up(true) {
            return if up(false) { Err("is not played over the network: Spotify does not allow it".into()) } else { Ok(None) };
        }
        let take = sp.take(uri, from)?;
        let ctl = Arc::new(Ctl::default());
        ctl.gate();
        let legs = self.voice(channel, Box::new(spotify::PcmSource::new(sp.pcm())), ctl, true).expect("an output is open");
        // Spotify's sound is not measured (#109, its rules)
        lock(&legs.tee.ear).measured = false;
        Ok(Some(Box::new(SpotifyVoice { legs, sp, uri: uri.to_string(), take, from })))
    }

    #[cfg(feature = "spotify")]
    fn cue_spotify(&mut self, uri: &str, from: u64) {
        if let Some(sp) = &self.spotify {
            sp.cue(uri, from);
        }
    }

    #[cfg(feature = "spotify")]
    fn ready_spotify(&mut self, channel: u32, uri: &str, from: u64) -> Result<(), String> {
        let Some(sp) = &self.spotify else { return Err("could not be played: this server plays no Spotify".into()) };
        let up = |here| self.outs.iter().any(|((c, _), o)| *c == channel && self.devs[o.dev].for_voice(here).is_some());
        if !up(true) && up(false) {
            return Err("is not played over the network: Spotify does not allow it".into());
        }
        sp.prepare(uri, from)
    }

    #[cfg(feature = "spotify")]
    fn spotify_sounds(&mut self, over: bool) -> bool {
        self.spotify.as_ref().is_some_and(|sp| sp.prepared(over))
    }

    #[cfg(feature = "spotify")]
    fn drop_spotify(&mut self) {
        if let Some(sp) = &self.spotify {
            sp.unprepare();
        }
    }

    fn mute(&mut self, channel: u32, output: usize, muted: bool) {
        if let Some(o) = self.outs.get(&(channel, output)) {
            o.mute.store(muted, Ordering::Relaxed);
        }
    }

    fn blend(&mut self, channel: u32, own: f32, arena: f32) {
        if let Some(p) = self.phones.as_ref().filter(|_| channel == PFL) {
            p.own.set(own);
            p.arena.set(arena);
        }
    }

    fn talk(&mut self, channel: u32, level: Option<f32>) {
        match level {
            Some(l) if self.talks.is_some_and(|(c, _)| c == channel) => {
                self.talks = Some((channel, l));
                self.speaks.values().filter(|s| s.on).for_each(|s| s.mouth.set_level(l));
            }
            Some(l) => {
                self.talks = Some((channel, l));
                self.mic.want();
                let ready: Vec<usize> = self.speaks.keys().copied().collect();
                ready.into_iter().for_each(|d| self.speak(d));
                self.mouths();
            }
            None => {
                self.talks = None;
                for s in self.speaks.values_mut().filter(|s| s.on) {
                    s.on = false;
                    self.mic.close(&s.mouth);
                    if !s.short {
                        self.falls.extend(s.play.take().map(|p| (self.now + 100, p)));
                    }
                }
            }
        }
    }

    fn hear(&mut self) -> Vec<(u32, Hearing)> {
        let mut all = Vec::new();
        for (c, voices) in &self.voices {
            let mut sum = [0.0; spectrum::BANDS];
            let (mut energy, mut peak) = (None::<f32>, None::<f32>);
            for v in voices.iter().filter_map(Weak::upgrade) {
                let look = spectrum::listen(&v.tee.ear);
                sum.iter_mut().zip(look.power).for_each(|(s, p)| *s += p);
                // the voices' sound adds up; the peak is the largest
                if let Some(e) = look.energy {
                    energy = Some(energy.unwrap_or(0.0) + e);
                }
                if let Some(p) = look.peak {
                    peak = Some(peak.unwrap_or(0.0).max(p));
                }
            }
            let short = self.short.entry(*c).or_default();
            // only Spotify, or nothing, sounds: nothing to measure, and the last 3 s start again
            let lufs = energy.and_then(|e| {
                short.push_back(e);
                if short.len() > spectrum::SHORT {
                    short.pop_front();
                }
                spectrum::lufs(short.iter().sum::<f32>() / spectrum::SHORT as f32)
            });
            if energy.is_none() {
                short.clear();
            }
            let peak = peak.filter(|p| *p > 0.0).map(|p| 20.0 * p.log10());
            all.push((*c, Hearing { bands: sum.iter().enumerate().map(|(b, p)| spectrum::level(b, *p)).collect(), lufs, peak }));
        }
        all
    }

    fn test(&mut self, channel: u32, output: Option<usize>) {
        for ((_, n), o) in self.outs.range((channel, 0)..=(channel, usize::MAX)) {
            let wanted = output.map_or(!o.mute.load(Ordering::Relaxed), |w| w == *n);
            if let Some(s) = self.devs[o.dev].stream.as_ref().filter(|_| wanted) {
                let p = s.add(Box::new(Tone::new()));
                p.play();
                self.tones.push((self.now + Tone::MS as u64 + 500, p));
            }
        }
    }

    fn chime(&mut self, channel: u32) {
        for (_, o) in self.outs.range((channel, 0)..=(channel, usize::MAX)).filter(|(_, o)| !o.mute.load(Ordering::Relaxed)) {
            if let Some(s) = &self.devs[o.dev].stream {
                let p = s.add(Box::new(Chime::default()));
                p.play();
                self.tones.push((self.now + Chime::MS as u64 + 500, p));
            }
        }
    }

    fn check(&mut self, now: u64) -> Vec<(u32, usize, Health)> {
        self.now = now;
        self.tones.retain(|(until, _)| *until > now);
        self.falls.retain(|(until, _)| *until > now);
        // A stream that says its device went away.
        for d in 0..self.devs.len() {
            if let Some(why) = self.devs[d].stream.as_ref().and_then(|s| s.gone()) {
                eprintln!("sound: the output {} is gone ({why}); trying again every 2 s", self.devs[d].id);
                self.dev_down(d, msg!("output.stopped", why = why));
            }
        }
        // The desks: open while one listens.
        if let Some((d, desks)) = self.devs.iter().position(|d| d.id == DESKS).zip(self.desks.clone()) {
            match (desks.any(), self.devs[d].stream.is_some()) {
                (true, false) => match DeskStream::open(desks) {
                    Ok(s) => {
                        self.devs[d].stream = Some(Box::new(s));
                        (self.devs[d].output, self.devs[d].error) = (Output::Ok, None);
                        self.dev_up(d);
                    }
                    Err(e) => (self.devs[d].output, self.devs[d].error) = (Output::Missing, Some(e.into())),
                },
                (false, true) => {
                    self.dev_down(d, "".into());
                    (self.devs[d].output, self.devs[d].error) = (Output::Off, None);
                }
                _ => {}
            }
        }
        // A device no longer in the list: the sound server may have moved its stream elsewhere without a word.
        let named = self.devs.iter().any(|d| d.stream.is_some() && d.id != "default" && d.id != DESKS);
        if named && self.listed.is_none_or(|t| now.saturating_sub(t) >= LIST) {
            self.listed = Some(now);
            if let Ok(found) = self.backend.list() {
                for d in 0..self.devs.len() {
                    let dev = &self.devs[d];
                    if dev.stream.is_some() && dev.id != "default" && dev.id != DESKS && !found.iter().any(|f| f.id == dev.id) {
                        eprintln!("sound: the output {} is gone; trying again every 2 s", dev.id);
                        self.dev_down(d, msg!("output.gone"));
                    }
                }
            }
        }
        // Devices not open: tried again every 2 s.
        for d in 0..self.devs.len() {
            let dev = &mut self.devs[d];
            if dev.id == DESKS || dev.stream.is_some() || dev.tried.is_some_and(|t| now.saturating_sub(t) < RETRY) {
                continue;
            }
            dev.tried = Some(now);
            let id = (dev.id != "default").then_some(dev.id.as_str());
            match self.backend.open(id) {
                Ok((s, name)) => {
                    eprintln!("sound: playing on {name} ({})", dev.id);
                    dev.stream = Some(s);
                    dev.output = Output::Ok;
                    dev.error = None;
                    dev.name = Some(name);
                    self.dev_up(d);
                }
                // A lost device stays "lost" until it is back.
                Err(_) if dev.output == Output::Lost => {}
                Err(e) => {
                    dev.output = Output::Missing;
                    dev.error = Some(msg!("output.none", why = e));
                }
            }
        }
        self.mouths();
        let mut changed = Vec::new();
        for ((c, n), o) in self.outs.iter_mut() {
            let d = &self.devs[o.dev];
            let h = Health { output: d.output, error: d.error.clone(), name: d.name.clone() };
            if o.told.as_ref() != Some(&h) {
                o.told = Some(h.clone());
                changed.push((*c, *n, h));
            }
        }
        changed
    }

    fn dropouts(&mut self) -> Vec<(u32, usize, u32)> {
        let mut more = Vec::new();
        for (i, d) in self.devs.iter_mut().enumerate() {
            let n = d.stream.as_ref().map_or(0, |s| s.dropouts());
            // a new stream counts from 0
            let new = n.saturating_sub(d.gaps);
            d.gaps = n;
            if new > 0 {
                more.extend(self.outs.iter().filter(|(_, o)| o.dev == i).map(|((c, k), _)| (*c, *k, new)));
            }
        }
        more
    }
}

/// The devices of the sound server through cpal: its PulseAudio host when there is a sound server (PipeWire or
/// PulseAudio, Bluetooth speakers included), else ALSA's.
pub struct Cpal {
    host: Option<rodio::cpal::Host>,
    /// Samples at a time (`[sound] buffer`); None: as rodio chooses.
    buffer: Option<u32>,
}

impl Cpal {
    pub fn new() -> Cpal {
        Cpal { host: None, buffer: None }
    }

    pub fn with_buffer(mut self, frames: Option<u32>) -> Cpal {
        self.buffer = frames;
        self
    }

    fn host(&mut self) -> &rodio::cpal::Host {
        self.host.get_or_insert_with(rodio::cpal::default_host)
    }

    /// The host's name (`PulseAudio`, `ALSA`).
    pub fn host_name(&mut self) -> String {
        self.host().id().name().to_string()
    }

    fn find(&mut self, id: Option<&str>) -> Result<rodio::Device, String> {
        use rodio::DeviceTrait;
        use rodio::cpal::traits::HostTrait;
        // Without an answer from the sound server the connection may be dead (the computer slept, the server
        // restarted), and it never comes back by itself: connect again next time. The default device says only
        // that there is none, not why.
        match id {
            None => self.host().default_output_device().ok_or_else(|| {
                self.host = None;
                "no default output device".to_string()
            }),
            Some(id) => match self.host().output_devices() {
                Ok(mut found) => found.find(|d| d.id().is_ok_and(|x| x.id() == id)).ok_or_else(|| format!("{id} is not there")),
                Err(e) => {
                    self.host = None;
                    Err(e.to_string())
                }
            },
        }
    }
}

impl Default for Cpal {
    fn default() -> Self {
        Cpal::new()
    }
}

fn describe(d: &rodio::Device) -> String {
    use rodio::DeviceTrait;
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "an output".into())
}

impl Backend for Cpal {
    fn list(&mut self) -> Result<Vec<Found>, String> {
        use rodio::DeviceTrait;
        use rodio::cpal::traits::HostTrait;
        let r = self
            .host()
            .output_devices()
            .map_err(|e| e.to_string())
            .map(|ds| ds.filter_map(|d| d.id().ok().map(|id| Found { id: id.id().to_string(), description: describe(&d) })).collect());
        if r.is_err() {
            // The sound server may have restarted: connect again next time.
            self.host = None;
        }
        r
    }

    fn speak(&mut self, id: Option<&str>, mouth: Arc<Mouth>) -> Result<Box<dyn std::any::Any>, String> {
        speak(id, mouth)
    }

    fn open(&mut self, id: Option<&str>) -> Result<(Box<dyn Stream>, String), String> {
        use rodio::{CpalErrorKind, DeviceSinkBuilder};
        let d = self.find(id)?;
        let name = match id {
            None => format!("System default ({})", describe(&d)),
            Some(_) => describe(&d),
        };
        let gone: Arc<Mutex<Option<String>>> = Arc::default();
        let start = |buffer: Option<u32>| {
            let g = gone.clone();
            let mut b = DeviceSinkBuilder::from_device(d.clone()).map_err(|e| e.to_string())?;
            if let Some(n) = buffer {
                b = b.with_buffer_size(rodio::cpal::BufferSize::Fixed(n));
            }
            b.with_error_callback(move |e: rodio::CpalError| match e.kind() {
                CpalErrorKind::DeviceNotAvailable | CpalErrorKind::HostUnavailable | CpalErrorKind::StreamInvalidated => {
                    *lock(&g) = Some(e.to_string());
                }
                CpalErrorKind::Xrun => {}
                _ => eprintln!("sound: {e}"),
            })
            .open_stream()
            .map_err(|e| e.to_string())
        };
        let mut s = match (start(self.buffer), self.buffer) {
            // The music is worth more than the buffer: one the device does not take is left out.
            (Err(e), Some(n)) => {
                let s = start(None);
                if s.is_ok() {
                    eprintln!("sound: {name} does not take a buffer of {n} ({e}); it plays with the usual one");
                }
                s
            }
            (s, _) => s,
        }
        .inspect_err(|_| self.host = None)?;
        s.log_on_drop(false);
        let gaps: Arc<AtomicU32> = Arc::default();
        let (channels, rate) = (s.config().channel_count(), s.config().sample_rate());
        let piece = if let rodio::cpal::BufferSize::Fixed(n) = s.config().buffer_size() { *n as u64 } else { 0 };
        let late = Late { store: 2 * piece * 1_000_000 / rate.get() as u64, ..Late::default() };
        s.mixer().add(Watch { late, began: Instant::now(), n: 0, channels, rate, gaps: gaps.clone() });
        Ok((Box::new(RodioStream { sink: s, gone, gaps }), name))
    }
}

/// What plays the voice on a device: a short stream of its own, which stays, or none of its own (then `play` is its place among the
/// music, while someone talks).
struct Speak {
    mouth: Arc<Mouth>,
    short: bool,
    play: Option<Box<dyn std::any::Any>>,
    on: bool,
}

/// [`Backend::speak`], on the sound server's device.
fn speak(id: Option<&str>, mouth: Arc<Mouth>) -> Result<Box<dyn std::any::Any>, String> {
    let m = mouth.clone();
    let r = ovdj_link::card::play(id.unwrap_or_default(), Some(crate::mic::CARD_MS), move |rate, out| m.fill(rate, out))?;
    mouth.set_late(r.late());
    Ok(Box::new(r))
}

/// Silence among the sources of a device, to see whether it gets its samples in time (#279): cpal does not say. A device takes
/// samples as fast as it plays them; after a gap it is behind the clock by as much for good. How far behind it is goes up and
/// down with each piece it takes, so the least of a second is compared with the least of the second before. That also moves when the
/// sound server changes its pace for another program, without a gap: so a piece must have come too late as well.
struct Watch {
    late: Late,
    began: Instant,
    /// Samples taken, of all sides.
    n: u64,
    channels: ChannelCount,
    rate: SampleRate,
    gaps: Arc<AtomicU32>,
}

/// [`Watch`]'s sums, without a clock.
#[derive(Default)]
struct Late {
    /// What the device has in store at most, us: two pieces.
    store: u64,
    /// When it took samples last, and the longest it was without in this second and in the one before.
    last: u64,
    longest: [u64; 2],
    /// The second it is in, and the least it was behind in it, us.
    second: u64,
    least: Option<i64>,
    before: Option<i64>,
}

impl Late {
    /// The clocks of two devices differ by far less in a second, and a gap this short is hardly heard.
    const GAP: i64 = 2_000;
    /// What comes first fills the buffer.
    const FIRST: u64 = 2;

    /// After `us` the device has taken `taken` us of sound. True: there was a gap in the second that is over.
    fn at(&mut self, us: u64, taken: u64) -> bool {
        let behind = us as i64 - taken as i64;
        let second = us / 1_000_000;
        let without = us.saturating_sub(std::mem::replace(&mut self.last, us));
        if second == self.second {
            self.least = Some(self.least.map_or(behind, |l| l.min(behind)));
            self.longest[0] = self.longest[0].max(without);
            return false;
        }
        let late = self.longest.iter().any(|l| *l >= self.store);
        let gap = late && self.least.zip(self.before).is_some_and(|(now, was)| now - was > Self::GAP);
        self.longest = [without, self.longest[0]];
        self.before = self.least.filter(|_| self.second >= Self::FIRST);
        (self.second, self.least) = (second, Some(behind));
        gap
    }
}

impl Iterator for Watch {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        self.n += 1;
        let ch = self.channels.get() as u64;
        if self.n.is_multiple_of(CHUNK as u64 * ch) {
            let taken = self.n / ch * 1_000_000 / self.rate.get() as u64;
            if self.late.at(self.began.elapsed().as_micros() as u64, taken) {
                self.gaps.fetch_add(1, Ordering::Relaxed);
            }
        }
        Some(0.0)
    }
}

impl Source for Watch {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        self.channels
    }
    fn sample_rate(&self) -> SampleRate {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

struct RodioStream {
    sink: rodio::MixerDeviceSink,
    gone: Arc<Mutex<Option<String>>>,
    gaps: Arc<AtomicU32>,
}

impl Stream for RodioStream {
    fn add(&self, src: Box<dyn Source + Send>) -> Box<dyn Play> {
        let p = rodio::Player::connect_new(self.sink.mixer());
        p.pause();
        p.append(src);
        Box::new(p)
    }
    fn gone(&self) -> Option<String> {
        lock(&self.gone).take()
    }
    fn dropouts(&self) -> u32 {
        self.gaps.load(Ordering::Relaxed)
    }
}

impl Play for rodio::Player {
    fn play(&self) {
        rodio::Player::play(self);
    }
    fn pause(&self) {
        rodio::Player::pause(self);
    }
    fn stop(&self) {
        rodio::Player::stop(self);
    }
}

/// `ovdj-engine --list-outputs`: the outputs to put in `default.toml`.
pub fn list_outputs() -> Result<String, String> {
    let mut c = Cpal::new();
    let host = c.host_name();
    let found = c.list()?;
    let mut s = format!("Sound outputs ({host}); put the id in default.toml as an output's name:\n\n  default  (the system's default output)\n");
    for f in &found {
        s += &format!("  {}  ({})\n", f.id, f.description);
    }
    if found.is_empty() {
        s += "  (no output devices found)\n";
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use std::num::NonZero;
    use std::sync::atomic::AtomicU8;

    use rodio::buffer::SamplesBuffer;

    use super::*;
    use crate::core::Curve;
    use crate::sound::Move;

    // The fake sound server: devices that come and go, and streams whose sources the test plays itself, as an
    // output's thread would.

    const PAUSED: u8 = 0;
    const PLAYING: u8 = 1;
    const STOPPED: u8 = 2;

    struct FakeSrc {
        src: Box<dyn Source + Send>,
        state: Arc<AtomicU8>,
    }

    #[derive(Default)]
    struct FakeStreamIn {
        gone: Mutex<Option<String>>,
        srcs: Mutex<Vec<FakeSrc>>,
    }

    #[derive(Default)]
    struct World {
        found: Vec<Found>,
        /// Every open, by id ("default" for the default).
        opened: Vec<String>,
        streams: HashMap<String, Arc<FakeStreamIn>>,
        /// The devices that give the voice a stream of its own, and the streams there are.
        short: Vec<String>,
        spoken: Vec<(String, std::sync::Weak<Mouth>)>,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<World>>);

    impl Fake {
        fn with(ids: &[&str]) -> Fake {
            let f = Fake::default();
            for id in ids {
                f.plug(id);
            }
            f
        }
        fn plug(&self, id: &str) {
            lock(&self.0).found.push(Found { id: id.into(), description: format!("{id} speaker") });
        }
        fn unplug(&self, id: &str) {
            lock(&self.0).found.retain(|f| f.id != id);
        }
        /// The device's stream says it is gone.
        fn fail(&self, id: &str) {
            *lock(&lock(&self.0).streams[id].gone) = Some("unplugged".into());
        }
        fn opened(&self, id: &str) -> usize {
            lock(&self.0).opened.iter().filter(|o| *o == id).count()
        }
        fn stream(&self, id: &str) -> Arc<FakeStreamIn> {
            lock(&self.0).streams[id].clone()
        }
        /// The sources on a device: (channels, playing).
        fn sources(&self, id: &str) -> Vec<(u16, u8)> {
            lock(&self.stream(id).srcs).iter().map(|s| (s.src.channels().get(), s.state.load(Ordering::Relaxed))).collect()
        }
        /// `n` samples of the device's mix, as its thread would ask for them.
        fn pull(&self, id: &str, n: usize) -> Vec<f32> {
            let st = self.stream(id);
            let mut srcs = lock(&st.srcs);
            let mut out = vec![0.0; n];
            for s in srcs.iter_mut().filter(|s| s.state.load(Ordering::Relaxed) == PLAYING) {
                for x in out.iter_mut() {
                    *x += s.src.next().unwrap_or(0.0);
                }
            }
            out
        }
    }

    struct FakeStream(Arc<FakeStreamIn>);
    struct FakePlay(Arc<AtomicU8>);

    impl Play for FakePlay {
        fn play(&self) {
            let _ = self.0.compare_exchange(PAUSED, PLAYING, Ordering::Relaxed, Ordering::Relaxed);
        }
        fn pause(&self) {
            let _ = self.0.compare_exchange(PLAYING, PAUSED, Ordering::Relaxed, Ordering::Relaxed);
        }
        fn stop(&self) {
            self.0.store(STOPPED, Ordering::Relaxed);
        }
    }

    impl Drop for FakePlay {
        fn drop(&mut self) {
            self.stop();
        }
    }

    impl Stream for FakeStream {
        fn add(&self, src: Box<dyn Source + Send>) -> Box<dyn Play> {
            let state = Arc::new(AtomicU8::new(PAUSED));
            lock(&self.0.srcs).push(FakeSrc { src, state: state.clone() });
            Box::new(FakePlay(state))
        }
        fn gone(&self) -> Option<String> {
            lock(&self.0.gone).take()
        }
    }

    impl Backend for Fake {
        fn list(&mut self) -> Result<Vec<Found>, String> {
            Ok(lock(&self.0).found.clone())
        }
        fn open(&mut self, id: Option<&str>) -> Result<(Box<dyn Stream>, String), String> {
            let mut w = lock(&self.0);
            let key = id.unwrap_or("default").to_string();
            w.opened.push(key.clone());
            let name = match id {
                None => "System default (Built-in)".to_string(),
                Some(id) => w.found.iter().find(|f| f.id == id).map(|f| f.description.clone()).ok_or(format!("{id} is not there"))?,
            };
            let st = Arc::new(FakeStreamIn::default());
            w.streams.insert(key, st.clone());
            Ok((Box::new(FakeStream(st)), name))
        }
        fn speak(&mut self, id: Option<&str>, mouth: Arc<Mouth>) -> Result<Box<dyn std::any::Any>, String> {
            let mut w = lock(&self.0);
            let id = id.unwrap_or("default").to_string();
            if !w.short.contains(&id) {
                return Err("busy".into());
            }
            w.spoken.push((id, Arc::downgrade(&mouth)));
            Ok(Box::new(mouth))
        }
    }

    /// A WAV file of `frames` stereo frames at 8 kHz: frame i is (i/10000, -i/10000), so where a song is shows in
    /// its samples.
    fn wav(frames: u32) -> tempfile::NamedTempFile {
        let mut b = Vec::new();
        let data = frames * 4;
        b.extend(b"RIFF");
        b.extend((36 + data).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(2u16.to_le_bytes());
        b.extend(8000u32.to_le_bytes());
        b.extend((8000u32 * 4).to_le_bytes());
        b.extend(4u16.to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend(data.to_le_bytes());
        for i in 0..frames {
            let v = (i as f32 / 10_000.0 * 32_768.0) as i16;
            b.extend(v.to_le_bytes());
            b.extend((-v).to_le_bytes());
        }
        let f = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
        std::fs::write(f.path(), b).unwrap();
        f
    }

    fn full() -> Levels {
        Levels {
            curve: Curve::Linear,
            shape: Shape::Smooth,
            fade: Move::at(1.0),
            volume: Move::at(1.0),
            duck: Move::at(1.0),
            master: Move::at(1.0),
            song: Move::at(1.0),
            rise: (Move::at(1.0), Shape::Smooth),
            turned: false,
        }
    }

    /// A source with nothing done to it.
    struct Plain(SamplesBuffer);
    impl Iterator for Plain {
        type Item = Sample;
        fn next(&mut self) -> Option<Sample> {
            self.0.next()
        }
    }
    impl Source for Plain {
        fn current_span_len(&self) -> Option<usize> {
            None
        }
        fn channels(&self) -> ChannelCount {
            self.0.channels()
        }
        fn sample_rate(&self) -> SampleRate {
            self.0.sample_rate()
        }
        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }
    impl Feed for Plain {
        fn both(&mut self) -> Option<Both> {
            self.next().map(|x| (x, x))
        }
    }

    fn route(channel: u32, outputs: &[(&str, bool)]) -> Route {
        Route { channel, outputs: outputs.iter().map(|(n, m)| (n.to_string(), *m)).collect(), mono: false }
    }

    fn states(h: &[(u32, usize, Health)]) -> Vec<(u32, usize, &'static str)> {
        h.iter().map(|(c, n, h)| (*c, *n, h.output.as_str())).collect()
    }

    /// The left side of frame `f` of [`wav`].
    fn at(f: usize) -> f32 {
        f as f32 / 10_000.0
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 2e-4
    }

    /// Requirements: RP-71.
    #[test]
    fn every_output_of_a_channel_plays_the_same_voices_and_a_device_is_opened_once() {
        let fake = Fake::with(&["usb", "bt"]);
        let routes = [route(1, &[("usb", false), ("bt", false)]), route(2, &[("usb", false)])];
        let mut s = Speakers::new(fake.clone(), &routes);
        let h = s.check(0);
        assert_eq!(states(&h), [(1, 1, "ok"), (1, 2, "ok"), (2, 1, "ok")]);
        assert_eq!(h[1].2.name.as_deref(), Some("bt speaker"), "the description, for people");
        assert_eq!((fake.opened("usb"), fake.opened("bt")), (1, 1), "channels 1 and 2 share the usb stream");
        let f = wav(8000);
        let mut v = s.open(1, f.path(), 0, 1.0).unwrap().unwrap();
        assert!(fake.pull("usb", 4).iter().all(|x| *x == 0.0), "silent until its first levels");
        v.levels(&full());
        let (a, b) = (fake.pull("usb", 200), fake.pull("bt", 200));
        assert_eq!(a, b, "the same samples on both");
        assert!(near(a[0], at(0)) && near(a[198], at(99)) && near(a[199], -at(99)), "{} {}", a[198], a[199]);
        // Channel 2's voice is mixed into the same stream.
        let mut v2 = s.open(2, f.path(), 0, 1.0).unwrap().unwrap();
        v2.levels(&full());
        assert_eq!(fake.sources("usb").len(), 2);
        assert_eq!(fake.sources("bt").len(), 1, "channel 2 is not on bt");
        // Paused and stopped on every output.
        v.pause();
        assert_eq!(fake.sources("bt"), [(2, PAUSED)]);
        v.play();
        v.stop();
        assert_eq!(fake.sources("bt"), [(2, STOPPED)]);
    }

    /// What the arena's output plays of a 2 s song while the headphones read `reads` frames for each 100 of the arena's.
    fn arena_while(reads: usize) -> (Vec<f32>, Vec<f32>) {
        let fake = Fake::with(&["usb", "jack"]);
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("usb", false)]), route(PFL, &[("jack", false)])]);
        s.check(0);
        s.blend(PFL, 0.0, 1.0);
        let f = wav(16_000);
        let mut v = s.open(1, f.path(), 0, 1.0).unwrap().unwrap();
        v.levels(&full());
        let (mut arena, mut ear) = (Vec::new(), Vec::new());
        for _ in 0..150 {
            arena.extend(fake.pull("usb", 200));
            ear.extend(fake.pull("jack", reads * 2));
        }
        assert_eq!(v.heard().position, Some(1880), "the arena's reads alone move the song on ({reads})");
        (arena, ear)
    }

    /// Requirements: RP-127. The leg in the headphones only follows: whatever its clock does, the arena's sound is the same.
    #[test]
    fn the_arena_in_the_headphones_never_moves_the_arenas_song() {
        let (alone, _) = arena_while(0);
        for reads in [1, 50, 99, 100, 101, 300, 1000] {
            let (arena, ear) = arena_while(reads);
            assert!(arena == alone, "the headphones read {reads} for 100");
            assert!(reads < 50 || ear.iter().any(|x| *x > 0.5), "and it is heard there ({reads})");
            // no click: the song rises by 0.0001 a frame, so a step is a cut; the two ramps together are 0.05 + 1/40 a frame here
            let step = ear.chunks(2).map(|f| f[0]).collect::<Vec<_>>().windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!(reads < 50 || step < 0.08, "{reads}: {step}");
        }
        // at the same pace it is the arena's sound, a little later
        let (arena, ear) = arena_while(100);
        let late = arena.iter().position(|x| *x == ear[16_000]).unwrap();
        assert!((16_000 - 2 * 8 * 130..16_000).contains(&late), "{late}");
        assert!(ear[16_000..16_400] == arena[late..late + 400]);
    }

    /// Requirements: RP-127.
    #[test]
    fn the_headphones_blend_what_is_listened_to_with_the_arena() {
        let fake = Fake::with(&["usb", "jack"]);
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("usb", false)]), route(PFL, &[("jack", false)])]);
        s.check(0);
        let f = wav(16_000);
        let mut a = s.open(1, f.path(), 1000, 1.0).unwrap().unwrap();
        a.levels(&full());
        let turn = |n: usize| {
            for _ in 0..n {
                fake.pull("usb", 200);
                fake.pull("jack", 200);
            }
            fake.pull("usb", 200);
            fake.pull("jack", 200)
        };
        assert!(turn(10).iter().all(|x| *x == 0.0), "the arena is not in them until it is asked for");
        let mut p = s.open(PFL, f.path(), 0, 1.0).unwrap().unwrap();
        p.levels(&full());
        assert_eq!(fake.sources("usb").len(), 1, "what is listened to is not on the arena's output");
        let alone = turn(2)[0];
        assert!(near(alone, at(200)), "{alone}");
        s.blend(PFL, 0.0, 0.5);
        let x = turn(8)[0];
        assert!(x > 0.4 && x < 0.6, "the arena at half, and nothing of the preview: {x}");
        // a new song of the arena comes there as well, and the output that comes back has them all
        let mut b = s.open(1, f.path(), 0, 1.0).unwrap().unwrap();
        b.levels(&full());
        assert_eq!(fake.sources("jack").len(), 3);
        fake.unplug("jack");
        s.check(LIST);
        assert_eq!(fake.sources("usb").iter().filter(|x| x.1 == PLAYING).count(), 2, "the arena plays on");
        fake.plug("jack");
        s.check(LIST + RETRY);
        assert_eq!(fake.sources("jack").len(), 3);
        // without the arena's output nothing plays for it, and the headphones do not move it
        let was = b.heard().position;
        fake.unplug("usb");
        s.check(2 * LIST + RETRY);
        fake.pull("jack", 4000);
        assert_eq!(b.heard().position, was);
        assert!(s.open(1, f.path(), 0, 1.0).unwrap().is_none(), "the headphones are no output of the arena");
    }

    /// Requirements: RP-152. A device that takes 43 ms at a time, with a late piece now and then, has no gap; one that got nothing
    /// for 50 ms has one, once; its clock may be a little slow.
    #[test]
    fn a_gap_in_the_sound_is_seen_once() {
        let gaps = |lost_at: &[u64], lose: u64, slow: f64| {
            let (mut l, mut found, mut lost) = (Late { store: 85_333, ..Late::default() }, 0, 0u64);
            // one piece after the other; the first ones fill the buffer
            for k in 0..700u64 {
                let real = (k * 42_667) as f64 * (1.0 + slow);
                if lost_at.contains(&k) {
                    lost += lose;
                }
                let late = if k % 7 == 3 { 15_000 } else { 0 };
                for part in 0..32 {
                    let taken = (k + 2) * 42_667 + part * 1_333;
                    found += u32::from(l.at(real as u64 + lost + late + part * 20, taken));
                }
            }
            found
        };
        assert_eq!(gaps(&[], 0, 0.0), 0);
        assert_eq!(gaps(&[], 0, 0.0005), 0, "a slow clock");
        assert_eq!(gaps(&[300], 50_000, 0.0), 1);
        assert_eq!(gaps(&[201, 400, 600], 50_000, -0.0005), 3);
        assert_eq!(gaps(&[300], 30_000, 0.0), 0, "another pace: later by less than what is in store");
    }

    /// Requirements: RP-149. 60 ms with the usual buffer, less with a short one, and never so little that a late thread is heard.
    #[test]
    fn the_headphones_are_as_close_as_the_buffer_lets_them() {
        assert_eq!([None, Some(2048), Some(1024), Some(512), Some(64), Some(8192)].map(Follower::lag), [60, 60, 30, 15, 15, 240]);
        let fake = Fake::default();
        let s = Speakers::new(fake, &[route(1, &[("usb", false)]), route(PFL, &[("jack", false)])]);
        assert_eq!(s.with_buffer(Some(256)).phones.unwrap().lag, 15);
    }

    /// Requirements: RP-133. PFL as on a desk: before the fader, the duck, the master and a fade, with the song's own level;
    /// together with the arena's blend it is one sound, from one place in the song.
    #[test]
    fn a_lane_with_pfl_is_in_the_headphones_before_its_fader() {
        let fake = Fake::with(&["usb", "jack"]);
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("usb", false)]), route(PFL, &[("jack", false)])]);
        s.check(0);
        let f = wav(16_000);
        let mut a = s.open(1, f.path(), 1000, 1.0).unwrap().unwrap();
        // the fader down, but not all the way, so that its place in the song is seen; the song itself at half
        let low = Levels { volume: Move::at(0.25), duck: Move::at(0.5), master: Move::at(0.5), song: Move::at(0.5), ..full() };
        a.levels(&low);
        let turn = |n: usize| {
            let mut got = (Vec::new(), Vec::new());
            for _ in 0..n {
                got = (fake.pull("usb", 200), fake.pull("jack", 200));
            }
            (got.0[0], got.1[0])
        };
        assert_eq!(turn(20).1, 0.0, "not before it is asked for");
        a.pfl(true);
        let (arena, ear) = turn(10);
        let song = arena * 32.0; // 0.25 × 0.5 × 0.5 × 0.5
        assert!(ear > 0.4 && near(ear, (song - 0.048) * 0.5) || (ear - song * 0.5).abs() < 0.06, "at the song's own level: {ear} of {song}");
        // the arena mixed in as well: 1.0 of the one and 1.0 of the other are their sum, frame by frame
        let one = ear / song;
        s.blend(PFL, 1.0, 1.0);
        let (arena, both) = turn(10);
        assert!((both / (arena * 32.0) - one * (1.0 + 1.0 / 16.0)).abs() < 0.03, "{both} {arena}");
        s.blend(PFL, 1.0, 0.0);
        // it fades out for the arena, over 2 s: whole in the headphones, until it is over
        a.levels(&Levels { fade: Move { from: 1.0, to: 0.0, ms: 2_000 }, ..low });
        let (arena, ear) = turn(20);
        assert!(ear > 0.4 && arena > 0.0, "{ear}");
        a.pfl(false);
        assert_eq!(turn(20).1, 0.0);
    }

    /// Requirements: RP-133. Nothing clicks when a song pauses or stops under PFL: its last moment is a short ramp.
    #[test]
    fn before_the_fader_a_song_starts_and_stops_without_a_click() {
        let mut g = Gain::default();
        let go = |fade: Move, n: usize, g: &mut Gain| {
            g.set(&Levels { fade, volume: Move::at(0.0), ..full() }, 1000);
            (0..n).map(|_| (g.before(), g.frame()).0).collect::<Vec<_>>()
        };
        let mut all = go(Move { from: 0.0, to: 1.0, ms: 100 }, 200, &mut g);
        assert_eq!(all[150], 1.0);
        let out = go(Move { from: 1.0, to: 0.0, ms: 100 }, 101, &mut g);
        assert_eq!((out[50], *out.last().unwrap()), (1.0, 0.0), "whole until the end");
        all.extend(out);
        all.extend(go(Move { from: 0.0, to: 1.0, ms: 0 }, 50, &mut g));
        assert_eq!(all.last(), Some(&1.0), "and again after a pause");
        let step = all.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(step <= 1.01 / DECLICK_MS as f32, "{step}");
    }

    /// Requirements: RP-128. The desk is an output of the arena as well, when `default.toml` says so.
    #[test]
    fn the_desks_can_hear_a_channel_of_the_arena() {
        let fake = Fake::with(&["usb"]);
        let desks: Arc<Desks> = Arc::default();
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("usb", false), (DESKS, false)])]).with_desks(desks.clone());
        assert_eq!(states(&s.check(0)), [(1, 1, "ok"), (1, 2, "off")]);
        let _here = desks.join(|_| ());
        assert_eq!(states(&s.check(10)), [(1, 2, "ok")]);
        let tone = || Box::new(Tone::new()) as Box<dyn Source + Send>;
        assert_eq!(lock(&s.voice(1, tone(), Arc::default(), false).unwrap().legs).len(), 2);
        // Spotify never leaves the server, wherever the desks sit
        assert_eq!(lock(&s.voice(1, tone(), Arc::default(), true).unwrap().legs).len(), 1);
    }

    /// Requirements: RP-130, RP-131.
    #[test]
    fn the_voice_is_on_each_output_of_its_channel_only_while_someone_talks() {
        let fake = Fake::with(&["usb", "jack", "ears"]);
        lock(&fake.0).short = vec!["usb".into(), "ears".into()];
        let mic: Arc<Mic> = Arc::default();
        let routes = [route(1, &[("usb", false), ("jack", true)]), route(PFL, &[("ears", false)])];
        let mut s = Speakers::new(fake.clone(), &routes).with_mic(mic.clone());
        s.check(0);
        let spoken = || lock(&fake.0).spoken.iter().filter_map(|(id, m)| Some((id.clone(), m.upgrade()?))).collect::<Vec<_>>();
        assert!(spoken().is_empty() && mic.late().is_none());
        // a desk with a microphone comes: the streams are there before anyone talks, and silent
        mic.want();
        s.check(5);
        s.check(10);
        assert_eq!(spoken().len(), 1);
        let mut out = [[9.0; 2]; 10];
        spoken()[0].1.fill(48_000.0, &mut out);
        assert!(out == [[0.0; 2]; 10] && mic.late().is_none() && fake.sources("jack").is_empty());
        s.talk(1, Some(0.5));
        // a stream of its own on the one; the other gives none, so it is among its music; the headphones do not have it
        assert_eq!(spoken().iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["usb"]);
        assert_eq!((fake.sources("usb").len(), fake.sources("jack").len(), fake.sources("ears").len()), (0, 1, 0));
        let hear = |usb: &Arc<Mouth>| {
            // 60 ms in, 50 out
            (0..6).for_each(|_| mic.say(&[0.4; 480]));
            let mut out = [[0.0; 2]; 2400];
            usb.fill(48_000.0, &mut out);
            (out[2000][0], fake.pull("jack", 4800)[4000])
        };
        let usb = spoken()[0].1.clone();
        let (a, b) = hear(&usb);
        assert!((a - 0.2).abs() < 0.01 && b == 0.0, "at its level, and nothing on a muted output: {a} {b}");
        s.mute(1, 2, false);
        s.talk(1, Some(0.25));
        let (a, b) = hear(&usb);
        assert!((a - 0.1).abs() < 0.01 && (b - 0.1).abs() < 0.01, "{a} {b}");
        assert!(mic.late().unwrap() >= Duration::from_millis(50), "the later of the two");
        // the card is pulled out and comes back while someone talks
        drop(usb);
        fake.unplug("usb");
        s.check(LIST + 5);
        assert!(spoken().is_empty());
        fake.plug("usb");
        s.check(LIST + 5 + RETRY);
        assert_eq!(spoken().len(), 1);
        // over: the short stream stays; the place among the music falls to silence, then goes
        s.talk(1, None);
        assert!(mic.late().is_none());
        assert_eq!(fake.sources("jack")[0].1, PLAYING);
        s.check(LIST + 5 + RETRY + 200);
        assert_eq!((spoken().len(), fake.sources("jack")[0].1), (1, STOPPED));
        // the next one, on both again
        s.talk(1, Some(0.5));
        assert_eq!((spoken().len(), fake.sources("jack").len(), fake.sources("jack")[1].1), (1, 2, PLAYING));
    }

    /// Requirements: RP-128, SP-17.
    #[test]
    fn the_desks_are_an_output_of_the_headphones_while_one_listens() {
        let fake = Fake::with(&["usb"]);
        let desks: Arc<Desks> = Arc::default();
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("usb", false)]), route(PFL, &[(DESKS, false)])]).with_desks(desks.clone());
        assert_eq!(states(&s.check(0)), [(1, 1, "ok"), (PFL, 1, "off")]);
        let f = wav(160_000);
        assert!(s.open(PFL, f.path(), 0, 1.0).unwrap().is_none(), "nobody listens");
        let got = Arc::new(AtomicU32::new(0));
        let g = got.clone();
        let here = desks.join(move |_| {
            g.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(states(&s.check(10)), [(PFL, 1, "ok")]);
        assert_eq!(fake.opened("(desks)"), 0, "it is no device of the sound server");
        let mut p = s.open(PFL, f.path(), 0, 1.0).unwrap().unwrap();
        p.levels(&full());
        std::thread::sleep(Duration::from_millis(300));
        assert!(p.heard().position.unwrap() >= 200, "it plays by the desks' own clock: {:?}", p.heard().position);
        assert!(got.load(Ordering::Relaxed) >= 10);
        // the arena goes to them too, but never moves for them, and what must stay here has no leg there
        let mut a = s.open(1, f.path(), 0, 1.0).unwrap().unwrap();
        a.levels(&full());
        let was = a.heard().position;
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(a.heard().position, was);
        let tone = || Box::new(Tone::new()) as Box<dyn Source + Send>;
        let legs = |l: Option<Rc<Legs>>| l.map_or(0, |l| lock(&l.legs).len());
        assert_eq!(legs(s.voice(1, tone(), Arc::default(), false)), 2);
        let spotify = s.voice(1, tone(), Arc::default(), true).unwrap();
        assert_eq!(lock(&spotify.legs).len(), 1);
        assert_eq!(legs(s.voice(PFL, tone(), Arc::default(), true)), 0);
        // it goes, and another comes: still not for Spotify
        drop(here);
        assert_eq!(states(&s.check(20)), [(PFL, 1, "off")]);
        let _again = desks.join(|_| ());
        assert_eq!(states(&s.check(30)), [(PFL, 1, "ok")]);
        assert_eq!(lock(&spotify.legs).len(), 1);
    }

    /// Requirements: RP-73.
    #[test]
    fn a_muted_output_plays_silence_and_unmuted_goes_on_from_where_the_song_is() {
        let fake = Fake::with(&["usb"]);
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("usb", false), ("default", true)])]);
        assert_eq!(states(&s.check(0)), [(1, 1, "ok"), (1, 2, "ok")], "the muted output is opened too");
        let f = wav(8000);
        let mut v = s.open(1, f.path(), 0, 1.0).unwrap().unwrap();
        v.levels(&full());
        assert_eq!(fake.sources("default"), [(2, PLAYING)], "it plays, silent");
        assert_eq!(fake.pull("usb", 1000).len(), 1000);
        assert!(fake.pull("default", 1000).iter().all(|x| *x == 0.0));
        s.mute(1, 2, false);
        let (a, b) = (fake.pull("usb", 1000), fake.pull("default", 1000));
        assert!(b[0].abs() < a[0], "it comes up over the declick: {} {}", b[0], a[0]);
        assert!(near(a[998], at(999)) && near(b[998], a[998]), "the same place in the song, no restart: {} {}", a[998], b[998]);
        let ms = v.heard().position.unwrap();
        assert!((125..=135).contains(&ms), "1000 frames at 8 kHz, and a chunk read ahead: {ms}");
        s.mute(1, 1, true);
        let a = fake.pull("usb", 200);
        assert!(a[100..].iter().all(|x| *x == 0.0), "muted after the declick");
    }

    /// Requirements: RP-72, RP-74.
    #[test]
    fn each_output_has_its_health_and_a_lost_one_comes_back_on_the_same_device() {
        let fake = Fake::with(&["usb"]);
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("usb", false), ("default", true)])]);
        s.check(0);
        let f = wav(16_000);
        let mut v = s.open(1, f.path(), 0, 1.0).unwrap().unwrap();
        v.levels(&full());
        fake.pull("usb", 400);
        fake.pull("default", 400);
        // The stream says the usb device is gone: only its output is lost; the voice plays on on the other.
        fake.fail("usb");
        let h = s.check(100);
        assert_eq!(states(&h), [(1, 1, "lost")]);
        assert!(h[0].2.error.as_deref().is_some_and(|e| e.contains("unplugged")), "{h:?}");
        fake.unplug("usb");
        assert!(s.check(1000).is_empty() && fake.opened("usb") == 1, "tried again every 2 s, not sooner");
        assert!(s.check(2100).is_empty(), "not there: still lost, no news");
        // Nothing unmutes the standby by itself.
        assert!(fake.pull("default", 400).iter().all(|x| *x == 0.0), "the standby stays muted");
        // Plugged in again: back on the same device, the song joining from where it is.
        fake.plug("usb");
        assert_eq!(states(&s.check(4100)), [(1, 1, "ok")]);
        assert_eq!(fake.opened("usb"), 3);
        let a = fake.pull("usb", 400);
        let d = fake.pull("default", 400);
        assert!(d.iter().all(|x| *x == 0.0), "and stays muted");
        // It was lost at frame 200; the standby moved the song on to frame 400 meanwhile: the usb output joins
        // there, not where it left nor at the start.
        assert!(a[398] > at(599) && a[398] < at(700), "from where the song is: {}", a[398]);
        // A device that goes from the list while its stream says nothing is lost too, within LIST ms.
        fake.unplug("usb");
        assert_eq!(states(&s.check(4100 + LIST)), [(1, 1, "lost")]);
    }

    /// Requirements: RP-72.
    #[test]
    fn a_device_not_there_at_the_start_is_missing_and_tried_every_2_s() {
        let fake = Fake::with(&[]);
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("bluez_output.speaker", false)])]);
        let h = s.check(0);
        assert_eq!(states(&h), [(1, 1, "missing")]);
        assert_eq!(h[0].2.error.as_deref(), Some("No sound output: bluez_output.speaker is not there"));
        let f = wav(800);
        assert!(s.open(1, f.path(), 0, 1.0).unwrap().is_none(), "no output: no voice (the hub plays it when one is there)");
        assert!(s.open(1, Path::new("/no/such.wav"), 0, 1.0).is_err(), "a missing file still shows");
        s.check(1999);
        assert_eq!(fake.opened("bluez_output.speaker"), 1);
        fake.plug("bluez_output.speaker");
        assert_eq!(states(&s.check(2000)), [(1, 1, "ok")]);
    }

    /// Requirements: RP-76.
    #[test]
    fn a_mono_channel_plays_both_sides_as_one() {
        let fake = Fake::with(&[]);
        let mut r = route(1, &[("default", false)]);
        r.mono = true;
        let mut s = Speakers::new(fake.clone(), &[r, route(2, &[("default", false)])]);
        s.check(0);
        let f = wav(8000);
        let mut v = s.open(1, f.path(), 0, 1.0).unwrap().unwrap();
        v.levels(&full());
        assert_eq!(fake.sources("default"), [(1, PLAYING)], "one channel");
        let m = fake.pull("default", 100);
        assert!(m.iter().all(|x| x.abs() < 1e-6), "left and right of this file cancel out: {:?}", &m[..4]);
        // The mean of each frame, on a source of its own.
        let buf = SamplesBuffer::new(NonZero::new(2).unwrap(), NonZero::new(1000).unwrap(), vec![0.5, 0.1, 1.0, 0.0]);
        assert_eq!(Mono::new(buf).collect::<Vec<_>>(), [0.3, 0.5]);
        // Channel 2 is not mono.
        let mut v2 = s.open(2, f.path(), 0, 1.0).unwrap().unwrap();
        v2.levels(&full());
        assert_eq!(fake.sources("default")[1], (2, PLAYING));
    }

    /// Requirements: RP-75.
    #[test]
    fn the_test_tone_plays_on_the_unmuted_outputs_or_on_the_one_asked() {
        let fake = Fake::with(&["usb"]);
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("usb", false), ("default", true)])]);
        s.check(0);
        s.test(1, None);
        assert_eq!((fake.sources("usb"), fake.sources("default")), (vec![(1, PLAYING)], vec![]));
        assert!(fake.pull("usb", 2000).iter().any(|x| x.abs() > 0.2), "a tone");
        s.test(1, Some(2));
        assert_eq!(fake.sources("default"), [(1, PLAYING)], "output 2 asked for, muted or not");
        assert_eq!(Tone::new().count() as u32, Tone::RATE * Tone::MS / 1000);
        // an alert's chime is soft, begins and ends in silence (#414)
        let chime: Vec<f32> = Chime::default().collect();
        assert_eq!(chime.len() as u32, Tone::RATE * Chime::MS / 1000);
        assert!(chime.iter().all(|s| s.abs() < 0.2) && chime[0].abs() < 0.001 && chime[chime.len() - 1].abs() < 0.001);
    }

    /// Two legs of one voice: the one asked first moves the voice on, the other gets the same samples later; one
    /// that falls more than half a second behind loses the oldest.
    #[test]
    fn the_tee_gives_every_leg_the_same_samples() {
        let samples: Vec<f32> = (0..20_000).map(|i| i as f32).collect();
        let tee = Tee::new(Box::new(Plain(SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(1000).unwrap(), samples))));
        let mute = Arc::new(AtomicBool::new(false));
        let mut a = Leg::new(tee.clone(), mute.clone(), false);
        let mut b = Leg::new(tee.clone(), mute.clone(), false);
        let x: Vec<f32> = a.by_ref().take(300).collect();
        let y: Vec<f32> = b.by_ref().take(300).collect();
        assert_eq!(x, y);
        a.by_ref().take(2000).count();
        let rest: Vec<f32> = b.by_ref().take(200).collect();
        assert!(rest.windows(2).any(|w| w[1] - w[0] > 1000.0), "b lost what was more than half a second old");
        assert!(rest[199] >= 1800.0);
        drop(b);
        assert_eq!(a.by_ref().count(), 20_000 - 2300, "a plays to the end");
    }

    /// The source on the output's thread: the gain on every sample of every channel, and the time played.
    #[test]
    fn the_mixed_source_applies_the_gain_and_counts_what_it_played() {
        let ctl = Arc::new(Ctl::default());
        // One second of stereo at 1000 Hz, all ones.
        let buf = SamplesBuffer::new(NonZero::new(2).unwrap(), NonZero::new(1000).unwrap(), vec![1.0; 2000]);
        let mut m = Mixed::new(buf, ctl.clone());
        ctl.set(&Levels { fade: Move { from: 0.0, to: 1.0, ms: 1000 }, ..full() });
        let v: Vec<f32> = m.by_ref().take(1000).collect();
        assert_eq!(v[0], v[1], "both channels of a frame have its gain");
        assert!((v[500] - 0.382_683).abs() < 1e-5, "frame 250, a quarter into the fade: {}", v[500]);
        assert_eq!(ctl.played(), 500);
        assert!(!ctl.ended());
        assert_eq!(m.by_ref().count(), 1000);
        assert!(ctl.ended() && ctl.played() == 1000, "it ran out after one second");
        // A gated source counts from its first sound.
        let ctl = Arc::new(Ctl::default());
        ctl.gate();
        let mut sound = vec![0.0; 400];
        sound.extend([0.5; 1600]);
        let mut m = Mixed::new(SamplesBuffer::new(NonZero::new(2).unwrap(), NonZero::new(1000).unwrap(), sound), ctl.clone());
        assert_eq!(m.by_ref().count(), 2000);
        assert_eq!(ctl.played(), 800, "the 200 ms of silence before it are not counted");
    }

    /// The left side of what the device plays, frame by frame, as frame numbers of the file ([`wav`]).
    fn frames(fake: &Fake, n: usize) -> Vec<f32> {
        fake.pull("default", 2 * n).chunks(2).map(|f| f[0] * 10_000.0).collect()
    }
    fn playing(fake: &Fake, path: &Path) -> Box<dyn Voice> {
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("default", false)])]);
        s.check(0);
        let mut v = s.open(1, path, 0, 1.0).unwrap().unwrap();
        v.levels(&full());
        v
    }

    /// Requirements: RP-95.
    #[test]
    fn a_cut_is_at_the_exact_sample() {
        let f = wav(8000);
        let fake = Fake::with(&[]);
        let mut v = playing(&fake, f.path());
        frames(&fake, 1000);
        // At 500 ms (frame 4000) go on from 750 ms (frame 6000).
        assert!(v.follow(Some((f.path(), 750, 1.0)), Some(500), (0, Shape::Smooth)).unwrap());
        assert!(!v.switched());
        let out = frames(&fake, 4000);
        for (i, x) in out.iter().enumerate() {
            let at = 1000 + i;
            // 3 ms out before the cut and 1 ms in after it, so that it does not click.
            if at < 4000 - 24 {
                assert!((x - at as f32).abs() < 1.0, "frame {at}: {x}");
            } else if at >= 4000 + 8 {
                assert!((x - (at + 2000) as f32).abs() < 1.0, "frame {at}: {x}");
            }
        }
        assert!(v.switched() && !v.switched(), "said once");
        let ms = v.heard().position.unwrap();
        assert!((875..=883).contains(&ms), "where it is in the new song, by the 64 frames it takes at a time: {ms}");
        // Again, from the new song: over a crossfade of 100 ms, ending at 950 ms of it.
        assert!(v.follow(Some((f.path(), 0, 1.0)), Some(950), (100, Shape::Smooth)).unwrap());
        let out = frames(&fake, 1500);
        // It is past where the new song should start: at once then, from the next 64 frames it takes (frame 5056). Half way,
        // 400 frames in, the old one is at 7456 and the new one at 400, each at 0.707: as loud as either alone.
        let half = out[56 + 400];
        assert!((half - std::f32::consts::FRAC_1_SQRT_2 * 7856.0).abs() < 3.0, "{half}");
        assert!((out[56 + 800 + 10] - 810.0).abs() < 1.0, "then the new one alone");
        assert!(v.switched());
        // Called off: the song plays on.
        assert!(v.follow(Some((f.path(), 0, 1.0)), Some(300), (0, Shape::Smooth)).unwrap());
        assert!(v.follow(None, None, (0, Shape::Smooth)).unwrap());
        let out = frames(&fake, 3000);
        assert!(out.windows(2).all(|w| (w[1] - w[0] - 1.0).abs() < 1.0), "no jump");
        assert!(!v.switched());
        assert!(v.follow(Some((Path::new("/nothing/here.wav"), 0, 1.0)), None, (0, Shape::Smooth)).is_err());
    }

    /// Requirements: RP-95.
    #[test]
    fn a_file_that_ends_goes_on_without_a_gap() {
        let (a, b) = (wav(3000), wav(2000));
        let fake = Fake::with(&[]);
        let mut v = playing(&fake, a.path());
        v.follow(Some((b.path(), 0, 1.0)), None, (0, Shape::Smooth)).unwrap();
        let out = frames(&fake, 5000);
        for i in [2000, 2998, 2999, 3001, 3002, 3100, 4999] {
            let want = if i < 3000 { i } else { i - 3000 } as f32;
            assert!((out[i] - want).abs() < 1.0, "frame {i}: {} not {want}", out[i]);
        }
        frames(&fake, 100);
        assert!(v.switched() && v.heard().ended);
    }

    /// A stereo WAV at `rate` of a click on every beat (ms) over a soft tone.
    fn clicks(rate: u32, beats: &[u32], ms: u32) -> tempfile::NamedTempFile {
        let n = ms as usize * rate as usize / 1000;
        let mut x: Vec<f32> = (0..n).map(|i| (i as f32 / rate as f32 * 220.0 * std::f32::consts::TAU).sin() * 0.02).collect();
        for b in beats {
            let at = *b as usize * rate as usize / 1000;
            for k in 0..(rate as usize / 100).min(n.saturating_sub(at)) {
                x[at + k] += 0.7 * (1.0 - k as f32 * 100.0 / rate as f32) * if k % 8 < 4 { 1.0 } else { -1.0 };
            }
        }
        let both: Vec<f32> = x.iter().flat_map(|v| [*v, *v]).collect();
        let f = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
        std::fs::write(f.path(), wav_of(&both, rate)).unwrap();
        f
    }

    /// Requirements: RP-138.
    #[test]
    fn a_song_comes_in_on_the_beat_of_another() {
        const RATE: u32 = 48_000;
        let even = |first: u32, step: u32, ms: u32| crate::grid::Grid { beats: (first..ms).step_by(step as usize).collect(), every: 1, first: 0 };
        let (ga, gb) = (even(200, 500, 20_000), even(130, 480, 30_000));
        let (a, b) = (clicks(RATE, &ga.beats, 20_000), clicks(RATE, &gb.beats, 30_000));
        let goes = crate::grid::Goes { grid: &ga, out: 20_000, earliest: 3_000, at_end: false };
        let meet = crate::grid::meet(goes, crate::grid::Comes { grid: &gb, from: 1_000, end: 30_000 }, 8).unwrap();
        // The song that goes on another device: the two are heard apart, taken in turns as by the sound server.
        let fake = Fake::with(&["one", "two"]);
        let mut s = Speakers::new(fake.clone(), &[route(1, &[("one", false)]), route(2, &[("two", false)])]);
        s.check(0);
        let mut va = s.open(1, a.path(), 0, 1.0).unwrap().unwrap();
        va.levels(&full());
        let take = |ms: usize| -> Vec<(f32, f32)> {
            let mut out = Vec::new();
            for _ in 0..ms * 48 / 64 {
                let one = fake.pull("one", 128);
                let two = if lock(&fake.stream("two").srcs).is_empty() { vec![0.0; 128] } else { fake.pull("two", 128) };
                out.extend(one.chunks(2).zip(two.chunks(2)).map(|(a, b)| (a[0], b[0])));
            }
            out
        };
        let mut heard = take(2_800);
        let mut vb = s.open_on_beat(2, b.path(), &meet, 1.0, va.place(meet.at), 400).unwrap().unwrap();
        vb.levels(&full());
        assert_eq!(vb.heard().position, Some(meet.from), "it waits there");
        heard.extend(take(12_000));
        let hits = |side: fn(&(f32, f32)) -> f32| {
            let mut at: Vec<f64> = Vec::new();
            for (i, x) in heard.iter().enumerate() {
                let ms = i as f64 * 1000.0 / RATE as f64;
                if side(x).abs() > 0.3 && at.last().is_none_or(|l| ms - l > 100.0) {
                    at.push(ms);
                }
            }
            at
        };
        let (one, two) = (hits(|x| x.0), hits(|x| x.1));
        assert!((two[0] - meet.at as f64).abs() < 12.0, "{two:?}");
        for k in 0..=8 {
            let near = one.iter().map(|x| (x - two[k]).abs()).fold(f64::MAX, f64::min);
            assert!(near < 3.0, "beat {k} is {near} ms off");
        }
        // Later it goes at its own tempo, and says where it is.
        let late = &two[18..];
        assert!(late.windows(2).all(|w| (w[1] - w[0] - 480.0).abs() < 0.1), "{late:?}");
        let beat = late[late.len() - 1];
        let last = gb.beats[gb.from(meet.from) + two.len() - 1] as f64;
        let is = vb.heard().position.unwrap() as f64;
        assert!((is - (last + 14_800.0 - beat)).abs() < 3.0, "{is}");
        // From there on another can follow it at the exact moment; not where it was at the other's tempo.
        assert!(!vb.follow(Some((a.path(), 0, 1.0)), Some(meet.from + 1_000), (0, Shape::Smooth)).unwrap());
        let out = is as u64 + 1_000;
        assert!(vb.follow(Some((a.path(), 0, 1.0)), Some(out), (0, Shape::Smooth)).unwrap());
        take(1_500);
        assert!(vb.switched());
        let ms = vb.heard().position.unwrap();
        assert!((497..=503).contains(&ms), "{ms}");
    }

    /// Hand-overs between the songs of a folder (`KIT=…`): how far each hit of the song that comes in is from the beat of the one that
    /// goes, ms.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn measure_the_beats_of_hand_overs() {
        let mut files: Vec<_> =
            std::fs::read_dir(std::env::var("KIT").unwrap()).unwrap().map(|f| f.unwrap().path()).filter(|p| p.is_file()).collect();
        files.sort();
        let songs: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = files.iter().map(|f| s.spawn(move || crate::loudness::measure(f, None).ok().map(|m| (f, m.2)))).collect();
            all.into_iter().filter_map(|t| t.join().unwrap()).filter_map(|(f, g)| Some((f, g?))).collect()
        });
        let name = |p: &Path| p.file_stem().unwrap().to_string_lossy().chars().take(14).collect::<String>();
        let pairs: Vec<_> = songs.iter().flat_map(|a| songs.iter().filter(move |b| b.0 != a.0).map(move |b| (a, b))).collect();
        let one_of = |i: usize| {
            for ((a, ga), (b, gb)) in pairs.iter().skip(i).step_by(6) {
                let end = |g: &crate::grid::Grid| u64::from(*g.beats.last().unwrap());
                let goes = crate::grid::Goes { grid: ga, out: end(ga), earliest: 0, at_end: true };
                let Ok(meet) = crate::grid::meet(goes, crate::grid::Comes { grid: gb, from: 0, end: end(gb) }, 16) else { continue };
                if std::env::var("ONLY").is_ok_and(|o| !format!("{}>{}", name(a), name(b)).contains(&o)) {
                    continue;
                }
                let fake = Fake::with(&["one", "two"]);
                let mut s = Speakers::new(fake.clone(), &[route(1, &[("one", false)]), route(2, &[("two", false)])]);
                s.check(0);
                let from = meet.at - 1_000;
                let mut va = s.open(1, a, from, 1.0).unwrap().unwrap();
                va.levels(&full());
                let mut vb = s.open_on_beat(2, b, &meet, 1.0, va.place(meet.at), 1_000).unwrap().unwrap();
                vb.levels(&full());
                let rate = lock(&fake.stream("two").srcs)[0].src.sample_rate().get();
                let ms = 1_000 + meet.fade + 20_000;
                let mut out = Vec::new();
                for _ in 0..ms * u64::from(rate) / 1000 / 64 {
                    fake.pull("one", 128);
                    out.extend(fake.pull("two", 128));
                }
                // how the loudness rises, by the ms, in what is heard and in the file
                let rises = |x: &[f32]| -> Vec<f32> {
                    let ms = rate as usize / 1000 * 2;
                    let loud: Vec<f32> =
                        x.chunks(ms).map(|c| (c.windows(3).map(|w| (w[2] - w[0]).abs()).sum::<f32>() / ms as f32 + 1e-5).ln()).collect();
                    (0..loud.len()).map(|i| (loud[i] - loud[i.saturating_sub(3)]).max(0.0)).collect()
                };
                let whole: Vec<f32> = open_file(b, 0).unwrap().0.take((meet.own_from() as usize + 2_000) * rate as usize / 1000 * 2).collect();
                let (heard, file) = (rises(&out), rises(&whole));
                // each beat of the overlap: how far what is around it was moved, against where it should be
                let mut off: Vec<i64> = Vec::new();
                for k in meet.knots.iter().filter(|k| u64::from(k.0) <= meet.fade) {
                    let (h, f) = (1_000 + i64::from(k.0), meet.from as i64 + i64::from(k.1));
                    let like = |lag: i64| -> f32 {
                        let at = |v: &[f32], i: i64| usize::try_from(i).ok().and_then(|i| v.get(i)).copied().unwrap_or(0.0);
                        (-60..60).map(|d| at(&heard, h + d + lag) * at(&file, f + d)).sum()
                    };
                    let best = (-150..=150).max_by(|a, b| like(*a).total_cmp(&like(*b))).unwrap();
                    // A beat without a hit, or with another sound there, says nothing.
                    let power = |v: &[f32], i: i64| (-60..60).map(|d| v.get((i + d).max(0) as usize).map_or(0.0, |x| x * x)).sum::<f32>();
                    if like(best) > 0.7 * (power(&heard, h + best) * power(&file, f)).sqrt().max(1.0) {
                        off.push(best);
                    }
                }
                off.sort_by_key(|x| x.abs());
                let (n, last) = (off.len(), meet.knots.iter().rfind(|k| u64::from(k.0) <= meet.fade).unwrap());
                let speed = f64::from(last.1) / f64::from(last.0);
                println!("{} > {}: speed {speed:.3}, {n} beats, {off:?}", name(a), name(b));
            }
        };
        std::thread::scope(|s| {
            (0..6).for_each(|i| {
                drop(s.spawn({
                    let one_of = &one_of;
                    move || one_of(i)
                }))
            })
        });
    }

    /// Stereo samples as a WAV file.
    fn wav_of(x: &[f32], rate: u32) -> Vec<u8> {
        let data = (x.len() * 2) as u32;
        let mut b = Vec::with_capacity(x.len() * 2 + 44);
        b.extend(b"RIFF");
        b.extend((36 + data).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend([1, 0, 2, 0]);
        b.extend(rate.to_le_bytes());
        b.extend((rate * 4).to_le_bytes());
        b.extend([4, 0, 16, 0]);
        b.extend(b"data");
        b.extend(data.to_le_bytes());
        x.iter().for_each(|v| b.extend(((v * 32_000.0) as i16).to_le_bytes()));
        b
    }

    /// Requirements: RP-138.
    #[test]
    fn a_song_told_late_falls_in_and_one_whose_other_is_gone_starts_by_itself() {
        let (a, b) = (clicks(48_000, &[], 10_000), clicks(48_000, &[1_000, 1_500, 2_000, 2_500, 3_000], 10_000));
        let meet = Meet { at: 2_000, from: 1_000, fade: 1_000, knots: vec![(0, 0), (500, 500), (1_000, 1_000)] };
        for (heard, gone) in [(2_100, false), (1_500, true)] {
            let fake = Fake::with(&["one"]);
            let mut s = Speakers::new(fake.clone(), &[route(1, &[("one", false)])]);
            s.check(0);
            let mut va = s.open(1, a.path(), 0, 1.0).unwrap().unwrap();
            va.levels(&full());
            fake.pull("one", heard * 96);
            let place = va.place(meet.at);
            if gone {
                va.stop();
            }
            let mut vb = s.open_on_beat(1, b.path(), &meet, 1.0, place, 400).unwrap().unwrap();
            vb.levels(&full());
            (0..750).for_each(|_| drop(fake.pull("one", 128))); // 1 s
            // Late: 100 ms further in at once. Gone: after 700 ms at the latest.
            let want = if gone { 1_300 } else { 2_100 };
            let ms = vb.heard().position.unwrap();
            assert!(ms.abs_diff(want) < 5, "{ms}");
        }
    }

    /// A cut between two parts of real files, to a file of samples: how exact it is, by `OVDJ_CUT="a.mp3 10090 b.flac 15150 out.f32"`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn measure_a_cut() {
        let w = std::env::var("OVDJ_CUT").unwrap();
        let w: Vec<&str> = w.split(' ').collect();
        let fake = Fake::with(&[]);
        let mut v = playing(&fake, Path::new(w[0]));
        v.follow(Some((Path::new(w[2]), w[3].parse().unwrap(), 1.0)), Some(w[1].parse().unwrap()), (0, Shape::Smooth)).unwrap();
        let out = fake.pull("default", 2 * 44_100 * 14);
        std::fs::write(w[4], out.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>()).unwrap();
    }
}
