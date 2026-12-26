//! The hub: between the screens' lines and the core. It reads lines, answers in OVCP's framing, remembers the
//! replies to each screen's `REQ` IDs for 60 seconds (a resent command runs once), keeps who is subscribed to
//! what with each one's `seq`, and counts `rev` over all changes. No I/O of its own: an edge hands it lines and
//! the time and sends back what it returns, and the disk is behind a [`Store`] (after every change the state is
//! handed to it; the SESSION commands read and write sessions through it).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use ovdj_names::{Message, msg};
use serde_json::{Map, Value, json};

use crate::automation::{self, Automation, Host, Led, Saved};
use crate::core::{Audio, ClipInfo, Core, Event, Fx, MediaChange, Reply, Run, is_spotify, streams, track_json};
use crate::game::{Format, Game};
use crate::gametype;
use crate::grid::Grid;
use crate::line::{
    self, Addr, AutomationOp, Command, GameTypeOp, LaneOp, NetworkOp, PairWith, Refusal, ServiceOp, SessionOp, StreamingOp, Then, Topic, Uses,
    VenueOp,
};
use crate::ovr;
use crate::pair::{Access, Pairing};
use crate::playlog::{Clock, LogFile, PlayLog, PlayLogOp, Stamp};
use crate::state::{self, MemStore, SavedMatch, SessionFile, Store};
use crate::venues::{self, Venues};
use crate::why;

pub type Id = u64;

/// How long a reply to a `REQ` ID is remembered.
pub const REMEMBER_MS: u64 = 60_000;

/// What to send, and to whom. Lines go out in this order; a client's lines never interleave a `101` and its JSON.
#[derive(Debug, Default)]
pub struct Out {
    pub lines: Vec<(Id, String)>,
    pub audio: Vec<Audio>,
    /// Connections to close: after BYE, or taken over by a screen with the same name.
    pub close: Vec<Id>,
    /// Work for the Spotify edge; its answer comes back through [`Hub::spotify_done`].
    pub jobs: Vec<Job>,
    /// What went wrong, for [`crate::server::Shared::set_notices`] (#404).
    pub notices: Vec<Message>,
}

/// A command that waits for Spotify: the reply goes to `client` once the Spotify edge is done.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub client: Id,
    pub req: Option<String>,
    /// The command's name, for the reply.
    pub name: String,
    pub op: JobOp,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JobOp {
    Login,
    Code(String),
    Logout,
    Link(String),
    /// The Spotify tracks a file may be (#176).
    Find(spotify::Wanted),
    /// A Spotify track's length (and title) before `then` can run: the Web API's answer is kept in the media index.
    Length {
        clip: String,
        then: Command,
    },
    /// A Spotify track's length, kept in the media index, with no reply: a game type loaded it (#49).
    Learn(String),
    /// How loud a file is along its length (#94), for [`crate::server::Shared::set_waves`], not for Spotify.
    Waveform(String, Option<(u64, u64)>),
    /// The picture in a file, by the same edge.
    Thumbnail(String),
    /// A kit's network (#147), for [`crate::server::Shared::set_network`].
    Network(NetworkOp),
    /// What reads the play log (#232): off the hub, as a log of years takes a while to check.
    PlayLog(PlayLogOp, LogFile),
}

/// What the Spotify edge gives back for a job.
#[derive(Clone, Debug, PartialEq)]
pub enum Done {
    Ok,
    /// The sign-in page.
    Url(String),
    Tracks(Vec<spotify::Track>),
    /// What a kit says of its network.
    Json(Value),
    /// The tracks a file may be, the likeliest first: only suggestions, so none is kept.
    Found(Vec<spotify::Found>),
    /// A file's waveform: evenly along it, 0 to 100.
    Peaks(Vec<u8>),
    /// A file's picture (JPEG or PNG), in base64.
    Picture(String),
    /// The reply's code: 403 (not a Spotify link, or not the login's address), 404 (nothing found), 503 (Spotify
    /// cannot be reached, or is not logged in, or no Spotify app is set up).
    Refused(u16),
}

/// Spotify's status as OVCP sends it (#39: a streaming service's, with `"service":"spotify"`): every field there,
/// null when unknown.
pub fn spotify_json(s: &spotify::Status) -> Value {
    let mut v = json!({"service": "spotify", "state": s.state, "user": s.user, "text": null, "url": s.url, "redirect": s.redirect, "sim": s.sim});
    if let (Some(t), Some(v)) = (&s.text, v.as_object_mut()) {
        t.put("text", v);
    }
    v
}

struct Client {
    name: Option<String>,
    access: Access,
    /// Whether it needs no pairing: on the server's own machine, or on a kit's own network.
    trusted: bool,
    /// It may read the play log, and what else needs it (#232): the server's own machine, and a screen made one.
    admin: bool,
    /// On the server's own machine: an admin whatever is said of its name.
    local: bool,
    /// The paired screen it is, by its token.
    screen: Option<String>,
    topics: HashSet<Topic>,
    seq: u64,
    /// Its refusals carry the message's ID (RP-147).
    ids: bool,
}

/// A command with a `REQ` whose reply comes with [`Hub::spotify_done`]: sent again meanwhile it does not run twice, and the
/// reply goes to the connection it was sent on last.
struct Waiting {
    /// The screen, as `replies` has it.
    key: String,
    req: String,
    /// The connection the job names, and the one to answer.
    asked: Id,
    answer: Id,
}

/// The game as the scripts last heard of it.
#[derive(Default)]
struct Seen {
    running: Option<bool>,
    period: u32,
    /// The period is over.
    ended: bool,
    clock: Option<String>,
    /// The most that OVR has had, home and away: a goal that is taken back and comes again is not a new one.
    goals: (u32, u32),
    penalties: (usize, usize),
}

/// What the scripts reach: the hub, while its automation is out of it.
struct Reach<'a> {
    hub: &'a mut Hub,
    out: &'a mut Out,
}

impl Host for Reach<'_> {
    fn send(&mut self, line: &str, led: &Led) -> Result<String, String> {
        let r = line::parse(line);
        let cmd = match r.cmd {
            Err(Refusal::Unknown) => return Err("400 ERROR".into()),
            Err(e) => return Err(format!("{} {} ERROR", e.code(), r.name)),
            // no screen, so nobody to answer by a tag
            Ok(cmd) if r.req.is_some() || !cmd.for_scripts() => {
                return Err(format!("503 {} FAILED", if r.name.is_empty() { "REQ" } else { &r.name }));
            }
            Ok(cmd) => cmd,
        };
        let mut fx = Fx::default();
        self.hub.led = led.clone();
        let mut reply = self.hub.told(NOBODY, &None, &r.name, cmd, self.hub.at, &mut fx, self.out).into_iter();
        self.hub.send(fx, self.out);
        self.hub.led = Led::new();
        match reply.next() {
            Some(l) if !l.starts_with('2') => Err(l),
            // none: Spotify is asked first, and then it is done
            _ => Ok(reply.filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")),
        }
    }

    fn arm(&mut self, from: Addr, then: Then) -> Result<bool, String> {
        self.hub.core.arm(from, then).map_err(|code| format!("{code} PLAY ERROR"))
    }

    fn state(&mut self) -> Value {
        self.hub.for_scripts()
    }

    fn buses(&self) -> Vec<u32> {
        self.hub.core.arena().map(|(c, _)| *c).collect()
    }
}

/// Among what happened: the lanes are others. No script hears it.
const LANES: &str = "lanes";
/// Among what happened: a lane was told to hand over by a command or a file, and the automation is to have it.
const THEN: &str = "then";
/// Among what happened: a lane was taken away.
const REMOVED: &str = "removed";
/// Among what happened: a lane's song ended and handed over.
const HANDED: &str = "handed";
/// No connection has this number.
const NOBODY: Id = 0;

pub struct Hub {
    /// What the arena hears in a live session (#232).
    plays: PlayLog,
    clock: Clock,
    /// The clock by hand as the game has it while it goes, and the wall clock then, ms (#459).
    going: Option<((u64, u64), u64)>,
    /// The hub's time in this step.
    at: u64,
    pub core: Core,
    pub game: Game,
    clients: BTreeMap<Id, Client>,
    next: Id,
    rev: u64,
    /// Per screen (its HELLO name, else its connection): REQ ID → the reply's lines and when.
    replies: HashMap<String, HashMap<String, (Vec<String>, u64)>>,
    /// The commands with a `REQ` that wait for an edge's answer.
    waiting: Vec<Waiting>,
    last_time: u64,
    /// Spotify's status, as the Spotify edge last said; `off` without one.
    spotify: Value,
    /// The network of a portable kit (#147), without its password; null on every other server.
    network: Value,
    /// The streaming tracks whose cover was looked up since the start (#82): each is asked once.
    art_asked: std::collections::HashSet<String>,
    store: Box<dyn Store>,
    /// The state last handed to the store.
    saved: String,
    /// The session loaded or saved last, and the fingerprint of its show then.
    session: Option<String>,
    base: String,
    /// The session's name and "unsaved changes" as the screens last heard.
    told: (Option<String>, bool),
    told_private: bool,
    /// The match's values as last set by hand (OVR's are not saved).
    manual: SavedMatch,
    /// How long the tracks suggested last are, ms, until one is confirmed; never kept.
    found: BTreeMap<String, u64>,
    /// The last warning for the operator (a damaged file, a failed save), until the server restarts.
    warning: Option<Message>,
    /// The paired screens and the PIN.
    pub pairing: Pairing,
    /// The time when `now` was 0, seconds since 1970; 0 when nobody said ([`Hub::born`]).
    born: u64,
    /// Unix seconds at the hub's time 0, for when a screen was last seen.
    pub epoch: u64,
    /// How many songs each lane was told to start (`Audio::Start`): the sound edge counts them too, so a report
    /// about a song that has since been replaced is known for what it is.
    takes: HashMap<Addr, u64>,
    /// The file the venue (the channels) came from, for `setup` in the state; None: no file.
    pub setup_file: Option<String>,
    /// The folder of the venue's own scripts, to show (#335).
    pub scripts_folder: Option<String>,
    automation: Automation,
    /// What the scripts are still to hear, and what led to it.
    happened: VecDeque<(&'static str, Value, Led)>,
    /// What led to the command of a script that is being done; empty for all others.
    led: Led,
    /// The scripts are being called: [`Hub::automation`] is not in its place, so the state is not saved until they are done.
    automating: bool,
    unsaved: bool,
    /// What the scripts are to hear is being told.
    telling: bool,
    /// The lanes that are heard, as the scripts were last told, and the previews, which they are not told of.
    sounding: BTreeSet<String>,
    previews: BTreeSet<String>,
    seen: Seen,
    /// The minute on the clock on the wall.
    minute: String,
    /// The automation was reached, so the screens may have something to hear; and so have its scripts.
    touched: bool,
    new_scripts: bool,
    /// The instances as the screens last heard.
    told_automation: Value,
    /// The alerts told, with when they go.
    told_alerts: BTreeMap<String, (u64, Value)>,
    /// The port where sound goes to and from the desks (`/sound`, #90), when it does: HELLO tells it.
    pub sound_port: Option<u16>,
}

impl Hub {
    /// A hub with its state in memory only (tests, and trying it by hand); see [`Hub::with_store`].
    pub fn new(core: Core) -> Hub {
        let mut h = Hub {
            core,
            game: Game::default(),
            clients: BTreeMap::new(),
            next: 1,
            rev: 0,
            replies: HashMap::new(),
            waiting: Vec::new(),
            last_time: 0,
            spotify: spotify_json(&spotify::Status::off("This server plays no Spotify")),
            network: Value::Null,
            art_asked: Default::default(),
            store: Box::new(MemStore::default()),
            saved: String::new(),
            session: None,
            base: String::new(),
            told: (None, false),
            told_private: false,
            plays: PlayLog::new(LogFile::default(), &Stamp::utc(0)).0,
            clock: Box::new(Stamp::utc),
            going: None,
            at: 0,
            manual: SavedMatch::default(),
            found: BTreeMap::new(),
            warning: None,
            pairing: Pairing::fixed(),
            born: 0,
            epoch: 0,
            takes: HashMap::new(),
            setup_file: None,
            scripts_folder: None,
            automation: Automation::new(),
            happened: VecDeque::new(),
            led: Led::new(),
            automating: false,
            unsaved: false,
            telling: false,
            sounding: BTreeSet::new(),
            previews: BTreeSet::new(),
            seen: Seen::default(),
            minute: String::new(),
            touched: false,
            new_scripts: false,
            told_automation: json!([]),
            told_alerts: BTreeMap::new(),
            sound_port: None,
        };
        h.base = state::fingerprint(&h.show());
        h
    }

    /// What the time was, seconds since 1970, when `now` was 0: for when a track was first seen (#134).
    pub fn born(mut self, unix: u64) -> Hub {
        self.born = unix;
        self
    }

    pub fn plays(&self) -> &PlayLog {
        &self.plays
    }

    /// The time on the wall, for the play log; before [`Hub::with_store`].
    pub fn with_clock(mut self, clock: Clock) -> Hub {
        self.clock = clock;
        self
    }

    /// Keep the state and the sessions in `store`.
    pub fn with_store(mut self, store: Box<dyn Store>) -> Hub {
        self.store = store;
        let (plays, bad) = PlayLog::new(self.store.play_log(), &(self.clock)(0));
        self.plays = plays;
        if let Some(e) = bad {
            self.warn(msg!("playlog.problem", why = e));
        }
        // A damaged file: nobody is paired, and the operator is told.
        if let Err(e) = self.store.screens().and_then(|json| json.map(|j| self.pairing.load(&j)).unwrap_or(Ok(()))) {
            self.warn(msg!("pairing.unreadable", why = e));
        }
        // The streaming tracks learned before (#42). Losing them costs only lookups again: no warning for the
        // operator, a line in the log.
        let tracks = self.store.tracks().and_then(|j| j.map(|j| serde_json::from_str::<state::Tracks>(&j).map_err(|e| e.to_string())).transpose());
        match tracks {
            Ok(Some(t)) => {
                for t in t.tracks.into_iter().filter(|t| is_spotify(&t.clip)) {
                    self.core.media.entry(t.clip).or_insert(ClipInfo {
                        length: t.length,
                        title: t.title,
                        artist: t.artist,
                        art: t.art,
                        added: t.added,
                        ..Default::default()
                    });
                }
            }
            Ok(None) => {}
            Err(e) => eprintln!("the streaming tracks learned before are not read: {e}"),
        }
        // The files' Spotify tracks (#176). They were confirmed by hand: the operator is told when they are lost.
        let matches = self.store.matches().and_then(|j| j.map(|j| serde_json::from_str::<state::Matches>(&j).map_err(|e| e.to_string())).transpose());
        match matches {
            Ok(m) => {
                let m = m.unwrap_or_default();
                (self.core.matches, self.core.other) = (m.matches, m.other);
            }
            Err(e) => {
                self.warn(msg!("matches.unreadable", why = e));
            }
        }
        let venues = self.store.venues().and_then(|j| j.map(|j| serde_json::from_str::<Venues>(&j).map_err(|e| e.to_string())).transpose());
        match venues {
            Ok(v) => self.core.venues = v.unwrap_or_default(),
            Err(e) => {
                self.warn(msg!("venues.unreadable", why = e));
            }
        }
        self.core.venues_changed(&mut Fx::default());
        self
    }

    /// Every streaming track known, by title (then artist, then clip): `STREAMING TRACKS` (#42).
    fn streaming_tracks(&self) -> Vec<state::SavedTrack> {
        let mut v: Vec<state::SavedTrack> = self
            .core
            .media
            .iter()
            .filter(|(c, _)| is_spotify(c))
            .map(|(c, i)| state::SavedTrack {
                clip: c.clone(),
                title: i.title.clone(),
                artist: i.artist.clone(),
                length: i.length,
                art: i.art.clone(),
                added: i.added,
            })
            .collect();
        let key = |t: &state::SavedTrack| (t.title.as_deref().unwrap_or("").to_lowercase(), t.artist.as_deref().unwrap_or("").to_lowercase());
        v.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.clip.cmp(&b.clip)));
        v
    }

    /// Pair with these: the operating system's random bytes in the server.
    pub fn with_pairing(mut self, pairing: Pairing) -> Hub {
        let screens = self.pairing.to_json();
        self.pairing = pairing;
        self.pairing.load(&screens).expect("our own JSON");
        self
    }

    fn wall(&self, now: u64) -> u64 {
        self.epoch + now / 1000
    }

    fn save_screens(&mut self, out: &mut Out) {
        if let Err(e) = self.store.put_screens(self.pairing.to_json()) {
            self.warn_into(msg!("save.failed", why = e), out);
        }
    }

    /// Start from a saved state, nothing playing. Gives the audio instructions for its levels and curves.
    pub fn restore(&mut self, st: state::State) -> Vec<Audio> {
        let lost = state::channels_missing(&self.core, &st.show);
        if !lost.is_empty() {
            let list = lost.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
            self.warn(match lost.len() {
                1 => msg!("state.channel_left_out", channel = list),
                _ => msg!("state.channels_left_out", channels = list),
            });
        }
        let mut audio = state::apply_mixer(&mut self.core, &st.mixer);
        audio.extend(state::apply_master(&mut self.core, st.master));
        audio.extend(state::apply_pfl(&mut self.core, st.pfl));
        let adapters = st.adapters();
        self.game.formats = st.formats.clone();
        self.core.points = st.points;
        self.core.sponsors = st.sponsors.into_iter().filter(|(_, n)| crate::line::sponsor(n)).collect();
        (self.core.check, self.core.uncovered) = (st.check, st.uncovered);
        for (old, now) in st.renamed {
            self.core.renamed.entry(old).or_insert(now);
        }
        audio.extend(state::apply_gains(&mut self.core, &st.gains));
        audio.extend(state::apply_levels(&mut self.core, st.levels));
        audio.extend(state::apply_show(&mut self.core, &st.show));
        state::apply_match(&mut self.game, &st.show.match_);
        // Without any saved, they stay as the server was started (`default.toml`, `--ovr`).
        if let Some(a) = adapters {
            (self.game.gametime, self.game.matchdata) = a;
        }
        self.manual = st.show.match_.clone();
        // The clock by hand went when the server stopped, and the game has gone on since (#459).
        if let Some((wall, said)) = st.going.filter(|_| self.game.gametime.is_none() || !self.game.connected) {
            let away = (self.clock)(self.at).ms.saturating_sub(wall);
            let on = self.game.go_on(said, away);
            self.warn(if on { msg!("game.clock_went_on") } else { msg!("game.clock_stands") });
        }
        self.see_game(true);
        // Before the scripts are told: what they do is saved at once, and then with the session's name (#375).
        (self.session, self.base) = (st.session, st.base);
        self.with_automation(&mut Out::default(), |a, h, now, at| a.replace(&st.show.automation, h, now, at));
        self.thens(None);
        self.automate(&mut Out::default());
        self.told = (self.session.clone(), self.modified());
        // what was read of a clock by hand is written over at the next change, or the next start would tell of it again
        self.saved = if st.going.is_some() { String::new() } else { self.state_json() };
        audio
    }

    /// Tell every screen something the operator should know (topic STATE), and keep it in the state.
    pub fn warn(&mut self, message: Message) -> Out {
        let mut out = Out::default();
        self.warn_into(message, &mut out);
        out
    }

    fn warn_into(&mut self, message: Message, out: &mut Out) {
        eprintln!("warning: {message}");
        self.warning = Some(message.clone());
        self.rev += 1;
        let mut body = Map::new();
        message.put("message", &mut body);
        let e = Event { name: "WARNING", topic: Topic::State, body };
        self.broadcast(&e, true, out);
    }

    /// Write the state to disk now: before the server stops, and what plays ends with it.
    pub fn flush(&mut self) {
        self.plays.end_all("SERVER STOPPED", self.at, &(self.clock)(self.at));
        self.store.flush();
    }

    /// The show as it is: what a session holds.
    fn show(&mut self) -> state::Show {
        if self.game.gametime.is_none() || !self.game.connected || self.game.time_set {
            self.manual = SavedMatch {
                game: self.game.game.clone(),
                score: self.game.time.score,
                period: self.game.time.period,
                clock: self.game.time.clock.clone(),
                ..SavedMatch::default()
            };
        } else {
            self.manual.game = self.game.game.clone();
        }
        let saved = |t: &Option<crate::ovr::Team>| t.as_ref().map(state::SavedTeam::from);
        (self.manual.home, self.manual.away) = (saved(&self.game.hand.0), saved(&self.game.hand.1));
        self.manual.format = Some(&self.game.format).filter(|f| **f != Format::default()).cloned();
        state::Show { automation: self.automation.saved(), ..state::show(&self.core, &self.manual) }
    }

    /// The show's fingerprint. A clock by hand that has gone on by itself is no change of anybody's: it counts as when it was
    /// started (#477).
    fn print(&mut self) -> String {
        let mut show = self.show();
        if let Some(from) = &self.game.from {
            show.match_.clock = Some(from.clone());
        }
        state::fingerprint(&show)
    }

    fn modified(&mut self) -> bool {
        self.print() != self.base
    }

    /// When the clock by hand was started, on the wall clock, and what it said then: read once for each start, so that the state
    /// is the same for as long as it goes.
    fn going(&mut self) -> Option<(u64, u64)> {
        let is = self.game.going();
        if is != self.going.map(|g| g.0) {
            self.going = is.map(|g| (g, (self.clock)(self.at).ms.saturating_sub(self.at.saturating_sub(g.0))));
        }
        self.going.map(|((_, said), wall)| (wall, said))
    }

    fn state_json(&mut self) -> String {
        let st = state::State {
            version: state::VERSION,
            session: self.session.clone(),
            base: self.base.clone(),
            mixer: state::mixer(&self.core),
            master: (self.core.main != 1.0).then_some(self.core.main),
            pfl: state::pfl(&self.core),
            adapters: Some(state::SavedAdapters { gametime: self.game.gametime, matchdata: self.game.matchdata }),
            going: self.going(),
            formats: self.game.formats.clone(),
            ovr: None,
            points: self.core.points.clone(),
            gains: self.core.gains.clone(),
            sponsors: self.core.sponsors.clone(),
            levels: self.core.levels.clone(),
            check: self.core.check.clone(),
            uncovered: self.core.uncovered.clone(),
            renamed: self.core.renamed.clone(),
            show: self.show(),
        };
        serde_json::to_string_pretty(&st).expect("the state as JSON")
    }

    /// After a change: the state to the store when it is new, and `SESSION` when the session's name or "unsaved
    /// changes" is news.
    fn persist(&mut self, out: &mut Out) {
        if self.automating {
            self.unsaved = true;
            return;
        }
        let json = self.state_json();
        if json != self.saved {
            self.saved = json.clone();
            self.store.put_state(json);
        }
        let now = (self.session.clone(), self.modified());
        if now != self.told || self.plays.private() != self.told_private {
            (self.told, self.told_private) = (now, self.plays.private());
            self.rev += 1;
            let e = Event { name: "SESSION", topic: Topic::State, body: self.session_json().as_object().expect("object").clone() };
            self.broadcast(&e, true, out);
        }
    }

    fn session_json(&mut self) -> Value {
        let mut v = json!({"name": self.session, "modified": self.modified()});
        if self.plays.private() {
            v["private"] = true.into();
        }
        v
    }

    /// The whole state, as SUBSCRIBE and INFO give it.
    fn full_state(&mut self, now: u64) -> Map<String, Value> {
        let mut state = match self.core.info(None, now) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        self.game.state(&mut state);
        state.insert("session".into(), self.session_json());
        state.insert("warning".into(), Value::Null);
        if let Some(w) = &self.warning {
            w.put("warning", &mut state);
        }
        state.insert("streaming".into(), self.streaming_json());
        state.insert("setup".into(), self.setup_json());
        state.insert("network".into(), self.network.clone());
        // left out when there is none
        if !self.automation.is_empty() {
            state.insert("automation".into(), self.automation.json());
        }
        let alerts = self.automation.alerts(now);
        if !alerts.is_empty() {
            state.insert("alerts".into(), alerts.into_iter().map(|a| alert_as_of(a, now)).collect());
        }
        state
    }

    /// Every streaming service's status by its name, as `STREAMING` and the state give it (only Spotify is built).
    fn streaming_json(&self) -> Value {
        json!({"spotify": self.spotify})
    }

    /// The venue as the server read it: the file, and what to tell the operator when it set up no channels.
    fn setup_json(&self) -> Value {
        let file = self.setup_file.as_deref().unwrap_or("default.toml");
        let mut v = Map::from_iter([("file".to_string(), json!(self.setup_file)), ("message".to_string(), Value::Null)]);
        if self.core.channels.is_empty() {
            msg!("setup.no_channels", file = file).put("message", &mut v);
        }
        v.into()
    }

    /// A screen on the server's own machine: trusted.
    pub fn connect(&mut self) -> Id {
        self.connect_from(true)
    }

    /// A screen that needs no pairing, but is not on the server's own machine (a kit's own network): no admin.
    pub fn connect_guest(&mut self) -> Id {
        let id = self.connect_from(true);
        let c = self.clients.get_mut(&id).expect("client");
        (c.admin, c.local) = (false, false);
        id
    }

    /// A screen from another computer (not `trusted`) may do nothing until it is paired.
    pub fn connect_from(&mut self, trusted: bool) -> Id {
        let id = self.next;
        self.next += 1;
        let access = if trusted { Access::Full } else { Access::None };
        self.clients.insert(
            id,
            Client { name: None, access, trusted, admin: trusted, local: trusted, screen: None, topics: HashSet::new(), seq: 0, ids: false },
        );
        id
    }

    /// A program that shows a paired screen's token with every request (MCP, #318): that screen's rights, but no admin's. It does not take
    /// the screen's place, as HELLO would. None: no screen has that token.
    #[cfg(feature = "mcp")]
    pub fn connect_paired(&mut self, token: &str) -> Option<Id> {
        let (name, readonly) = self.pairing.screen(token).map(|s| (s.name.clone(), s.readonly))?;
        let id = self.connect_from(false);
        let c = self.clients.get_mut(&id)?;
        c.access = if readonly { Access::ReadOnly } else { Access::Full };
        c.screen = Some(name);
        Some(id)
    }

    /// Is this one let in: trusted, or paired?
    pub fn let_in(&self, id: Id) -> bool {
        self.clients.get(&id).is_some_and(|c| c.access != Access::None)
    }

    /// Whether this screen may send this line now (lines that do not parse are answered by the hub).
    pub fn allowed(&self, id: Id, text: &str) -> bool {
        match line::parse(text).cmd {
            Ok(cmd) => self.clients.get(&id).is_some_and(|c| may(c, &cmd)),
            Err(_) => true,
        }
    }

    pub fn disconnect(&mut self, id: Id) {
        self.clients.remove(&id);
        self.replies.remove(&format!("#{id}"));
    }

    fn key(&self, id: Id) -> String {
        match self.clients.get(&id).and_then(|c| c.name.clone()) {
            Some(n) => format!("@{n}"),
            None => format!("#{id}"),
        }
    }

    /// One line from a screen.
    pub fn line(&mut self, id: Id, text: &str, now: u64) -> Out {
        self.request(id, line::parse(text), now)
    }

    /// A line that was no text (not UTF-8), with what could not be read replaced: refused as any that is not understood (#361).
    pub fn garbled(&mut self, id: Id, text: &str, now: u64) -> Out {
        let r = line::parse(text);
        self.request(id, line::Request { cmd: Err(Refusal::Unknown), ..r }, now)
    }

    fn request(&mut self, id: Id, r: line::Request, now: u64) -> Out {
        let mut out = self.tick(now);
        if !self.clients.contains_key(&id) {
            return out;
        }
        if let Some(req) = &r.req {
            let key = self.key(id);
            if let Some((lines, _)) = self.replies.get(&key).and_then(|m| m.get(req)) {
                // A resend: the same reply, and the command does not run again.
                out.lines.extend(lines.iter().map(|l| (id, l.clone())));
                return out;
            }
            if let Some(w) = self.waiting.iter_mut().find(|w| w.key == key && w.req == *req) {
                w.answer = id;
                return out;
            }
        }
        let mut fx = Fx::default();
        let mut reply: Vec<String> = match r.cmd {
            Err(Refusal::Unknown) => vec!["400 ERROR".into(), r.text.clone()],
            Err(e) => {
                let words = line::split(&r.text).filter(|_| e == Refusal::Bad);
                let reply = match words.and_then(|w| why::misread(&r.name, w.get(1..)?)) {
                    Some(why) => self.refused(id, e.code(), &r.name, why),
                    None => format!("{} {} ERROR", e.code(), r.name),
                };
                vec![reply]
            }
            // Not paired, or a read-only screen: as the spec's LOCK refuses a command, 503.
            Ok(cmd) if !may(&self.clients[&id], &cmd) => vec![format!("503 {} FAILED", r.name)],
            Ok(cmd) => self.told(id, &r.req, &r.name, cmd, now, &mut fx, &mut out),
        };
        if reply.is_empty() {
            // Waiting for Spotify: the reply comes with `spotify_done`.
            if let Some(req) = r.req {
                self.waiting.push(Waiting { key: self.key(id), req, asked: id, answer: id });
            }
            return out;
        }
        // What a command says of itself never makes a line more (#363).
        for l in reply.iter_mut().filter(|l| l.contains(char::is_control)) {
            *l = l.replace(char::is_control, " ");
        }
        if let Some(req) = &r.req {
            reply[0] = format!("RES {req} {}", reply[0]);
            let key = self.key(id);
            self.replies.entry(key).or_default().insert(req.clone(), (reply.clone(), now));
        }
        out.lines.extend(reply.into_iter().map(|l| (id, l)));
        self.send(fx, &mut out);
        self.persist(&mut out);
        out
    }

    /// [`Hub::run`], and a refusal that is a code alone gets its reason (#372).
    #[allow(clippy::too_many_arguments)]
    fn told(&mut self, id: Id, req: &Option<String>, name: &str, cmd: Command, now: u64, fx: &mut Fx, out: &mut Out) -> Vec<String> {
        // these say themselves what is wrong, and what they hold can be long
        if matches!(cmd, Command::GameType(_) | Command::Venue(VenueOp::Import(_)) | Command::Automation(_)) {
            return self.run(id, req, name, cmd, now, fx, out);
        }
        let mut reply = self.run(id, req, name, cmd.clone(), now, fx, out);
        if let Some(head) = reply.first_mut() {
            let code = head.split(' ').next().and_then(|c| c.parse().ok()).filter(|c| *c >= 400);
            let bare = head.ends_with(&format!(" {name} ERROR")) || head.ends_with(&format!(" {name} FAILED"));
            if let Some(why) = code.filter(|_| bare).and_then(|c| why::refused(&self.core, &cmd, c)) {
                let ids = self.clients.get(&id).is_some_and(|c| c.ids);
                *head = format!("{head} {}", if ids { Value::from(why).to_string() } else { why.to_string() });
            }
        }
        reply
    }

    /// A refusal with its reason: in words, or as `{"id":…,"values":{…},"text":…}` for a screen that asked for it (`MESSAGES IDS`, RP-147).
    fn refused(&self, id: Id, code: u16, name: &str, why: Message) -> String {
        let why = if self.clients.get(&id).is_some_and(|c| c.ids) { Value::from(why).to_string() } else { why.to_string() };
        format!("{code} {name} ERROR {why}")
    }

    /// Run a command; no lines when it waits for Spotify.
    #[allow(clippy::too_many_arguments)]
    fn run(&mut self, id: Id, req: &Option<String>, name: &str, mut cmd: Command, now: u64, fx: &mut Fx, out: &mut Out) -> Vec<String> {
        // A press on a screen or a deck uses the armed transition; a script only when it asks (#419).
        if let Command::Play { clip: None, mix: None, transition: t @ None, .. } = &mut cmd {
            *t = (id != NOBODY).then_some(Uses::Armed);
        }
        let ok = |code: u16| format!("{code} {name} OK");
        // The headphones: what cannot be heard there is refused, with the reason, and never goes to the arena instead (#215).
        if let Some(why) = self.core.pfl_silent().filter(|_| cmd.listens() || cmd.pfl() && self.core.player().is_none()) {
            return vec![self.refused(id, 403, name, why)];
        }
        let spotify_on = self.spotify["state"] != "off";
        let job = |op| Job { client: id, req: req.clone(), name: name.to_string(), op };
        // A Spotify track not yet in the media index: its length comes from Spotify first.
        if let Some(clip) = new_spotify_clip(&cmd).filter(|c| spotify_on && !self.core.media.contains_key(*c)) {
            if spotify::parse_link(clip).is_some_and(|l| l.kind == spotify::Kind::Track && l.uri() == clip) {
                out.jobs.push(job(JobOp::Length { clip: clip.to_string(), then: cmd.clone() }));
                return Vec::new();
            }
        }
        match cmd {
            Command::Streaming(StreamingOp::Status) => vec![ok(201), self.streaming_json().to_string()],
            // Only Spotify is built (#39): another service is not available here.
            Command::Streaming(StreamingOp::Service(s, _)) if s != "SPOTIFY" => vec![format!("404 {name} ERROR")],
            // A link no service knows.
            Command::Streaming(StreamingOp::Link(l)) if spotify::parse_link(&l).is_none() => vec![format!("403 {name} ERROR")],
            Command::Streaming(StreamingOp::Service(_, ServiceOp::Status)) => vec![ok(201), self.spotify.to_string()],
            // What is known is known with the service off too.
            Command::Streaming(StreamingOp::Tracks) => reply_lines(
                name,
                Reply::List(
                    self.streaming_tracks()
                        .into_iter()
                        .map(|t| {
                            let mut v = track_json(&t.clip, t.title.as_deref(), t.artist.as_deref(), t.length, t.art.as_deref());
                            if t.added > 0 {
                                v["added"] = t.added.into();
                            }
                            if self.core.away(&t.clip, None) {
                                v["away"] = true.into();
                            }
                            v.to_string()
                        })
                        .collect(),
                ),
            ),
            // Spotify gives no sound to read ahead of time.
            Command::Waveform(clip, _) if streams(&clip) || !self.core.media.contains_key(&clip) => {
                vec![format!("404 {name} ERROR")]
            }
            Command::Waveform(clip, part) => {
                out.jobs.push(job(JobOp::Waveform(clip, part)));
                Vec::new()
            }
            // A streaming track's cover has an address (`art` in CINF); this is for the files.
            Command::Thumbnail(clip) if streams(&clip) || !self.core.media.contains_key(&clip) => {
                vec![format!("404 {name} ERROR")]
            }
            Command::Thumbnail(clip) => {
                out.jobs.push(job(JobOp::Thumbnail(clip)));
                Vec::new()
            }
            // Only a file has a Spotify track to find: 404 for no such file, 403 for one with no mark (a demo clip).
            Command::Streaming(StreamingOp::Find(clip) | StreamingOp::Match(clip, _)) if is_spotify(&clip) || self.core.file(&clip).is_none() => {
                vec![format!("404 {name} ERROR")]
            }
            Command::Streaming(StreamingOp::Match(clip, to)) => match self.match_file(&clip, to.as_deref(), fx) {
                Ok(()) => vec![ok(202)],
                Err(code) => vec![format!("{code} {name} ERROR")],
            },
            Command::Streaming(_) if !spotify_on => vec![format!("503 {name} FAILED")],
            Command::Streaming(op) => {
                out.jobs.push(job(match op {
                    StreamingOp::Service(_, ServiceOp::Login) => JobOp::Login,
                    StreamingOp::Service(_, ServiceOp::Code(u)) => JobOp::Code(u),
                    StreamingOp::Service(_, ServiceOp::Logout) => JobOp::Logout,
                    StreamingOp::Link(l) => JobOp::Link(l),
                    StreamingOp::Find(clip) => {
                        let i = self.core.file(&clip).expect("asked above");
                        let title = i.title.clone().unwrap_or_else(|| clip.rsplit('/').next().unwrap_or(&clip).to_string());
                        JobOp::Find(spotify::Wanted { title, artist: i.artist.clone().unwrap_or_default(), ms: i.length, isrc: i.isrc.clone() })
                    }
                    StreamingOp::Match(..) | StreamingOp::Status | StreamingOp::Tracks | StreamingOp::Service(_, ServiceOp::Status) => {
                        unreachable!("answered above")
                    }
                }));
                Vec::new()
            }
            // Only a kit's network is the server's to change.
            Command::Network(_) if self.network.is_null() => vec![format!("501 {name} FAILED")],
            Command::Network(op) => {
                out.jobs.push(job(JobOp::Network(op)));
                Vec::new()
            }
            Command::Venue(op) => match self.venue_op(op, fx) {
                Ok(r) => reply_lines(name, r),
                Err(code) => vec![format!("{code} {name} {}", if code >= 500 { "FAILED" } else { "ERROR" })],
            },
            // Before every file is read, some would be missing from it.
            Command::MediaExport(_) if self.core.reading.is_some() => vec![format!("503 {name} FAILED")],
            Command::MediaExport(venue) => vec![ok(201), self.export(&venue, now).to_string()],
            Command::Hello { version, name: who, token } => {
                if version != crate::PROTOCOL {
                    return vec![format!("403 {name} ERROR")];
                }
                let c = &self.clients[&id];
                let sound = self.sound_port;
                let hello = |access: Access, admin: bool| {
                    let mut v = json!({"server": crate::SERVER, "protocol": crate::PROTOCOL, "access": access.as_str()});
                    if admin {
                        v["admin"] = true.into();
                    }
                    if let Some(p) = sound {
                        v["sound"] = p.into();
                    }
                    vec![ok(201), v.to_string()]
                };
                match token.as_deref().map(|t| self.pairing.screen(t).map(|s| (s.name.clone(), s.readonly, s.admin))) {
                    // A paired screen: its token, under its own name.
                    Some(Some((paired, readonly, admin))) if paired == who => {
                        let wall = self.wall(now);
                        self.pairing.seen(&paired, wall);
                        self.save_screens(out);
                        let c = self.clients.get_mut(&id).expect("client");
                        c.screen = Some(paired);
                        c.admin |= admin;
                        if !c.trusted {
                            c.access = if readonly { Access::ReadOnly } else { Access::Full };
                        }
                    }
                    // On the server's own machine a token is not needed.
                    _ if c.trusted => {}
                    // A token not known (forgotten with UNPAIR), or another screen's: pair again.
                    Some(_) => return vec![format!("503 {name} FAILED")],
                    // Not paired: it may pair, but not take a name (nor a screen's place, nor its replies).
                    None if c.access == Access::None => return hello(Access::None, false),
                    None => {}
                }
                // The same screen again: the older connection is closed, its remembered replies carry over.
                let older: Vec<Id> = self.clients.iter().filter(|(i, c)| **i != id && c.name.as_deref() == Some(&who)).map(|(i, _)| *i).collect();
                for o in older {
                    self.clients.remove(&o);
                    out.close.push(o);
                }
                let mine = self.replies.remove(&format!("#{id}")).unwrap_or_default();
                self.replies.entry(format!("@{who}")).or_default().extend(mine);
                for w in self.waiting.iter_mut().filter(|w| w.key == format!("#{id}")) {
                    w.key = format!("@{who}");
                }
                let c = self.clients.get_mut(&id).expect("client");
                c.name = Some(who);
                hello(c.access, c.admin)
            }
            Command::Pair(None) => match self.pairing.pin(now) {
                (Some(pin), left) => vec![ok(201), json!({"pin": pin, "seconds": left.div_ceil(1000)}).to_string()],
                // Closed after wrong PINs: when the next one comes.
                (None, left) => vec![ok(201), json!({"pin": null, "seconds": left.div_ceil(1000)}).to_string()],
            },
            Command::Pair(Some(PairWith { pin, name: screen, readonly })) => {
                let wall = self.wall(now);
                match self.pairing.pair(&pin, &screen, readonly, now, wall) {
                    Ok(token) => {
                        eprintln!("paired the screen {screen:?}{}", if readonly { " (read only)" } else { "" });
                        self.save_screens(out);
                        // A screen paired again under this name: its old token is gone, and so is its connection.
                        for (i, c) in self.clients.iter_mut() {
                            if c.screen.as_deref() == Some(&screen) && !c.local {
                                c.admin = false;
                            }
                            if *i != id && c.screen.as_deref() == Some(&screen) {
                                c.screen = None;
                                if !c.trusted {
                                    c.access = Access::None;
                                    out.close.push(*i);
                                }
                            }
                        }
                        let c = self.clients.get_mut(&id).expect("client");
                        c.screen = Some(screen.clone());
                        if !c.trusted {
                            c.access = if readonly { Access::ReadOnly } else { Access::Full };
                        }
                        vec![ok(201), json!({"name": screen, "token": token, "readonly": readonly}).to_string()]
                    }
                    Err(e) => {
                        eprintln!("pairing refused: {}", if e.code() == 503 { "closed after wrong PINs" } else { "a wrong PIN or name" });
                        vec![format!("{} {name} {}", e.code(), if e.code() >= 500 { "FAILED" } else { "ERROR" })]
                    }
                }
            }
            Command::Paired => {
                let connected: HashSet<&str> = self.clients.values().filter_map(|c| c.screen.as_deref()).collect();
                reply_lines(
                    name,
                    Reply::List(
                        self.pairing
                            .screens()
                            .iter()
                            .map(|s| {
                                let mut v = json!({"name": s.name, "readonly": s.readonly, "paired": s.paired, "last_seen": s.last_seen, "connected": connected.contains(s.name.as_str())});
                                if s.admin {
                                    v["admin"] = true.into();
                                }
                                v.to_string()
                            })
                            .collect(),
                    ),
                )
            }
            Command::Admin(screen, on) => {
                if let Err(code) = self.pairing.admin(&screen, on) {
                    return vec![format!("{code} {name} ERROR")];
                }
                eprintln!("the screen {screen:?} is {} admin", if on { "an" } else { "no longer an" });
                self.save_screens(out);
                for c in self.clients.values_mut().filter(|c| c.screen.as_deref() == Some(&screen)) {
                    c.admin = on || c.local;
                }
                // Every screen hears it, and the one it is about knows its name.
                fx.ev("ADMIN", json!({"name": screen, "admin": on}));
                vec![ok(202)]
            }
            Command::PlayLog(PlayLogOp::Status) => vec![ok(201), self.plays.json().to_string()],
            Command::PlayLog(op) => {
                out.jobs.push(job(JobOp::PlayLog(op, self.plays.file())));
                Vec::new()
            }
            Command::Unpair(screen) => {
                if !self.pairing.unpair(&screen) {
                    return vec![format!("404 {name} ERROR")];
                }
                eprintln!("forgot the screen {screen:?}");
                self.save_screens(out);
                // Its connections end; from another computer it must pair again.
                for (i, c) in &self.clients {
                    if c.screen.as_deref() == Some(&screen) && !c.trusted {
                        out.close.push(*i);
                    }
                }
                for c in self.clients.values_mut() {
                    if c.screen.as_deref() == Some(&screen) {
                        c.screen = None;
                        c.admin = c.local;
                        // Nothing more from it, even what it sends before the connection is gone.
                        if !c.trusted {
                            c.access = Access::None;
                        }
                    }
                }
                vec![ok(202)]
            }
            Command::Subscribe(topics) => {
                let c = self.clients.get_mut(&id).expect("client");
                c.topics.extend(topics);
                let seq = c.seq;
                let mut state = Map::new();
                state.insert("seq".into(), seq.into());
                state.insert("rev".into(), self.rev.into());
                state.extend(self.full_state(now));
                vec![ok(201), Value::Object(state).to_string()]
            }
            Command::Info(None) => vec![ok(201), Value::Object(self.full_state(now)).to_string()],
            Command::GameType(op) => match self.gametype_op(op, id, now, fx, out) {
                Ok(json) => vec![ok(201), json.to_string()],
                Err(r) => vec![self.refused(id, r.code, name, r.why)],
            },
            Command::Automation(op) => match self.automation_op(op, out) {
                Ok(reply) => reply_lines(name, reply),
                Err((500, why)) => vec![format!("500 {name} FAILED {why}")],
                Err((code, why)) => vec![self.refused(id, code, name, why)],
            },
            Command::Session(op) => match self.session_op(op, now, fx, out) {
                Ok(reply) => reply_lines(name, reply),
                Err(500) => vec![format!("500 {name} FAILED")],
                Err(code) => vec![format!("{code} {name} ERROR")],
            },
            Command::Match(op) => match self.game.apply(&op) {
                Ok((reply, events)) => {
                    fx.events = events;
                    reply_lines(name, reply)
                }
                // 5xx: the server could not (not built, the site not read).
                Err(code) if code >= 500 => vec![format!("{code} {name} FAILED")],
                Err(code) => vec![format!("{code} {name} ERROR")],
            },
            Command::Unsubscribe => {
                self.clients.get_mut(&id).expect("client").topics.clear();
                vec![ok(202)]
            }
            Command::Ping(tok) => vec![
                ok(201),
                match tok {
                    Some(t) => format!("PONG {}", line::quote(&t)),
                    None => "PONG".into(),
                },
            ],
            Command::Messages(ids) => {
                self.clients.get_mut(&id).expect("client").ids = ids;
                vec![ok(202)]
            }
            Command::Version => vec![ok(201), crate::SERVER.into()],
            Command::Bye => {
                out.close.push(id);
                vec![ok(202)]
            }
            Command::NotBuilt => vec![format!("501 {name} FAILED")],
            cmd => match self.core.apply(&cmd, now) {
                Ok((reply, f)) => {
                    *fx = f;
                    if matches!(cmd, Command::Transition(Some(_))) && fx.events.iter().any(|e| e.name == "TRANSITION") {
                        self.happen("transition_armed", automation::in_seconds(self.core.transition.json()));
                    }
                    if let Command::Lane(LaneOp::Remove(a)) = &cmd {
                        self.happened.push_back((REMOVED, a.to_string().into(), Led::new()));
                    }
                    if let Command::Lane(LaneOp::Add { addr, look, .. } | LaneOp::Set { addr, look, .. }) = &cmd {
                        if look.then.is_some() {
                            self.thens(Some(*addr));
                        }
                    }
                    if let Command::Play { addr, clip: None, .. } = &cmd {
                        if id != NOBODY {
                            self.happen("pressed", json!({"lane": addr.to_string()}));
                        }
                    }
                    if let Command::Lane(LaneOp::Move(from, to)) = &cmd {
                        if from != to {
                            // the whole state says all of the lane there; nothing of it before that, no screen knows it yet
                            let there = Some(Value::from(to.to_string()));
                            fx.events.retain(|e| e.body.get("layer") != there.as_ref());
                            let (from, to) = (*from, *to);
                            self.with_automation(out, |a, h, now, at| a.lane_moved(from, to, h, now, at));
                            self.whole(now, fx);
                        }
                    }
                    reply_lines(name, reply)
                }
                Err(code) => {
                    // A lane on a channel the venue lacks: the reason, for the one setting it up.
                    vec![match &cmd {
                        Command::Lane(LaneOp::Add { addr, .. }) if code == 401 && !self.core.channels.contains_key(&addr.channel) => {
                            self.refused(id, code, name, msg!("channel.missing", channel = addr.channel))
                        }
                        _ => format!("{code} {name} ERROR"),
                    }]
                }
            },
        }
    }

    fn session_op(&mut self, op: SessionOp, now: u64, fx: &mut Fx, out: &mut Out) -> Result<Reply, u16> {
        match op {
            SessionOp::Info => Ok(Reply::One(self.session_json().to_string())),
            // With the teams shown when it was saved (else those set by hand) and how many songs and lanes it holds (#77).
            SessionOp::List => Ok(Reply::List(
                self.store
                    .list()
                    .into_iter()
                    .map(|f| {
                        let m = &f.show.match_;
                        let (home, away) = f.teams.clone().unwrap_or((m.home.clone(), m.away.clone()));
                        let team = |t: Option<state::SavedTeam>| t.map_or(Value::Null, |t| json!({"name": t.name, "code": t.code}));
                        let lanes = f.show.lanes.values().flat_map(|l| l.values());
                        let songs: usize = lanes.clone().map(|l| l.cued.iter().count() + l.waiting.len() + l.played.len()).sum();
                        json!({
                            "name": f.name, "saved": f.saved, "game": m.game, "score": {"home": m.score.0, "away": m.score.1},
                            "home": team(home), "away": team(away), "songs": songs, "lanes": lanes.count(),
                        })
                        .to_string()
                    })
                    .collect(),
            )),
            SessionOp::Save { name, overwrite } => {
                let name = match name {
                    Some(n) => state::check_name(&n).ok_or(403u16)?,
                    None => self.session.clone().ok_or(402u16)?,
                };
                if !overwrite && self.store.exists(&name) {
                    return Err(403);
                }
                let show = self.show();
                let base = self.print();
                let shown = |side: &str| serde_json::from_value::<state::SavedTeam>(self.game.json()[side].clone()).ok();
                let teams = Some((shown("home"), shown("away")));
                if let Err(e) = self.store.write(SessionFile { version: state::VERSION, name: name.clone(), saved: 0, show, teams }) {
                    self.warn_into(msg!("save.failed", why = e), out);
                    return Err(500);
                }
                self.session = Some(name);
                self.base = base;
                Ok(Reply::Ok)
            }
            SessionOp::Load { name, fresh } => {
                if self.playing() {
                    return Err(403);
                }
                if state::check_name(&name).is_none() {
                    return Err(404);
                }
                let mut file = match self.store.read(&name) {
                    ovdj_store::Loaded::Ok(f) => f,
                    ovdj_store::Loaded::Missing => return Err(404),
                    ovdj_store::Loaded::Recovered(f, why) => {
                        self.warn_into(msg!("state.recovered", why = why), out);
                        f
                    }
                    ovdj_store::Loaded::Broken(why) => {
                        self.warn_into(msg!("session.unreadable", why = why), out);
                        return Err(500);
                    }
                };
                file.show.follow(&self.core); // which is no change to save
                let base = state::fingerprint(&file.show);
                if fresh {
                    // A new game with this session's music: Played cleared, the match from 0–0.
                    for lanes in file.show.lanes.values_mut() {
                        for l in lanes.values_mut() {
                            l.played.clear();
                        }
                    }
                    // The teams stay: a new game, mostly the same teams (#77).
                    let m = &file.show.match_;
                    file.show.match_ = m.next();
                }
                self.replace(&file.show, now, fx, out);
                self.session = Some(file.name);
                self.base = base;
                Ok(Reply::Ok)
            }
            // A new game with the pads as they are (#98): the session stays the same one.
            SessionOp::Restart => {
                if self.playing() {
                    return Err(403);
                }
                self.core.end_held(fx);
                let mut show = self.show();
                for l in show.lanes.values_mut().flat_map(|l| l.values_mut()) {
                    *l = state::restart(l);
                }
                show.match_ = show.match_.next();
                self.replace(&show, now, fx, out);
                Ok(Reply::Ok)
            }
            SessionOp::New => {
                if self.playing() {
                    return Err(403);
                }
                self.core.end_held(fx);
                // The lanes stay as they are; what is in them goes, and the match starts from 0–0.
                let mut show = self.show();
                for lanes in show.lanes.values_mut() {
                    for l in lanes.values_mut() {
                        *l = state::SavedLane {
                            cued: None,
                            waiting: Vec::new(),
                            played: Vec::new(),
                            starts: Default::default(),
                            ends: Default::default(),
                            ..l.clone()
                        };
                    }
                }
                // The match from 0–0; the teams set by hand stay (#77).
                show.match_ = show.match_.next();
                self.replace(&show, now, fx, out);
                self.session = None;
                self.base = self.print();
                Ok(Reply::Ok)
            }
            // Not while a song plays, as its half would be in the log.
            SessionOp::Private(on) => {
                if self.playing() {
                    return Err(403);
                }
                self.plays.set_private(on, now, &(self.clock)(now));
                Ok(Reply::Ok)
            }
            SessionOp::Delete(name) => {
                // No session has a name that cannot be one; as a file's it could be too long (#369).
                if state::check_name(&name).is_none() {
                    return Err(404);
                }
                match self.store.delete(&name) {
                    Ok(true) => {}
                    Ok(false) => return Err(404),
                    Err(e) => {
                        self.warn_into(msg!("save.failed", why = e), out);
                        return Err(500);
                    }
                }
                if self.session.as_deref().is_some_and(|s| state::slug(s) == state::slug(&name)) {
                    // What was this session is not saved anywhere now.
                    self.session = None;
                    self.base = String::new();
                }
                Ok(Reply::Ok)
            }
        }
    }

    /// `GAMETYPE`: a game type checked, loaded (every screen gets the whole state again, as after SESSION LOAD), or
    /// the lanes as one.
    fn gametype_op(&mut self, op: GameTypeOp, id: Id, now: u64, fx: &mut Fx, out: &mut Out) -> Result<Value, gametype::Refused> {
        let spotify_on = self.spotify["state"] != "off";
        let bad = |why: Message| gametype::Refused { code: 403, why };
        match op {
            GameTypeOp::Get(name) => {
                let name = name.or_else(|| self.session.clone()).unwrap_or_default();
                let game = Some(&self.game.format).filter(|f| **f != Format::default()).cloned();
                let gt = gametype::GameType { automation: self.automation.saved(), game, ..gametype::from_core(&self.core, &name) };
                Ok(gametype::to_json(&gt))
            }
            GameTypeOp::Sport(sport) => {
                let said = json!({"sport": sport});
                if self.core.sport != sport {
                    self.core.sport = sport;
                    fx.events.push(Event { name: "GAMETYPE", topic: Topic::State, body: said.as_object().expect("an object").clone() });
                }
                Ok(said)
            }
            GameTypeOp::Check(json) => gametype::check(&self.core, &gametype::parse(&json).map_err(bad)?.follow(&self.core), spotify_on),
            GameTypeOp::Load(json) => {
                let gt = gametype::parse(&json).map_err(bad)?.follow(&self.core);
                let before = self.core.sport.clone();
                let loaded = gametype::load(&mut self.core, &gt, spotify_on)?;
                // Of another sport, without a format of its own: not that of the sport before.
                let other = before.is_some() && gt.sport.is_some() && before != gt.sport;
                if let Some(f) = gt.game.clone().or_else(|| other.then(Format::default)).filter(|f| *f != self.game.format) {
                    fx.events.extend(self.game.play_as(f));
                }
                fx.audio.extend(loaded.audio);
                if !loaded.marked.is_empty() {
                    let Value::Object(body) = json!({"added": loaded.marked, "removed": [], "renamed": []}) else { unreachable!() };
                    fx.events.push(Event { name: "MEDIA", topic: Topic::State, body });
                }
                for clip in loaded.learn {
                    out.jobs.push(Job { client: id, req: None, name: "GAMETYPE".into(), op: JobOp::Learn(clip) });
                }
                self.with_automation(out, |a, h, now, at| a.replace(&gt.automation, h, now, at));
                self.thens(None);
                self.whole(now, fx);
                let mut said = json!({"name": gt.name, "lanes": gt.lanes.len(), "missing": loaded.missing});
                said.as_object_mut().expect("an object").extend(loaded.plan);
                Ok(said)
            }
        }
    }

    /// Whether any lane is in use (see [`Core::playing`]).
    fn playing(&self) -> bool {
        !self.core.playing().is_empty()
    }

    /// Every screen gets the whole state again.
    fn whole(&mut self, now: u64, fx: &mut Fx) {
        // the automation is told after it
        if self.told_automation != json!([]) {
            self.told_automation = Value::Null;
        }
        let mut st = match self.core.info(None, now) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        self.game.state(&mut st);
        fx.events.push(Event { name: "STATE", topic: Topic::State, body: st });
    }

    /// Put a show in place of the one running (nothing plays): the screens get the whole state again as `STATE`,
    /// and `MATCHINFO`.
    fn replace(&mut self, show: &state::Show, now: u64, fx: &mut Fx, out: &mut Out) {
        self.core.end_held(fx);
        self.plays.new_game(now, &(self.clock)(now)); // and it is live (#232)
        fx.audio.extend(state::apply_show(&mut self.core, show));
        fx.events.extend(state::apply_match(&mut self.game, &show.match_));
        self.manual = show.match_.clone();
        self.with_automation(out, |a, h, now, at| a.replace(&show.automation, h, now, at));
        self.thens(None);
        self.whole(now, fx);
        fx.events.push(self.game.info_event());
    }

    /// A page read from OVR for `game`: its changes go to the screens subscribed to MATCH.
    pub fn ovr_page(&mut self, game: &str, page: ovr::Page) -> Out {
        let late = self.game.catching_up();
        let events = self.game.page(game, page);
        if late {
            self.see_game(true);
        }
        self.events(events)
    }

    /// A fetch from OVR failed.
    pub fn ovr_failed(&mut self, game: &str) -> Out {
        let was = self.game.under_way();
        let events = self.game.failed(game);
        let gone = was && !events.is_empty();
        let mut out = self.events(events);
        if gone {
            out.notices.push(msg!("notice.ovr"));
        }
        out
    }

    pub fn ovr_roster(&mut self, game: &str, roster: ovr::Roster) {
        self.game.roster(game, roster);
    }

    fn events(&mut self, events: Vec<Event>) -> Out {
        let mut out = Out::default();
        self.send(Fx { events, ..Fx::default() }, &mut out);
        out
    }

    /// Send events to the screens subscribed to their topics, with their `seq` and the server's `rev`.
    fn send(&mut self, fx: Fx, out: &mut Out) {
        let (session, game) = (&self.session, &self.game);
        let about = || {
            let g = game.json();
            json!({"session": session, "game": g["game"], "home": g["home"]["name"], "away": g["away"]["name"]})
        };
        self.plays.follow(&fx, &self.core, &about, self.at, &self.clock);
        self.audio(fx.audio, out);
        let changed = !fx.events.is_empty();
        self.hear(&fx.events);
        for e in fx.events {
            self.rev += 1;
            self.broadcast(&e, true, out);
        }
        for w in fx.warnings {
            self.warn_into(w, out);
        }
        if changed {
            self.persist(out);
        }
        self.automate(out);
    }

    /// Something for the scripts to hear, when there are any.
    fn happen(&mut self, event: &'static str, body: Value) {
        if self.automating || !self.automation.is_empty() {
            self.happened.push_back((event, body, self.led.clone()));
        }
    }

    /// What the events say of the lanes and the game, for the scripts.
    fn hear(&mut self, events: &[Event]) {
        if events.is_empty() {
            return;
        }
        let s = |e: &Event, k: &str| e.body.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        for e in events.iter().filter(|e| matches!(e.name, "PLAY" | "END")) {
            let lane = s(e, "layer");
            if line::parse_addr(&lane).is_none_or(|a| a.channel == line::PFL) {
                continue;
            }
            let title = self.core.file(&s(e, "clip")).and_then(|i| i.title.clone());
            let mut body = json!({"lane": lane, "clip": s(e, "clip"), "title": title});
            if e.name == "PLAY" {
                if e.body.get("preview").is_some() {
                    self.previews.insert(lane);
                } else {
                    self.previews.remove(&lane);
                    self.happen("song_start", body);
                }
            } else if !self.previews.remove(&lane) {
                let again = events.iter().any(|p| p.name == "PLAY" && s(p, "layer") == lane);
                body["why"] = match s(e, "reason").as_str() {
                    // another lane was started over it, or another song in its own lane
                    "REPLACED" if !again => "covered".into(),
                    r => r.to_lowercase().into(),
                };
                self.happen("song_end", body);
            }
        }
        for e in events.iter().filter(|e| e.name == "HANDOVER") {
            // not as the operator asked for it
            let own = |o: &&Event| o.name == "END" && o.body.get("layer") == e.body.get("layer");
            if !events.iter().find(own).is_some_and(|o| s(o, "reason") == "STOPPED") {
                self.happen(HANDED, json!({"lane": s(e, "layer")}));
            }
        }
        let heard: BTreeSet<String> = self
            .core
            .arena()
            .flat_map(|(c, ch)| ch.lanes.iter().map(move |(n, l)| (Addr { channel: *c, layer: Some(*n) }, l)))
            .filter(|(_, l)| l.fg.as_ref().is_some_and(|f| f.run == Run::Running && !f.preview))
            .map(|(a, _)| a.to_string())
            .collect();
        let was = std::mem::replace(&mut self.sounding, heard.clone());
        for (event, lanes) in [("lane_stop", was.difference(&heard)), ("lane_start", heard.difference(&was))] {
            for lane in lanes {
                self.happen(event, json!({"lane": lane}));
            }
        }
        if events.iter().any(|e| matches!(e.name, "STATE" | "MATCHGAME")) {
            self.see_game(true);
        } else if events.iter().any(|e| matches!(e.name, "MATCHINFO" | "MATCH")) {
            self.see_game(false);
        }
        if events.iter().any(|e| matches!(e.name, "LANE" | "STATE")) {
            self.happen(LANES, Value::Null);
        }
    }

    /// The game is as it is now; what is new of it happened, unless this is `another` game, or what was missed for a while.
    fn see_game(&mut self, another: bool) {
        let t = &self.game.time;
        let left = t.left(&self.game.format);
        let overtime = t.period > self.game.format.periods;
        let mut now = Seen { period: t.period, ended: left == Some(0) || t.final_, clock: t.clock.clone(), running: t.running, ..Seen::default() };
        let (last, score) = (t.final_, json!({"home": t.score.0, "away": t.score.1}));
        let mut news: Vec<(&'static str, Value)> = Vec::new();
        if let Some((goals, penalties)) = self.game.site() {
            let of = |side: &str| penalties.iter().filter(|p| p.side == Some(side)).collect::<Vec<_>>();
            let (home, away) = (of("home"), of("away"));
            now.goals = goals;
            now.penalties = (home.len(), away.len());
            let was = &self.seen;
            for (side, is, had) in [("home", goals.0, was.goals.0), ("away", goals.1, was.goals.1)] {
                if is > had {
                    // the number and not the name, which would end up in a log (RP-50)
                    let number = self.game.scorer(side == "home", is);
                    news.push(("goal", json!({"side": side, "score": {"home": goals.0, "away": goals.1}, "number": number})));
                }
            }
            for (side, all, had) in [("home", home, was.penalties.0), ("away", away, was.penalties.1)] {
                for p in all.iter().skip(had) {
                    news.push(("penalty", json!({"side": side, "team": p.team, "number": p.number, "minutes": p.minutes})));
                }
            }
        }
        let was = &self.seen;
        let end = |period: u32| {
            let whole = last || period >= self.game.format.periods;
            ("period_end", json!({"period": period, "overtime": period > self.game.format.periods, "last": whole, "final": last, "score": score}))
        };
        if now.period > was.period {
            if was.period > 0 && !was.ended {
                news.push(end(was.period));
            }
            news.push(("period_start", json!({"period": now.period, "overtime": overtime})));
            if now.ended {
                news.push(end(now.period));
            }
        } else if now.period == was.period && now.ended && !was.ended && now.period > 0 {
            news.push(end(now.period));
        }
        if (now.clock != was.clock || now.running != was.running) && now.clock.is_some() {
            news.push(("clock", json!({"period": now.period, "overtime": overtime, "clock": now.clock, "left": left, "running": now.running})));
        }
        if !another {
            now.goals = (now.goals.0.max(was.goals.0), now.goals.1.max(was.goals.1));
            now.penalties = (now.penalties.0.max(was.penalties.0), now.penalties.1.max(was.penalties.1));
            for (event, body) in news {
                self.happen(event, body);
            }
        }
        self.seen = now;
    }

    /// What holds now, as `ovdj.state()` gives it: times in seconds.
    fn for_scripts(&self) -> Value {
        let s = |ms: u64| ms as f64 / 1000.0;
        let mut lanes = Map::new();
        for (c, ch) in self.core.arena() {
            for (n, l) in &ch.lanes {
                let a = Addr { channel: *c, layer: Some(*n) }.to_string();
                let mut v = json!({"lane": a, "bus": c, "name": l.name, "state": "stopped", "next": l.bg.as_ref().map(|b| &b.clip)});
                if let Some(f) = &l.fg {
                    let at = f.position(self.at);
                    v["state"] = match f.run {
                        _ if f.preview => "preview",
                        Run::Running => "playing",
                        Run::Paused => "paused",
                        Run::Suspended { .. } => "covered",
                    }
                    .into();
                    v["clip"] = f.clip.as_str().into();
                    v["title"] = self.core.file(&f.clip).and_then(|i| i.title.clone()).into();
                    (v["position"], v["length"], v["left"]) = (s(at).into(), s(f.length).into(), s(f.length.saturating_sub(at)).into());
                }
                lanes.insert(a, v);
            }
        }
        let t = &self.game.time;
        let g = self.game.json();
        // `2026-12-25T18:12:30.500+01:00`, the computer's own time
        let clock = (self.clock)(self.at).text;
        let part = |i: usize| clock.get(i..i + 2).and_then(|p| p.parse::<f64>().ok()).unwrap_or(0.0);
        let wall = part(11) * 3600.0 + part(14) * 60.0 + clock.get(17..23).and_then(|p| p.parse::<f64>().ok()).unwrap_or(0.0);
        let start = self.game.starts().and_then(|s| s.split_once(' ')).filter(|(day, _)| clock.starts_with(day)).map(|(_, time)| time);
        let gone = t.clock.as_deref().map_or(0, crate::game::secs);
        let penalties: Vec<Value> = t
            .running_penalties()
            .map(|p| {
                let number = p.number.as_ref().and_then(|n| n.parse::<u32>().ok());
                json!({"side": p.side, "number": number, "minutes": p.minutes, "ends": crate::game::secs(&p.end), "left": crate::game::secs(&p.end).saturating_sub(gone)})
            })
            .collect();
        json!({
            "wall": wall, "start": start, "penalties": penalties, "intermission": self.game.format.intermission, "periods": self.game.format.periods, "sport": self.core.sport, "transition": automation::in_seconds(self.core.transition.json()),
            "lanes": lanes, "score": {"home": t.score.0, "away": t.score.1}, "period": t.period,
            "overtime": t.period > self.game.format.periods, "clock": t.clock, "left": t.left(&self.game.format), "running": t.running, "final": t.final_,
            "home": g["home"]["name"], "away": g["away"]["name"],
        })
    }

    /// Does `what` with the automation, which reaches the rest of the hub meanwhile. Not from within a script.
    fn with_automation<T>(&mut self, out: &mut Out, what: impl FnOnce(&mut Automation, &mut dyn Host, u64, &str) -> T) -> T {
        debug_assert!(!self.automating);
        self.automating = true;
        let mut a = std::mem::take(&mut self.automation);
        let (now, at) = (self.at, (self.clock)(self.at).text);
        let done = what(&mut a, &mut Reach { hub: self, out }, now, &at);
        self.automation = a;
        (self.automating, self.touched) = (false, true);
        done
    }

    /// The automation gets the hand-over that this lane has now, or every one there is.
    fn thens(&mut self, lane: Option<Addr>) {
        let all = self.core.arena().flat_map(|(c, ch)| ch.lanes.iter().map(move |(n, l)| (Addr { channel: *c, layer: Some(*n) }, l)));
        let are: Vec<Addr> = all.filter(|(a, l)| lane.map_or(l.then.is_some(), |x| x == *a)).map(|(a, _)| a).collect();
        self.happened.extend(are.into_iter().map(|a| (THEN, a.to_string().into(), Led::new())));
    }

    /// The scripts hear of the songs that are about to end, before they do; of those of `now` whatever is left of them.
    fn ask(&mut self, now: impl Fn(Addr) -> bool, failed: bool, out: &mut Out) {
        if self.automating || self.automation.is_empty() {
            return;
        }
        for (lane, clip, left) in self.core.to_ask(self.at, |a, _| now(a)) {
            let title = self.core.file(&clip).and_then(|i| i.title.clone());
            let body = json!({"lane": lane.to_string(), "clip": clip, "title": title, "left": left as f64 / 1000.0, "failed": failed && now(lane)});
            self.with_automation(out, |a, h, now, at| a.ending(lane, &body, h, now, at));
        }
    }

    /// The scripts hear what happened, and what that leads to, until nothing more happens: each may send only so many commands.
    fn automate(&mut self, out: &mut Out) {
        if self.automating || self.telling || !self.touched && self.happened.is_empty() && !self.automation.due(self.at) {
            return;
        }
        self.telling = true;
        self.with_automation(out, |a, h, now, at| a.timers(now, h, at));
        loop {
            while let Some((event, body, led)) = self.happened.pop_front() {
                let lane = |v: &Value| v.as_str().and_then(line::parse_addr);
                let then = lane(&body).filter(|_| event == THEN).and_then(|a| Some((a, self.core.at(a)?.then)));
                self.with_automation(out, |a, h, now, at| match event {
                    LANES => a.lanes_changed(h, now, at),
                    THEN => then.into_iter().for_each(|(lane, then)| a.hand_over(lane, then, h, now, at)),
                    REMOVED => lane(&body).into_iter().for_each(|l| a.lane_removed(l)),
                    HANDED => lane(&body["lane"]).into_iter().for_each(|l| a.handed(l, at)),
                    _ => a.fire(event, &body, led, h, now, at),
                });
            }
            if !self.automation.changed() {
                break;
            }
            // the lanes have the hand-overs that the instances do, and nothing is said of a song yet
            self.core.ask_again();
            let fx = self.core.hand_overs(&self.automation.hand_overs(), self.at);
            self.send(fx, out);
        }
        (self.touched, self.telling) = (false, false);
        self.tell_automation(out);
        if std::mem::take(&mut self.unsaved) {
            self.persist(out);
        }
    }

    /// `AUTOMATIONSCRIPTS` when there are others, `AUTOMATIONLOG` for each new line of the log, and `AUTOMATION` with every
    /// instance when one is news.
    fn tell_automation(&mut self, out: &mut Out) {
        if std::mem::take(&mut self.new_scripts) {
            self.rev += 1;
            let body = Map::from_iter([("scripts".to_string(), self.automation.scripts().count().into())]);
            self.broadcast(&Event { name: "AUTOMATIONSCRIPTS", topic: Topic::State, body }, true, out);
        }
        for l in self.automation.news() {
            self.rev += 1;
            self.broadcast(&Event { name: "AUTOMATIONLOG", topic: Topic::State, body: l.0 }, true, out);
        }
        let now = self.automation.json();
        if now != self.told_automation {
            for i in now.as_array().into_iter().flatten().filter(|i| i["error_id"] == "automation.failed") {
                let ran = |b: &&Value| b["id"] == i["id"] && b["error"].is_null();
                if self.told_automation.as_array().is_some_and(|b| b.iter().any(|b| ran(&b))) {
                    out.notices.push(msg!("notice.script", name = i["script"].as_str().unwrap_or_default()));
                }
            }
            self.rev += 1;
            let body = Map::from_iter([("instances".to_string(), now.clone())]);
            self.told_automation = now;
            self.broadcast(&Event { name: "AUTOMATION", topic: Topic::State, body }, true, out);
        }
    }

    /// `ALERT` for each alert that is new or another than it was, and for each that is over (#414). A new one that asks for it is
    /// heard as a chime in the headphones, and nowhere else.
    fn tell_alerts(&mut self, out: &mut Out) {
        let now = self.automation.alerts(self.at);
        if now.is_empty() && self.told_alerts.is_empty() {
            return;
        }
        let is: BTreeMap<String, (u64, Value)> = now.iter().map(|(id, ends, _, v)| (id.clone(), (*ends, v.clone()))).collect();
        let was = std::mem::replace(&mut self.told_alerts, is.clone());
        let over = was.keys().filter(|id| !is.contains_key(*id)).map(|id| json!({"id": id, "over": true}));
        // the same moment said again some ms later is not news
        let same = |id: &str, ends: u64, v: &Value| was.get(id).is_some_and(|(e, w)| w == v && e.abs_diff(ends) < 300);
        let news: Vec<Value> =
            over.chain(now.iter().filter(|(id, ends, _, v)| !same(id, *ends, v)).map(|a| alert_as_of(a.clone(), self.at))).collect();
        let mut fx = Fx::default();
        if self.core.channels.contains_key(&line::PFL) && now.iter().any(|(id, .., v)| !was.contains_key(id) && v["chime"] == true) {
            fx.audio.push(Audio::Chime);
        }
        self.send(fx, out);
        for v in news {
            self.rev += 1;
            let Value::Object(body) = v else { continue };
            self.broadcast(&Event { name: "ALERT", topic: Topic::State, body }, true, out);
        }
    }

    /// The venue's own scripts as they are in their folder (ID and text): told as `AUTOMATIONSCRIPTS` when it is news, and those
    /// that run start again.
    pub fn scripts(&mut self, texts: &[(String, String)], now: u64) -> Out {
        let mut out = self.tick(now);
        if self.with_automation(&mut out, |a, h, now, at| a.own(texts, h, now, at)) {
            self.new_scripts = true;
        }
        self.automate(&mut out);
        out
    }

    /// `AUTOMATION …` (#335).
    fn automation_op(&mut self, op: AutomationOp, out: &mut Out) -> Result<Reply, automation::Refused> {
        let gone = |script: &str| (404, msg!("automation.script_gone", script = script));
        Ok(match op {
            AutomationOp::Info => {
                let a = &self.automation;
                Reply::One(json!({"folder": self.scripts_folder, "scripts": a.scripts().count(), "instances": a.count()}).to_string())
            }
            AutomationOp::Scripts => Reply::List(self.automation.scripts().map(|s| s.json().to_string()).collect()),
            AutomationOp::Script(id) => {
                let s = self.automation.script(&id).ok_or_else(|| gone(&id))?;
                Reply::One(json!({"id": s.id, "shipped": s.shipped, "text": s.text}).to_string())
            }
            AutomationOp::List => Reply::List(self.automation.json().as_array().into_iter().flatten().map(Value::to_string).collect()),
            AutomationOp::Add { script, set } => {
                let is = Saved {
                    id: None,
                    script,
                    name: set.name.filter(|n| !n.is_empty()),
                    on: set.on.unwrap_or(true),
                    params: set.params.unwrap_or_default().into_iter().filter(|(_, v)| !v.is_null()).collect(),
                };
                let added = self.with_automation(out, |a, h, now, at| a.add(is, h, now, at))?;
                Reply::One(added.to_string())
            }
            AutomationOp::Set { id, set } => {
                self.with_automation(out, |a, h, now, at| a.set(id, set.name.as_deref(), set.on, set.params, h, now, at))?;
                Reply::Ok
            }
            AutomationOp::Remove(id) => {
                self.automation.remove(id)?;
                self.touched = true;
                Reply::Ok
            }
            AutomationOp::Run(id) => {
                self.with_automation(out, |a, h, now, at| a.run(id, h, now, at))?;
                Reply::Ok
            }
            AutomationOp::Log(n) => Reply::List(self.automation.log(n.unwrap_or(100)).map(|e| Value::Object(e.0.clone()).to_string()).collect()),
        })
    }

    fn broadcast(&mut self, e: &Event, change: bool, out: &mut Out) {
        let rev = self.rev;
        for (id, c) in self.clients.iter_mut().filter(|(_, c)| c.topics.contains(&e.topic)) {
            c.seq += 1;
            let mut body = Map::new();
            body.insert("seq".into(), c.seq.into());
            if change {
                body.insert("rev".into(), rev.into());
            }
            body.extend(e.body.clone());
            out.lines.push((*id, format!("101 {}", e.name)));
            out.lines.push((*id, Value::Object(body).to_string()));
        }
    }

    /// The songs the server holds, for a DJ who plans somewhere else (#177): only what the files say, so nothing of Spotify's.
    fn export(&self, venue: &str, now: u64) -> Value {
        let songs: Vec<Value> = self
            .core
            .media
            .iter()
            .filter(|(c, _)| !streams(c))
            .map(|(clip, i)| {
                let title = i.title.as_deref().unwrap_or(clip.rsplit('/').next().unwrap_or(clip));
                let mut v = json!({"clip": clip, "title": title, "length": i.length});
                for (key, x) in [("artist", &i.artist), ("isrc", &i.isrc), ("mark", &i.mark)] {
                    if let Some(x) = x {
                        v[key] = x.as_str().into();
                    }
                }
                v
            })
            .collect();
        json!({"format": "ovdj-songs", "version": 1, "venue": venue, "made": self.wall(now), "songs": songs})
    }

    /// The DJ says which Spotify track a file is, or that it has none (#176). Kept by the file's mark, at once; screens that
    /// know the file ask `CINF` again. Nothing more of the track is asked or kept: its length comes when it is cued.
    fn match_file(&mut self, clip: &str, to: Option<&str>, fx: &mut Fx) -> Result<(), u16> {
        let file = self.core.file(clip).ok_or(404u16)?;
        let (mark, length) = (file.mark.clone().ok_or(403u16)?, file.length);
        let uri = match to {
            None => None,
            Some(l) => Some(spotify::parse_link(l).filter(|l| l.kind == spotify::Kind::Track).ok_or(403u16)?.uri()),
        };
        // Only whether it is as long as the file is kept, not how long: points set on it are right for the file only then.
        let ms = uri.as_ref().and_then(|u| self.found.get(u).copied().or_else(|| self.core.media.get(u).map(|i| i.length)));
        let other = uri.is_some() && ms.is_none_or(|ms| ms.abs_diff(length) > gametype::AGREE);
        let marked = if other { self.core.other.insert(mark.clone()) } else { self.core.other.remove(&mark) };
        let was = match &uri {
            Some(u) => self.core.matches.insert(mark, u.clone()),
            None => self.core.matches.remove(&mark),
        };
        if was == uri && !marked {
            return Ok(());
        }
        let json =
            serde_json::to_string(&state::Matches { version: state::VERSION, matches: self.core.matches.clone(), other: self.core.other.clone() })
                .expect("matches as JSON");
        if let Err(e) = self.store.put_matches(json) {
            fx.warnings.push(msg!("save.failed", why = e));
        }
        // A venue's song can be heard now, or no more.
        self.core.venues_changed(fx);
        self.core.track_changed(clip, fx);
        let Value::Object(body) = json!({"added": [clip], "removed": [], "renamed": []}) else { unreachable!() };
        fx.events.push(Event { name: "MEDIA", topic: Topic::State, body });
        Ok(())
    }

    /// `VENUE` (#178). A change is kept at once, and told as `VENUE` on STATE: the songs are to be asked for again.
    fn venue_op(&mut self, op: VenueOp, fx: &mut Fx) -> Result<Reply, u16> {
        let reply = match op {
            VenueOp::List => return Ok(Reply::List(self.core.venues.json().iter().map(Value::to_string).collect())),
            VenueOp::Import(json) => {
                let list = venues::parse(&json).map_err(|e| {
                    eprintln!("VENUE IMPORT: {e}");
                    403u16
                })?;
                let said = json!({"venue": list.venue, "made": list.made, "songs": list.songs.len()});
                self.core.venues.put(list);
                Reply::One(said.to_string())
            }
            VenueOp::Use(v) => self.core.venues.plan_for(v.as_deref()).then_some(Reply::Ok).ok_or(404u16)?,
            VenueOp::Remove(v) => self.core.venues.remove(&v).then_some(Reply::Ok).ok_or(404u16)?,
        };
        self.core.venues.version = 1;
        if let Err(e) = self.store.put_venues(serde_json::to_string(&self.core.venues).expect("venues as JSON")) {
            fx.warnings.push(msg!("save.failed", why = e));
        }
        let Value::Object(body) = json!({"venues": self.core.venues.json()}) else { unreachable!() };
        fx.events.push(Event { name: "VENUE", topic: Topic::State, body });
        self.core.venues_changed(fx);
        Ok(reply)
    }

    /// The audio instructions as the sound edge takes them: a venue's song is played by the Spotify track confirmed for it.
    pub fn for_the_edge(&self, audio: Vec<Audio>) -> Vec<Audio> {
        let own = |clip: String| self.core.track_of(&clip).to_string();
        audio
            .into_iter()
            .map(|a| match a {
                Audio::Start { lane, clip, from, fade_in } => Audio::Start { lane, clip: own(clip), from, fade_in },
                Audio::Cue { lane, clip, from } => Audio::Cue { lane, clip: own(clip), from },
                Audio::Ready { lane, song } => Audio::Ready { lane, song: song.map(|(clip, from)| (own(clip), from)) },
                Audio::Gain { clip, db } => Audio::Gain { clip: own(clip), db },
                Audio::Levels { clip, points } => Audio::Levels { clip: own(clip), points },
                a => a,
            })
            .collect()
    }

    /// Spotify's status changed: `101 STREAMING` (with `"service":"spotify"`) on STATE when it is news.
    pub fn spotify_status(&mut self, status: Value, now: u64) -> Out {
        let mut out = self.tick(now);
        if status != self.spotify {
            // Spotify is ready now: the streaming tracks known without a cover (learned before #82) are looked
            // up again, once each, for their art. Demo tracks have none to find.
            if status["state"] == "ready" && self.spotify["state"] != "ready" {
                for clip in self.core.media.iter().filter(|(c, i)| is_spotify(c) && i.art.is_none() && !spotify::is_demo(c)).map(|(c, _)| c.clone()) {
                    if self.art_asked.insert(clip.clone()) {
                        out.jobs.push(Job { client: 0, req: None, name: "STREAMING".into(), op: JobOp::Learn(clip) });
                    }
                }
            }
            self.spotify = status.clone();
            let Value::Object(body) = status else { return out };
            self.send(Fx { events: vec![Event { name: "STREAMING", topic: Topic::State, body }], ..Fx::default() }, &mut out);
        }
        out
    }

    /// The network a kit is on (#147), told to every screen when it is news. Never its password.
    /// Without an `error` of its own it keeps the last change's.
    pub fn network(&mut self, mut network: Value, now: u64) -> Out {
        let mut out = self.tick(now);
        if network.get("error").is_none() {
            network["error"] = self.network["error"].clone();
        }
        if network != self.network {
            self.network = network.clone();
            let Value::Object(body) = network else { return out };
            self.send(Fx { events: vec![Event { name: "NETWORK", topic: Topic::State, body }], ..Fx::default() }, &mut out);
        }
        out
    }

    /// Spotify could not play a track after it started: the lanes playing it end `FAILED`.
    pub fn spotify_failed(&mut self, clip: &str, now: u64) -> Out {
        let mut out = self.tick(now);
        let lanes: Vec<Addr> = self.core.running(now).into_iter().map(|(a, _)| a).collect();
        let fails: Vec<Addr> = lanes
            .into_iter()
            .filter(|a| self.core.at(*a).and_then(|l| l.fg.as_ref()).is_some_and(|f| self.core.plays_track(&f.clip, clip)))
            .collect();
        self.ask(|a| fails.contains(&a), true, &mut out);
        let fx = self.core.spotify_failed(clip, now);
        self.send(fx, &mut out);
        out
    }

    /// The Spotify edge finished a job: the reply goes to the screen that asked (remembered for its `REQ`).
    /// Tracks it found go into the media index, so their lengths are known from now on.
    pub fn spotify_done(&mut self, job: Job, done: Done, now: u64) -> Out {
        let mut out = self.tick(now);
        if let Done::Tracks(ts) = &done {
            let mut new = false;
            let mut covers = Vec::new();
            for t in ts {
                // when it was first seen stays
                let added = self.core.media.get(&t.uri).map_or_else(|| if self.born > 0 { self.born + now / 1000 } else { 0 }, |o| o.added);
                let info = ClipInfo {
                    added,
                    length: t.ms,
                    title: Some(t.title.clone()),
                    artist: Some(t.artist.clone()),
                    art: t.art.clone(),
                    ..Default::default()
                };
                let old = self.core.media.insert(t.uri.clone(), info.clone());
                // A known track with a new cover (#82): screens that know it ask `CINF` again. One of a lane whose length is
                // news (#135): they read the lane's time again.
                let longer = old.as_ref().is_none_or(|o| o.length != info.length) && self.core.on_a_lane(&t.uri);
                if longer || old.as_ref().is_some_and(|o| o.art != info.art && info.art.is_some()) {
                    covers.push(t.uri.clone());
                }
                new |= old.is_none_or(|old| old != info);
            }
            if !covers.is_empty() {
                let body = json!({"added": covers, "removed": [], "renamed": []});
                let Value::Object(body) = body else { unreachable!() };
                self.send(Fx { events: vec![Event { name: "MEDIA", topic: Topic::State, body }], ..Fx::default() }, &mut out);
            }
            // Kept for the next start (#42).
            if new {
                let json =
                    serde_json::to_string(&state::Tracks { version: state::VERSION, tracks: self.streaming_tracks() }).expect("tracks as JSON");
                if let Err(e) = self.store.put_tracks(json) {
                    eprintln!("{e}");
                }
            }
        }
        let name = job.name.as_str();
        let refused = |code: u16| vec![format!("{code} {name} {}", if code >= 500 { "FAILED" } else { "ERROR" })];
        let mut fx = Fx::default();
        let picture = matches!(job.op, JobOp::Thumbnail(_) | JobOp::PlayLog(..));
        let mut reply = match (job.op, done) {
            // Nothing to answer: the length is known now (or the track stays unknown, and PLAY says 404).
            (JobOp::Learn(_), _) => Vec::new(),
            (_, Done::Refused(code)) => refused(code),
            (JobOp::Length { clip, then }, Done::Tracks(_)) if self.core.media.contains_key(&clip) => match self.core.apply(&then, now) {
                Ok((r, f)) => {
                    fx = f;
                    reply_lines(name, r)
                }
                Err(code) => refused(code),
            },
            (JobOp::Length { .. }, _) => refused(404),
            (JobOp::Waveform(clip, part), Done::Peaks(p)) => {
                let mut v = json!({"clip": clip, "peaks": p});
                if let Some((from, to)) = part {
                    (v["seek"], v["length"]) = (from.into(), (to - from).into());
                }
                vec![format!("201 {name} OK"), v.to_string()]
            }
            (JobOp::Thumbnail(_), Done::Picture(p)) => vec![format!("201 {name} OK"), p],
            (JobOp::Login, Done::Url(u)) => vec![format!("201 {name} OK"), u],
            (JobOp::Link(_), Done::Tracks(ts)) => {
                let list: Vec<Value> = ts.iter().map(|t| track_json(&t.uri, Some(&t.title), Some(&t.artist), t.ms, t.art.as_deref())).collect();
                vec![format!("201 {name} OK"), Value::Array(list).to_string()]
            }
            (JobOp::Find(want), Done::Found(found)) => {
                self.found = found.iter().map(|f| (f.track.uri.clone(), f.track.ms)).collect();
                let list: Vec<Value> = found
                    .iter()
                    .map(|f| {
                        let t = &f.track;
                        let mut v = track_json(&t.uri, Some(&t.title), Some(&t.artist), t.ms, t.art.as_deref());
                        v["by"] = if f.isrc { "isrc" } else { "name" }.into();
                        v["longer"] = (t.ms as i64 - want.ms as i64).into();
                        v
                    })
                    .collect();
                vec![format!("201 {name} OK"), Value::Array(list).to_string()]
            }
            (JobOp::Network(_) | JobOp::PlayLog(..), Done::Json(v)) => vec![format!("201 {name} OK"), v.to_string()],
            (JobOp::Code(_) | JobOp::Logout | JobOp::Network(_), Done::Ok) => vec![format!("202 {name} OK")],
            _ => refused(500),
        };
        let waited = self.waiting.iter().position(|w| w.asked == job.client && Some(&w.req) == job.req.as_ref());
        let waited = waited.map(|i| self.waiting.swap_remove(i));
        let answer = waited.as_ref().map_or(job.client, |w| w.answer);
        if let (Some(w), false) = (waited, reply.is_empty()) {
            reply[0] = format!("RES {} {}", w.req, reply[0]);
            // A picture is large, and asking for it again does no harm: not kept for a resend. Nor is anything for a
            // connection without a name that is gone: it cannot come back.
            if !picture && (w.key.starts_with('@') || self.clients.contains_key(&answer)) {
                self.replies.entry(w.key).or_default().insert(w.req, (reply.clone(), now));
            }
        }
        if self.clients.contains_key(&answer) {
            out.lines.extend(reply.into_iter().map(|l| (answer, l)));
        }
        self.send(fx, &mut out);
        out
    }

    /// The audio engine could not play the song in `lane` (a missing file, one it cannot decode): it ends
    /// `FAILED` and the next song is cued; an AUTO lane starts it (and warns after a whole round of failures).
    pub fn failed(&mut self, lane: Addr, now: u64) -> Out {
        let mut out = self.tick(now);
        self.ask(|a| a == lane, true, &mut out);
        let fx = self.core.failed(lane, now);
        self.send(fx, &mut out);
        out
    }

    /// The Spotify song that a press waits for sounds, or cannot be played (#418).
    pub fn sounds(&mut self, lane: Addr, clip: &str, now: u64) -> Out {
        let mut out = self.tick(now);
        let fx = self.core.sounds(lane, clip, now);
        self.send(fx, &mut out);
        out
    }

    pub fn no_sound_of(&mut self, lane: Addr, clip: &str, now: u64) -> Out {
        let mut out = self.tick(now);
        let fx = self.core.no_sound_of(lane, clip, now);
        self.send(fx, &mut out);
        out
    }

    /// As [`Hub::failed`], for lane `lane`'s `take`-th song: a report about an earlier one is dropped.
    pub fn failed_take(&mut self, lane: Addr, take: u64, now: u64) -> Out {
        if self.takes.get(&lane) == Some(&take) { self.failed(lane, now) } else { self.tick(now) }
    }

    /// Audio instructions out, each lane's starts counted (see [`Hub::position`]).
    fn audio(&mut self, audio: Vec<Audio>, out: &mut Out) {
        for a in &audio {
            if let Audio::Start { lane, .. } | Audio::Match { lane, .. } = a {
                *self.takes.entry(*lane).or_default() += 1;
            }
        }
        out.audio.extend(audio);
    }

    /// The sound edge says where the song it started as lane `lane`'s `take`-th is: `ms` from the samples played,
    /// and the file's real length when it knows it. A report about an earlier song in the lane is dropped.
    pub fn position(&mut self, lane: Addr, take: u64, ms: u64, length: Option<u64>, now: u64) -> Out {
        if self.takes.get(&lane) == Some(&take) {
            self.core.heard(lane, ms, length, now);
        }
        self.tick(now)
    }

    /// What a channel sounds like now, to the screens that draw it. Not the headphones: the screens draw what the arena hears.
    pub fn spectrum(&mut self, channel: u32, h: crate::sound::Hearing) -> Out {
        let mut out = Out::default();
        if channel == line::PFL {
            return out;
        }
        // to a tenth: LUFS and dBFS
        let tenth = |v: Option<f32>| v.map(|v| (v as f64 * 10.0).round() / 10.0);
        let body = json!({"channel": channel, "bands": h.bands, "lufs": tenth(h.lufs), "peak": tenth(h.peak)}).as_object().expect("object").clone();
        self.broadcast(&Event { name: "SPECTRUM", topic: Topic::Spectrum, body }, false, &mut out);
        out
    }

    /// The sound of lane `lane`'s `take`-th song ran out: it finished (see [`Core::ended`]).
    pub fn ended(&mut self, lane: Addr, take: u64, now: u64) -> Out {
        let mut out = self.tick(now);
        if self.takes.get(&lane) == Some(&take) {
            self.ask(|a| a == lane, false, &mut out);
            let fx = self.core.ended(lane, now);
            self.send(fx, &mut out);
        }
        out
    }

    /// The sound edge started the next song of lane `lane` by itself, as told ahead (see [`Core::switched`]).
    pub fn switched(&mut self, lane: Addr, take: u64, now: u64) -> Out {
        let mut out = Out::default();
        if self.takes.get(&lane) == Some(&take) {
            self.at = now;
            let fx = self.core.switched(lane, now);
            self.send(fx, &mut out);
        }
        out
    }

    /// The sound edge cannot start the next song of lane `lane` by itself.
    pub fn no_ahead(&mut self, lane: Addr, take: u64, now: u64) -> Out {
        if self.takes.get(&lane) == Some(&take) {
            self.core.no_ahead(lane);
        }
        self.tick(now)
    }

    /// The media scanner saw the folder change (see [`Core::media_changed`]).
    pub fn media(&mut self, change: &MediaChange, now: u64) -> Out {
        let mut out = self.tick(now);
        let fx = self.core.media_changed(change);
        self.renamed(change, &mut out);
        self.send(fx, &mut out);
        out
    }

    /// The songs that the automation names follow their files too.
    fn renamed(&mut self, change: &MediaChange, out: &mut Out) {
        if !change.renamed.is_empty() && !self.automation.is_empty() {
            self.with_automation(out, |a, h, now, at| a.renamed(&change.renamed, h, now, at));
        }
    }

    /// The media folder is being read for the first time: so many files, and of how many (`READING`, on STATE).
    pub fn reading(&mut self, n: usize, of: usize, now: u64) -> Out {
        let mut out = self.tick(now);
        if self.core.reading.is_some_and(|r| r != (n, of)) {
            self.core.reading = Some((n, of));
            let mut fx = Fx::default();
            fx.ev("READING", json!({"read": n, "of": of}));
            self.send(fx, &mut out);
        }
        out
    }

    /// The media folder is read (`READING` with null, then `MEDIA` and the lanes it changed).
    pub fn media_read(&mut self, change: &MediaChange, now: u64) -> Out {
        let mut out = self.tick(now);
        let fx = self.core.media_read(change);
        self.renamed(change, &mut out);
        self.send(fx, &mut out);
        out
    }

    /// How many files have their loudness measured, and of how many (`LOUDNESS`, on STATE).
    pub fn measured(&mut self, n: usize, of: usize, now: u64) -> Out {
        let mut out = self.tick(now);
        if self.core.measured != Some((n, of)) {
            self.core.measured = Some((n, of));
            let mut fx = Fx::default();
            fx.ev("LOUDNESS", json!({"measured": n, "of": of}));
            self.send(fx, &mut out);
        }
        out
    }

    /// A file's tempo is measured (`TEMPO`, on STATE): the screens' song lists can be told it without reading them again.
    pub fn tempo(&mut self, clip: &str, tempo: u32, now: u64) -> Out {
        let mut out = self.tick(now);
        if let Some(i) = self.core.media.get_mut(clip).filter(|i| i.tempo != Some(tempo)) {
            i.tempo = Some(tempo);
            let mut fx = Fx::default();
            fx.ev("TEMPO", json!({"clip": clip, "tempo": tempo}));
            self.send(fx, &mut out);
        }
        out
    }

    /// Where a file's beats are is measured (#220). No screen is told; one that wants to know asks (`MEDIA BEATS`).
    pub fn beats(&mut self, clip: &str, beats: Arc<Grid>) {
        if let Some(i) = self.core.media.get_mut(clip) {
            i.beats = Some(beats);
        }
    }

    /// The channel's first sound output changed (see [`Hub::output_of`]).
    pub fn output(&mut self, channel: u32, state: &str, error: Option<String>, now: u64) -> Out {
        self.output_of(channel, 1, state, error.map(Message::from), None, now)
    }

    /// Output `n` (from 1) of a channel changed; `name` is the device's description when the edge found it. When
    /// the channel had no output left and one is back, the audio engine is told again what should sound.
    pub fn output_of(&mut self, channel: u32, n: usize, state: &str, error: Option<Message>, name: Option<&str>, now: u64) -> Out {
        let mut out = self.tick(now);
        let was = self.core.output_up(channel);
        // A desk that leaves takes its own output with it: nothing is wrong with the arena's.
        let of =
            |h: &Hub| h.core.channels.get(&channel).and_then(|c| c.outputs.get(n.checked_sub(1)?)).filter(|o| !o.network).map(|o| o.state.clone());
        let before = of(self);
        let fx = self.core.set_output(channel, n, state, error, name, now);
        self.send(fx, &mut out);
        if state == "lost" && before.as_deref() == Some("ok") {
            // the channel's name, or else the sound card's
            let name = self.core.channels.get(&channel).and_then(|c| c.name.clone().or_else(|| c.outputs.get(n - 1).map(|o| o.name.clone())));
            let name = name.unwrap_or_default();
            out.notices.push(msg!("notice.output", name = name));
        }
        if !was && self.core.output_up(channel) {
            // Told before it was back: that lane has no voice to go on with, and is started now (#378).
            out.audio.retain(|a| !matches!(a, Audio::Resume { lane, .. } if lane.channel == channel));
            let replay = self.core.replay(channel, now);
            self.audio(replay, &mut out);
        }
        out
    }

    /// An output's sound had gaps (#279).
    pub fn dropouts(&mut self, channel: u32, n: usize, more: u32) -> Out {
        let mut out = Out::default();
        let fx = self.core.dropouts(channel, n, more);
        self.send(fx, &mut out);
        out
    }

    /// A desk asks to talk to the arena (#158). Err: who talks already, or nobody when there is no such channel.
    pub fn talk_start(&mut self, who: &str, channel: Option<u32>, duck: f64, now: u64) -> (Out, Result<(), Option<String>>) {
        let mut out = self.tick(now);
        let r = self.core.talk_start(who, channel, duck).map(|fx| self.send(fx, &mut out));
        (out, r)
    }

    /// It no longer talks, or cannot.
    pub fn talk_end(&mut self, who: &str, now: u64) -> Out {
        let mut out = self.tick(now);
        let fx = self.core.talk_end(who);
        self.send(fx, &mut out);
        out
    }

    /// Time passes: songs that end, `TIME` once a second, and replies too old to keep.
    pub fn tick(&mut self, now: u64) -> Out {
        let mut out = Out::default();
        self.at = now;
        self.ask(|_| false, false, &mut out);
        let fx = self.core.tick(now);
        self.send(fx, &mut out);
        // the clock by hand goes on (#414)
        match self.game.run(now) {
            crate::game::Ran::No => {}
            crate::game::Ran::On => self.see_game(false),
            crate::game::Ran::Over(e) => self.send(Fx { events: vec![e], ..Fx::default() }, &mut out),
        }
        while let Some(w) = self.store.take_warning() {
            self.warn_into(msg!("save.failed", why = w), &mut out);
        }
        if now / 1000 > self.last_time / 1000 {
            for (a, pos) in self.core.running(now) {
                if self.core.at(a).and_then(|l| l.fg.as_ref()).is_some_and(|f| f.waits(now) > 0) {
                    continue; // a screen would let it go on from now
                }
                let e = Event {
                    name: "TIME",
                    topic: Topic::Time,
                    body: json!({"layer": a.to_string(), "position": pos}).as_object().expect("object").clone(),
                };
                self.broadcast(&e, false, &mut out);
            }
        }
        if now / 1000 > self.last_time / 1000 && !self.automation.is_empty() {
            let minute = (self.clock)(now).text.get(11..16).unwrap_or_default().to_string();
            let was = std::mem::replace(&mut self.minute, minute.clone());
            if !was.is_empty() && was != minute {
                self.happen("time", json!({"time": minute}));
            }
        }
        self.automate(&mut out);
        self.tell_alerts(&mut out);
        self.last_time = now;
        for m in self.replies.values_mut() {
            m.retain(|_, (_, at)| now.saturating_sub(*at) < REMEMBER_MS);
        }
        out
    }
}

/// Whether a screen may send this command: everything when trusted or paired; a read-only screen what changes
/// nothing; one not paired only what pairs it. A paired screen may always forget itself.
fn may(c: &Client, cmd: &Command) -> bool {
    if cmd.admin_only() && !c.admin {
        return false;
    }
    match c.access {
        Access::Full => true,
        Access::ReadOnly => cmd.reads_only() || matches!(cmd, Command::Unpair(n) if c.screen.as_deref() == Some(n)),
        Access::None => cmd.before_pairing(),
    }
}

/// The Spotify clip a command would cue or start, if any.
fn new_spotify_clip(cmd: &Command) -> Option<&str> {
    let clip = match cmd {
        Command::LoadBg { clip, .. } | Command::PlanLoad { clip, .. } | Command::Play { clip: Some(clip), .. } | Command::Listen { clip, .. } => clip,
        _ => return None,
    };
    is_spotify(clip).then_some(clip.as_str())
}

/// An alert for the screens: `left` in ms when it is counted down.
fn alert_as_of((_, ends, counts, mut v): (String, u64, bool, Value), now: u64) -> Value {
    if counts {
        v["left"] = ends.saturating_sub(now).into();
    }
    v
}

fn reply_lines(name: &str, reply: Reply) -> Vec<String> {
    match reply {
        Reply::Ok => vec![format!("202 {name} OK")],
        Reply::One(l) => vec![format!("201 {name} OK"), l],
        Reply::List(items) => {
            let mut v = vec![format!("200 {name} OK")];
            v.extend(items);
            v.push(String::new());
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ClipInfo;
    use crate::game::{Adapters, OVR};

    fn hub() -> (Hub, Id) {
        let mut core = crate::script::standard();
        core.media.insert("goals/a".into(), ClipInfo { length: 100_000, title: None, artist: None, art: None, ..Default::default() });
        let mut h = Hub::new(core);
        let id = h.connect();
        h.line(id, "SUBSCRIBE STATE", 0);
        (h, id)
    }
    fn lines(out: &Out) -> Vec<&str> {
        out.lines.iter().map(|(_, l)| l.as_str()).collect()
    }

    /// #378: the song that covered it ended while there was no output; that is found out as the output comes back. Requirements: RP-42.
    #[test]
    fn a_lane_that_comes_back_with_the_output_is_started_once() {
        let (mut h, id) = hub();
        for l in ["LANE SET 1-20 RESUME ON", "PLAY 1-20 goals/a", "PLAY 1-60 goals/a"] {
            h.line(id, l, 0);
        }
        let end = h.core.channels[&1].lanes[&60].fg.as_ref().unwrap().length;
        let out = h.output(1, "ok", None, end + 10);
        let lane = Addr { channel: 1, layer: Some(20) };
        let told: Vec<&Audio> = out.audio.iter().filter(|a| matches!(a, Audio::Start { .. } | Audio::Resume { .. })).collect();
        assert!(matches!(told[..], [Audio::Start { lane: l, .. }] if l == &lane), "{:?}", out.audio);
    }

    /// Requirements: RP-111.
    #[test]
    fn a_measured_tempo_is_told_once_and_the_files_are_listed_with_what_is_known() {
        let mut core = Core::new();
        let info = ClipInfo { length: 100_000, title: Some("A goal".into()), style: Some("Rock".into()), added: 1_700_000_000, ..Default::default() };
        core.media.insert("goals/a".into(), info);
        core.media.insert("goals/b".into(), ClipInfo { length: 5_000, ..Default::default() });
        let mut hub = Hub::new(core);
        let id = hub.connect();
        hub.line(id, "SUBSCRIBE STATE", 0);
        let told = |o: Out| lines(&o).iter().any(|l| l.contains("TEMPO"));
        assert!(told(hub.tempo("goals/a", 142, 0)));
        assert!(!told(hub.tempo("goals/a", 142, 0)), "no news");
        assert!(!told(hub.tempo("goals/gone", 142, 0)));
        hub.beats("goals/a", Arc::new(Grid { beats: vec![120, 620, 1121], every: 4, first: 0 }));
        assert_eq!(lines(&hub.line(id, "MEDIA BEATS goals/a", 0)), ["201 MEDIA OK", r#"{"clip":"goals/a","beats":[120,620,1121]}"#]);
        assert!(lines(&hub.line(id, "MEDIA BEATS goals/none", 0))[0].starts_with("404 MEDIA"));
        let out = hub.line(id, "MEDIA LIST", 0);
        assert_eq!(
            lines(&out),
            [
                "200 MEDIA OK",
                r#"{"clip":"goals/a","title":"A goal","artist":null,"length":100000,"style":"Rock","tempo":142,"added":1700000000}"#,
                r#"{"clip":"goals/b","title":"b","artist":null,"length":5000}"#,
                ""
            ]
        );
    }

    /// Requirements: RP-172.
    #[test]
    fn a_refusal_says_why() {
        let (mut h, id) = hub();
        for l in [r#"LANE ADD 1-120 "Loop""#, r#"LANE ADD 1-130 "Empty""#, r#"LANE ADD 1-140 "Taken""#, "PLAY 1-120 goals/a", r#"SESSION SAVE "s""#] {
            h.line(id, l, 0);
        }
        let long = format!("LANE SET 1-130 NAME {}", "x".repeat(61));
        let cases = [
            ("PLAY 1-130", "404 PLAY ERROR Empty has no song to play"),
            ("PLAY 1-130 nothing", "404 PLAY ERROR nothing is not in the music folder"),
            ("PLAY 1-99", "401 PLAY ERROR there is no lane 1-99"),
            ("PAUSE 1-130", "403 PAUSE ERROR nothing plays on Empty"),
            ("RESUME 1-130", "403 RESUME ERROR nothing plays on Empty"),
            ("CALL 1-130 SEEK 5", "403 CALL ERROR nothing plays on Empty"),
            ("CALL 1-120 SEEK 100000", "403 CALL ERROR that is past the end of the song, which is 1:40.0 long"),
            ("PLAY 1-120 THEN", "403 PLAY ERROR Loop is not set to hand over to another lane"),
            ("PLAY 1-120 THEN 1-130 MIX 100", "404 PLAY ERROR Loop has nothing to go over to: Empty has no song to play"),
            ("PLAY 1-120 THEN 1-120 MIX 100", "403 PLAY ERROR a lane cannot hand over to itself, or start with itself"),
            ("LANE SET 1-120 THEN 1-120 MIX 100", "403 LANE ERROR a lane cannot hand over to itself, or start with itself"),
            ("LANE SET 1-120 MIX 60001", "403 LANE ERROR MIX goes from 0 to 60000"),
            ("LANE SET 1-120 THEN 1-130 MIX 60001", "403 LANE ERROR MIX goes from 0 to 60000"),
            ("LANE ADD 1-150 x MIX 60001", "403 LANE ERROR MIX goes from 0 to 60000"),
            ("PLAY 1-120 THEN 1-130 MIX 60001", "403 PLAY ERROR MIX goes from 0 to 60000"),
            ("LANE REMOVE 1-120", "403 LANE ERROR Loop is playing, paused or covered: stop it first"),
            ("LANE MOVE 1-120 1-125", "403 LANE ERROR Loop is playing, paused or covered: stop it first"),
            ("LANE MOVE 1-130 1-140", "403 LANE ERROR there is a lane at 1-140 already"),
            ("LANE MOVE 1-130 1-0", "403 LANE ERROR a lane cannot be at 1-0"),
            (r#"LANE ADD 1-130 "x""#, "403 LANE ERROR there is a lane at 1-130 already"),
            (&long, "403 LANE ERROR a name has 1 to 60 characters"),
            (r#"LANE SET 1-130 NAME """#, "403 LANE ERROR a name has 1 to 60 characters"),
            ("LANE SET 1-130 NAME \u{feff}", "403 LANE ERROR a name has 1 to 60 characters"),
            ("LANE SET 1-130 COLOR red", "403 LANE ERROR red is not a colour: write one like #ff8800"),
            ("LANE SET 1-130 ICON nix", "403 LANE ERROR that is not an icon the server knows"),
            (r#"SESSION LOAD "s""#, "403 SESSION ERROR stop the music first: Loop is playing, paused or covered"),
            ("SESSION RESTART", "403 SESSION ERROR stop the music first: Loop is playing, paused or covered"),
            (r#"SESSION SAVE "--""#, "403 SESSION ERROR a session's name has 1 to 60 characters, with a letter or a digit"),
            ("CLEAR 1-130 9", "403 CLEAR ERROR Empty has no song number 9: it has 0"),
            ("MOVE 1-130 9 1", "403 MOVE ERROR Empty has no song number 9: it has 0"),
            ("CUE 1-130 9", "403 CUE ERROR Empty has no song number 9: it has 0"),
            ("LOADBG 1-130 goals/a PLAN 5", "403 LOADBG ERROR Empty has no song number 5: it has 0"),
            ("START 1-130 goals/a 999999", "403 START ERROR that is past the end of the song, which is 1:40.0 long"),
            ("ENDPOINT 1-130 goals/a 0", "403 ENDPOINT ERROR the in point must come before the out point"),
            ("POINTS goals/a IN 1500 OUT 100", "403 POINTS ERROR the in point must come before the out point"),
            ("GAIN goals/a 11", "403 GAIN ERROR GAIN goes from -20 to 10"),
            ("LEVELS goals/a 999999 1", "403 LEVELS ERROR that is past the end of the song, which is 1:40.0 long"),
            ("MIXER 1-130 VOLUME 3", "403 MIXER ERROR VOLUME goes from 0 to 2"),
            ("MIXER MASTER VOLUME 3", "403 MIXER ERROR VOLUME goes from 0 to 1"),
            ("MIXER 1 LOUDNESS -7", "403 MIXER ERROR LOUDNESS goes from -30 to -8"),
            ("MIXER 1 TEST", "403 MIXER ERROR stop the music first: the test tone is never played over a song"),
            ("MATCH SET CLOCK 12:99", "403 MATCH ERROR the clock is minutes and seconds, like 12:34"),
            (r#"MATCH FORMAT USE "nix""#, "404 MATCH ERROR there is no game format called nix"),
            ("MATCH GAME x y", "403 MATCH ERROR a game is chosen by its number at the league"),
            ("STREAMING SPOTIFY LOGIN", "503 STREAMING FAILED Spotify is not set up on this server"),
            ("STREAMING LINK http://x", "403 STREAMING ERROR that is not a link to a Spotify track, album or playlist"),
            ("PAIR 000000 x", "403 PAIR ERROR the PIN is not right"),
            ("LOCK 1", "501 LOCK FAILED this server cannot do that"),
            ("VENUE USE nix", "404 VENUE ERROR there is no list from a venue called nix"),
            ("NETWORK", "501 NETWORK FAILED this server is not a portable kit, so its network is not changed here"),
            ("HELLO 9 x", "403 HELLO ERROR this server speaks version 0.1 of the protocol"),
        ];
        let mut wrong = Vec::new();
        for (line, want) in cases {
            let got = h.line(id, line, 0).lines.first().map(|l| l.1.clone()).unwrap_or_default();
            if got != want {
                wrong.push(format!("{line}: {got}"));
            }
        }
        h.line(id, "STOP 1-120", 0);
        h.line(id, "SESSION NEW", 0);
        for (line, want) in [
            ("SESSION SAVE", "402 SESSION ERROR the session has no name yet: save it under one first"),
            (r#"SESSION SAVE "s""#, "403 SESSION ERROR there is a session called s already"),
            (r#"SESSION LOAD "nix""#, "404 SESSION ERROR there is no session called nix"),
            (r#"SESSION DELETE "nix""#, "404 SESSION ERROR there is no session called nix"),
        ] {
            let got = h.line(id, line, 0).lines.first().map(|l| l.1.clone()).unwrap_or_default();
            if got != want {
                wrong.push(format!("{line}: {got}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        h.line(id, "MESSAGES IDS", 0);
        let said = h.line(id, "PLAY 1-130", 0).lines[0].1.clone();
        let why: Value = serde_json::from_str(said.strip_prefix("404 PLAY ERROR ").unwrap()).unwrap();
        assert_eq!((&why["id"], &why["values"]["lane"]), (&json!("refused.lane_empty"), &json!("Empty")));
    }

    /// Requirements: RP-172.
    #[test]
    fn a_refusal_keeps_its_tag_its_line_and_what_was() {
        let (mut h, id) = hub();
        let mut first = |l: &str| h.line(id, l, 0).lines.into_iter().map(|l| l.1).collect::<Vec<_>>();
        // an open quote (#362)
        assert_eq!(first(r#"REQ 1 SESSION SAVE "Final 3"#)[0], "RES 1 400 ERROR");
        let cut = first(r#"REQ 2 GAMETYPE LOAD {"format":"rinkdj-game-type","name":"cut of"#);
        assert!(cut[0].starts_with("RES 2 403 GAMETYPE ERROR ") && cut.len() == 1, "{cut:?}");
        // a break in what is said back (#363)
        assert_eq!(first("REQ 3 PING \"a\r\\n101 LANE\"").len(), 2);
        for l in ["REQ 4 AUTOMATION SCRIPT \"a\r\\n101 LANE\"", "REQ 5 PLAY 1-60 \"a\r\\n101 LANE\""] {
            let got = first(l);
            assert!(got.len() == 1 && !got[0].contains(char::is_control), "{got:?}");
        }
        first("LANE SET 1-60 NAME \"Home\r\\n goal\u{feff}\"");
        assert!(first("LANE LIST 1").iter().any(|l| l.starts_with("1-60 \"Home   goal\"")), "a name has no breaks");
        // a start point (#364)
        assert!(first("LOADBG 1-60 goals/a SEEK 256 PLAN 5")[0].starts_with("403 LOADBG ERROR "));
        assert_eq!(first("START 1-60 goals/a")[1], "0");
        // a name no session can have (#369)
        for op in ["LOAD", "DELETE"] {
            let got = first(&format!("SESSION {op} {}", "x".repeat(300)));
            assert!(got.len() == 1 && got[0].starts_with("404 SESSION ERROR ") && got[0].chars().count() < 120, "{got:?}");
        }
    }

    /// Requirements: RP-17.
    #[test]
    fn the_audio_reports_a_song_and_a_report_about_an_earlier_one_is_dropped() {
        let (mut h, _) = hub();
        h.core.audio_timing = true;
        let lane = Addr { channel: 1, layer: Some(60) };
        h.line(1, "PLAY 1-60 goals/a", 0);
        h.position(lane, 1, 1_000, Some(103_000), 1_500);
        assert_eq!(h.core.running(2_000), [(lane, 1_500)], "where the audio is, not the clock");
        // The song is played again: a late report about take 1 changes nothing.
        h.line(1, "STOP 1-60", 3_000);
        h.line(1, "PLAY 1-60 goals/a", 3_000);
        h.position(lane, 1, 90_000, None, 3_100);
        assert!(h.ended(lane, 1, 3_100).lines.is_empty());
        assert_eq!(h.core.running(3_100), [(lane, 100)]);
        h.position(lane, 2, 50, None, 3_100);
        let out = h.ended(lane, 2, 3_200);
        assert_eq!(lines(&out)[0], "101 END");
        assert!(lines(&out)[1].contains(r#""reason":"FINISHED""#));
    }

    /// Requirements: RP-97, RP-107, RP-125.
    #[test]
    fn the_spectrum_goes_to_who_asks_for_it() {
        let (mut h, id) = hub();
        h.line(id, "SUBSCRIBE", 0);
        let heard = |lufs, peak| crate::sound::Hearing { bands: vec![0, 99], lufs, peak };
        assert!(h.spectrum(1, heard(None, None)).lines.is_empty(), "not to a screen that did not ask by name");
        h.line(id, "SUBSCRIBE SPECTRUM", 0);
        let out = h.spectrum(1, heard(Some(-13.84), Some(-9.06)));
        assert_eq!(lines(&out)[0], "101 SPECTRUM");
        assert!(lines(&out)[1].contains(r#""channel":1"#) && lines(&out)[1].contains(r#""bands":[0,99]"#), "{out:?}");
        // how loud it is (#109), to a tenth; nothing measured (silence, Spotify) is null
        assert!(lines(&out)[1].contains(r#""lufs":-13.8"#) && lines(&out)[1].contains(r#""peak":-9.1"#), "{out:?}");
        let out = h.spectrum(1, heard(None, None));
        assert!(lines(&out)[1].contains(r#""lufs":null"#) && lines(&out)[1].contains(r#""peak":null"#), "{out:?}");
        // what the operator listens to is not what the arena sounds like (RP-125)
        h.core.add_pfl(0.0);
        assert!(h.spectrum(line::PFL, heard(Some(-13.84), None)).lines.is_empty());
        assert!(!h.spectrum(1, heard(None, None)).lines.is_empty());
    }

    /// Requirements: RP-128.
    /// Requirements: RP-184.
    #[test]
    fn an_alert_chimes_in_the_headphones_alone() {
        let (mut h, id) = hub();
        let add = r#"AUTOMATION ADD intermission-ends PARAMS {"chime":true,"before":60,"length":60}"#;
        let ends = |h: &mut Hub, now| {
            let _ = h.line(id, "MATCH SET PERIOD 1 CLOCK 19:00", now);
            let mut audio = h.line(id, "MATCH SET CLOCK 20:00", now).audio;
            audio.extend(h.tick(now + 50).audio);
            audio.extend(h.tick(now + 100).audio);
            audio
        };
        assert!(lines(&h.line(id, add, 0))[0].starts_with("201"));
        // no headphones: it is told, and not heard
        assert!(ends(&mut h, 0).is_empty());
        assert!(lines(&h.line(id, "INFO", 200))[1].contains("The intermission is soon over"));
        h.core.add_pfl(0.0);
        assert_eq!(ends(&mut h, 100_000), [Audio::Chime]);
        // once
        assert!(h.tick(101_000).audio.is_empty());
    }

    #[test]
    fn what_only_a_desk_heard_ends_when_it_goes() {
        let (mut h, id) = hub();
        h.core.add_pfl(0.0);
        assert!(!lines(&h.line(id, "HELLO 0.1 bench", 0))[1].contains("sound"));
        h.sound_port = Some(5271);
        assert!(lines(&h.line(id, "HELLO 0.1 bench", 0))[1].contains(r#""sound":5271"#));
        let p = line::PFL;
        h.output_of(p, 1, "lost", None, None, 0);
        h.output_of(p, 2, "off", None, Some("Desks"), 0);
        assert!(lines(&h.line(id, "PLAY PFL goals/a", 0))[0].starts_with("403 PLAY ERROR nobody hears"));
        // RP-147: with the message's ID for a screen that asks, in words again after TEXT
        assert_eq!(lines(&h.line(id, "MESSAGES IDS", 0)), ["202 MESSAGES OK"]);
        let out = h.line(id, "PLAY PFL goals/a", 0);
        let said = lines(&out);
        let why: Value = serde_json::from_str(said[0].strip_prefix("403 PLAY ERROR ").unwrap()).unwrap();
        assert!(why["id"].as_str().unwrap().starts_with("pfl.") && why["text"].as_str().unwrap().starts_with("nobody hears"), "{why}");
        h.line(id, "MESSAGES TEXT", 0);
        assert!(lines(&h.line(id, "PLAY PFL goals/a", 0))[0].starts_with("403 PLAY ERROR nobody hears"));
        h.output_of(p, 2, "ok", None, Some("Desks"), 0);
        h.line(id, "PLAY PFL goals/a", 0);
        let out = h.output_of(p, 2, "off", None, Some("Desks"), 1_000);
        assert!(matches!(out.audio[..], [Audio::Stop { .. }]), "{out:?}");
        // the box's own jack is there: it goes on for that
        h.output_of(p, 1, "ok", None, None, 1_000);
        h.output_of(p, 2, "ok", None, Some("Desks"), 1_000);
        h.line(id, "PLAY PFL goals/a", 1_000);
        assert!(h.output_of(p, 2, "off", None, Some("Desks"), 2_000).audio.is_empty());
        // pulled out: it ends, and does not start by itself when they are back
        assert!(matches!(h.output_of(p, 1, "lost", None, None, 3_000).audio[..], [Audio::Stop { .. }]));
        assert!(h.output_of(p, 1, "ok", None, None, 4_000).audio.is_empty());
    }

    #[test]
    fn a_replayed_lane_counts_as_a_take() {
        let (mut h, _) = hub();
        h.line(1, "PLAY 1-60 goals/a", 0);
        h.output(1, "lost", None, 1_000);
        let out = h.output(1, "ok", None, 2_000);
        assert_eq!(out.audio.len(), 1);
        assert_eq!(h.takes[&Addr { channel: 1, layer: Some(60) }], 2);
    }

    #[test]
    fn a_failure_from_the_audio_engine_ends_the_lane() {
        let (mut h, _) = hub();
        h.line(1, "PLAY 1-60 goals/a", 0);
        let out = h.failed(Addr { channel: 1, layer: Some(60) }, 500);
        assert_eq!(lines(&out)[0], "101 END");
        assert!(lines(&out)[1].contains(r#""reason":"FAILED""#), "{:?}", lines(&out));
    }

    /// Requirements: RP-42.
    #[test]
    fn the_output_is_an_event_and_its_return_replays_the_lanes() {
        let (mut h, id) = hub();
        h.line(id, "PLAY 1-60 goals/a", 0);
        let out = h.output(1, "lost", Some("unplugged".into()), 1_000);
        assert_eq!(
            lines(&out),
            [
                "101 OUTPUT",
                r#"{"seq":3,"rev":3,"channel":1,"output":"lost","error":"unplugged","outputs":[{"output":1,"name":"default","state":"lost","muted":false,"error":"unplugged"}]}"#
            ]
        );
        assert!(out.audio.is_empty());
        let out = h.output(1, "ok", None, 4_000);
        assert_eq!(
            out.audio,
            [Audio::Start { lane: Addr { channel: 1, layer: Some(60) }, clip: "goals/a".into(), from: 4_000, fade_in: crate::core::FADE }]
        );
        let out = h.line(id, "SUBSCRIBE", 4_000);
        assert!(lines(&out)[1].contains(r#""output":{"state":"ok","error":null}"#), "{:?}", lines(&out));
    }

    /// Requirements: RP-11, RP-12.
    #[test]
    fn stop_without_mix_is_instant_and_a_channel_is_no_lane() {
        let (mut h, id) = hub();
        h.line(id, "PLAY 1-60 goals/a", 0);
        let out = h.line(id, "STOP 1", 2_000);
        assert_eq!(lines(&out), ["401 STOP ERROR"]);
        assert!(out.audio.is_empty(), "the song plays on");
        let out = h.line(id, "STOP 1-60", 2_000);
        assert_eq!(out.audio, [Audio::Stop { lane: Addr { channel: 1, layer: Some(60) }, fade: 0 }, Audio::Hush { fade: 0 }]);
    }

    /// Requirements: RP-59.
    #[test]
    fn with_no_channels_the_state_says_so_and_a_lane_on_a_missing_channel_says_why() {
        let mut hub = Hub::new(Core::new());
        let id = hub.connect();
        let out = hub.line(id, "INFO", 0);
        let state: Value = serde_json::from_str(&out.lines[1].1).unwrap();
        assert_eq!(state["channels"], json!({}));
        assert_eq!(state["setup"]["file"], Value::Null);
        assert!(state["setup"]["message"].as_str().unwrap().starts_with("No channels set up"), "{state}");
        let out = hub.line(id, r#"LANE ADD 3-10 "Bells""#, 0);
        assert_eq!(lines(&out), ["401 LANE ERROR channel 3 is not in this server's setup (default.toml)"]);

        let mut hub = Hub::new(Core::with_channels([1, 3]));
        hub.setup_file = Some("/etc/ovdj/default.toml".into());
        let id = hub.connect();
        let state: Value = serde_json::from_str(&hub.line(id, "INFO", 0).lines[1].1).unwrap();
        assert_eq!(state["setup"], json!({"file": "/etc/ovdj/default.toml", "message": null}));
        assert_eq!(lines(&hub.line(id, r#"LANE ADD 3-10 "Bells""#, 0)), ["202 LANE OK"]);
        assert_eq!(lines(&hub.line(id, "LANE SET 4-10 AUTO ON", 0)), ["401 LANE ERROR channel 4 is not in this server's setup (default.toml)"]);
    }

    /// Requirements: RP-33, RP-58.
    #[test]
    fn a_saved_state_with_lanes_on_a_channel_the_venue_lacks_warns() {
        let mut from = Hub::new(crate::script::standard());
        let id = from.connect();
        from.line(id, "MIXER 1 DUCK 0.5", 0);
        let st: state::State = serde_json::from_str(&from.state_json()).unwrap();
        let mut hub = Hub::new(Core::with_channels([1]));
        hub.restore(st);
        assert_eq!(hub.core.channels[&1].lanes.len(), 6, "the saved lanes win");
        let w = hub.warning.clone().expect("a warning");
        assert!(w.contains("channel 2,") && w.contains("left out"), "{w}");
    }

    /// A song's in and out points are kept over a restart, and are not in a session: no unsaved change (#122).
    /// Requirements: RP-106.
    #[test]
    fn the_points_of_the_songs_are_kept_over_a_restart() {
        let core = || {
            let mut c = crate::script::standard();
            c.media.insert("goals/a".into(), crate::core::ClipInfo { length: 100_000, title: None, artist: None, art: None, ..Default::default() });
            c
        };
        let mut from = Hub::new(core());
        let id = from.connect();
        assert_eq!(lines(&from.line(id, "POINTS goals/a IN 5000 OUT 40000", 0)), ["202 POINTS OK"]);
        assert_eq!(from.line(id, "POINTS goals/a", 0).lines[1].1, r#"{"in":5000,"out":40000}"#);
        assert_eq!(from.session_json()["modified"], json!(false));
        let mut hub = Hub::new(core());
        hub.restore(serde_json::from_str(&from.state_json()).unwrap());
        let id = hub.connect();
        assert_eq!(hub.line(id, "POINTS goals/a", 0).lines[1].1, r#"{"in":5000,"out":40000}"#);
    }

    /// Requirements: RP-119.
    #[test]
    fn a_venues_song_is_heard_by_the_track_confirmed_and_kept_over_a_restart() {
        let disk = MemStore::default();
        let start = || Hub::new(Core::with_channels([1])).with_store(Box::new(disk.clone()));
        let mut h = start();
        let id = h.connect();
        let run = |h: &mut Hub, l: &str| {
            let out = h.line(id, l, 0);
            let audio = h.for_the_edge(out.audio.clone());
            (lines(&out).first().map(|l| l.to_string()).unwrap_or_default(), audio)
        };
        run(&mut h, "LANE ADD 1-60 Goal");
        let list =
            r#"{"format":"ovdj-songs","version":1,"venue":"Rink","made":5,"songs":[{"clip":"goals/a","title":"A","length":100000,"mark":"m1"}]}"#;
        assert_eq!(run(&mut h, &format!("VENUE IMPORT {list}")).0, "201 VENUE OK");
        // Planned with before a track is confirmed: nothing for the sound edge, and no sound.
        let (said, audio) = run(&mut h, "LOADBG 1-60 venue:m1");
        assert_eq!((said.as_str(), audio.len()), ("202 LOADBG OK", 0));
        assert_eq!(run(&mut h, "PLAY 1-60").0, "404 PLAY ERROR no song of Goal is in the music folder");
        run(&mut h, "GAIN venue:m1 -3");
        let uri = "spotify:track:4uLU6hMCjMI75M1A2tKUQC".to_string();
        let lane = Addr { channel: 1, layer: Some(60) };
        let (_, audio) = run(&mut h, &format!("STREAMING MATCH venue:m1 {uri}"));
        assert_eq!(audio, [Audio::Gain { clip: uri.clone(), db: Some(-3.0) }, Audio::Cue { lane, clip: uri.clone(), from: 0 }]);
        let (_, audio) = run(&mut h, "PLAY 1-60");
        assert!(audio.contains(&Audio::Start { lane, clip: uri.clone(), from: 0, fade_in: 0 }), "{audio:?}");
        // Spotify could not play it: the lane with the venue's song ends.
        assert!(
            lines(&{
                h.line(id, "SUBSCRIBE STATE", 0);
                h.spotify_failed(&uri, 10)
            })
            .contains(&"101 END")
        );
        let mut h = start();
        assert_eq!((h.core.venues.lists.len(), h.core.media.contains_key("venue:m1")), (1, true));
        disk.clone().put_venues("[".into()).unwrap();
        assert!(start().warning.is_some_and(|w| w.contains("venues")));
        assert!(h.line(0, "PING", 0).audio.is_empty());
    }

    /// Requirements: RP-118.
    #[test]
    fn there_is_no_export_before_every_file_is_read() {
        let mut core = Core::new();
        core.media.insert("goals/a".into(), ClipInfo { length: 1000, ..Default::default() });
        core.reading = Some((1, 2));
        let mut h = Hub::new(core);
        h.epoch = 1_700_000_000;
        let id = h.connect();
        assert_eq!(
            lines(&h.line(id, "MEDIA EXPORT Rink", 0)),
            ["503 MEDIA FAILED the songs on this computer are still being read: try again in a moment"]
        );
        h.media_read(&MediaChange::default(), 1_000);
        let out = h.line(id, "MEDIA EXPORT Rink", 5_000);
        let v: Value = serde_json::from_str(lines(&out)[1]).unwrap();
        assert_eq!((v["made"].as_u64(), v["songs"].as_array().unwrap().len()), (Some(1_700_000_005), 1));
    }

    /// Requirements: RP-117.
    #[test]
    fn a_files_spotify_track_is_confirmed_and_kept_by_the_files_mark() {
        let disk = MemStore::default();
        let start = |clip: &str| {
            let mut c = Core::new();
            c.media.insert(clip.into(), ClipInfo { length: 1000, mark: Some("m1".into()), ..Default::default() });
            c.media.insert("demo".into(), ClipInfo::default());
            let mut h = Hub::new(c).with_store(Box::new(disk.clone()));
            let id = h.connect();
            (h, id)
        };
        let uri = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
        let (mut h, id) = start("goals/a");
        // With Spotify off too: a link is a link. Nothing is looked up then.
        let out = h.line(id, "STREAMING MATCH goals/a https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC?si=x", 0);
        assert_eq!((lines(&out), out.jobs.len()), (vec!["202 STREAMING OK"], 0));
        assert_eq!(
            lines(&h.line(id, "STREAMING MATCH demo spotify:track:4uLU6hMCjMI75M1A2tKUQC", 0)),
            ["403 STREAMING ERROR that song cannot be matched with a Spotify track"],
            "no mark"
        );
        assert_eq!(lines(&h.line(id, "STREAMING FIND goals/a", 0)), ["503 STREAMING FAILED Spotify is not set up on this server"]);
        let kept = disk.clone().matches().unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&kept).unwrap()["matches"], json!({"m1": uri}));
        assert!(!h.state_json().contains("spotify:track"), "not in the state, nor in a session");
        // The file renamed while the server was off: the same file.
        let (mut h, id) = start("goals/b");
        assert!(h.line(id, "CINF goals/b", 0).lines[1].1.contains(uri));
        assert_eq!(lines(&h.line(id, "STREAMING MATCH goals/b NONE", 0)), ["202 STREAMING OK"]);
        assert!(!h.line(id, "CINF goals/b", 0).lines[1].1.contains("spotify"));
        // Damaged: told, as they were confirmed by hand.
        disk.clone().put_matches("{".into()).unwrap();
        let (h, _) = start("goals/b");
        assert!(h.warning.as_deref().is_some_and(|w| w.contains("Spotify matches")));
    }

    /// The songs' own levels (#92) are kept over a restart and go to the audio edge again; they are no session's.
    /// Requirements: RP-108.
    #[test]
    fn the_songs_own_levels_are_kept_over_a_restart() {
        let (mut from, id) = hub();
        let out = from.line(id, "GAIN goals/a -3.5", 0);
        assert_eq!(lines(&out)[0], "202 GAIN OK");
        assert!(lines(&out).iter().any(|l| l.contains(r#""clip":"goals/a","db":-3.5"#)), "{out:?}");
        assert_eq!(lines(&from.line(id, "GAIN goals/a", 0)), ["201 GAIN OK", "-3.5"]);
        let saved: Value = serde_json::from_str(&from.state_json()).unwrap();
        assert_eq!(saved["gains"], json!({"goals/a": -3.5}));
        assert_eq!(from.session_json()["modified"], json!(false), "no unsaved change");
        let (mut hub, id) = hub();
        let audio = hub.restore(serde_json::from_value(saved).unwrap());
        assert!(audio.contains(&Audio::Gain { clip: "goals/a".into(), db: Some(-3.5) }));
        assert_eq!(lines(&hub.line(id, "GAIN goals/a", 0)), ["201 GAIN OK", "-3.5"]);
    }

    /// The settings (and `--ovr`) are only the first start's: the adapters saved win, also "none"; a state from before
    /// #40 (none saved) keeps what the server was started with.
    /// Requirements: RP-80, RP-116.
    #[test]
    fn the_adapters_are_saved_and_the_settings_only_a_first_start() {
        let mut from = Hub::new(crate::script::standard());
        from.game.poller = true;
        let id = from.connect();
        let saved = |hub: &mut Hub| serde_json::from_str::<Value>(&hub.state_json()).unwrap();
        let back = |json: &Value, start: Adapters| {
            let mut hub = Hub::new(crate::script::standard());
            (hub.game.gametime, hub.game.matchdata) = start;
            hub.restore(serde_json::from_value(json.clone()).unwrap());
            (hub.game.gametime, hub.game.matchdata)
        };
        const OFF: Adapters = (None, None);
        assert_eq!(lines(&from.line(id, "MATCH GAMETIME OVR", 0)), ["202 MATCH OK"]);
        let time = saved(&mut from);
        assert_eq!(time["adapters"], json!({"gametime": "ovr", "matchdata": null}));
        assert!(time.get("ovr").is_none());
        assert_eq!((back(&time, OFF), back(&time, OVR)), ((OVR.0, None), (OVR.0, None)));
        from.line(id, "MATCH GAMETIME OFF", 0);
        from.line(id, "MATCH OVR ON", 0);
        assert_eq!(back(&saved(&mut from), OFF), (None, OVR.1));
        from.line(id, "MATCH OVR OFF", 0);
        let mut old = saved(&mut from);
        assert_eq!(back(&old, OVR), OFF, "saved off, on in the settings");
        // From before #191: the one switch was for both.
        old.as_object_mut().unwrap().remove("adapters");
        assert_eq!((back(&old, OVR), back(&old, OFF)), (OVR, OFF), "none saved: as started");
        old["ovr"] = json!(true);
        assert_eq!(back(&old, OFF), OVR);
        old["ovr"] = json!(false);
        assert_eq!(back(&old, OVR), OFF);
        // Not in a session, so a switch is no unsaved change.
        assert_eq!(from.session_json()["modified"], json!(false));
    }

    #[test]
    fn the_state_has_the_match() {
        let mut hub = Hub::new(Core::new());
        let id = hub.connect();
        for cmd in ["SUBSCRIBE", "INFO"] {
            let out = hub.line(id, cmd, 0);
            let state: Value = serde_json::from_str(&out.lines[1].1).unwrap();
            assert!(state["channels"].is_object(), "{cmd}");
            assert_eq!(state["match"]["score"], json!({"home": 0, "away": 0}), "{cmd}");
            assert_eq!(state["match"]["penalties"], json!([]), "{cmd}");
            assert_eq!(state["match"]["polling"], false, "{cmd}");
            assert_eq!(state["match"]["ovr"], false, "{cmd}");
            assert_eq!(state["match"]["on"], false, "{cmd}");
        }
    }

    /// Requirements: RP-52, RP-79.
    #[test]
    fn streaming_state_is_by_service() {
        let (mut h, id) = hub();
        let state: Value = serde_json::from_str(&h.line(id, "INFO", 0).lines[1].1).unwrap();
        assert_eq!(state["streaming"]["spotify"]["service"], "spotify");
        assert_eq!(state["streaming"]["spotify"]["state"], "off");
        assert!(state.get("spotify").is_none(), "only under streaming");
        // No Spotify here: the status is read, the rest refused; another service is not available at all.
        assert_eq!(lines(&h.line(id, "STREAMING SPOTIFY LOGIN", 0)), ["503 STREAMING FAILED Spotify is not set up on this server"]);
        assert_eq!(
            lines(&h.line(id, "STREAMING LINK spotify:track:7ouMYWpwJ422jRcDASZB7P", 0)),
            ["503 STREAMING FAILED Spotify is not set up on this server"]
        );
        assert_eq!(lines(&h.line(id, "STREAMING TIDAL", 0)), ["404 STREAMING ERROR this server does not know the service TIDAL"]);
        // A new status is an event with its service, and the state follows it.
        let mut on = spotify_json(&spotify::Status::off("x"));
        on["state"] = "ready".into();
        let out = h.spotify_status(on.clone(), 0);
        assert_eq!(lines(&out)[0], "101 STREAMING");
        let event: Value = serde_json::from_str(lines(&out)[1]).unwrap();
        assert_eq!((event["service"].as_str(), event["state"].as_str()), (Some("spotify"), Some("ready")));
        let out = h.line(id, "STREAMING", 0);
        assert_eq!(lines(&out)[0], "201 STREAMING OK");
        assert_eq!(serde_json::from_str::<Value>(lines(&out)[1]).unwrap(), json!({"spotify": on}));
    }

    /// Requirements: RP-81, RP-82.
    #[test]
    fn the_streaming_tracks_learned_are_listed_and_kept_over_a_restart() {
        let disk = MemStore::default();
        let start = || {
            let mut core = crate::script::standard();
            core.media
                .insert("goals/a".into(), ClipInfo { length: 100_000, title: Some("A goal".into()), artist: None, art: None, ..Default::default() });
            let mut h = Hub::new(core).with_store(Box::new(disk.clone()));
            let id = h.connect();
            (h, id)
        };
        let (mut h, id) = start();
        // Nothing learned yet: an empty list, with Spotify off too. Files are not streaming tracks.
        assert_eq!(lines(&h.line(id, "STREAMING TRACKS", 0)), ["200 STREAMING OK", ""]);
        let track = |id: &str, title: &str, artist: &str| spotify::Track {
            uri: format!("spotify:track:{id}"),
            title: title.into(),
            artist: artist.into(),
            ms: 200_000,
            art: (id == "b").then(|| "https://i.scdn.co/image/b".to_string()),
        };
        let job = Job { client: id, req: None, name: "STREAMING".into(), op: JobOp::Link("spotify:album:x".into()) };
        let tracks = vec![track("b", "Rock The Rink", "The Zambonis"), track("a", "Organ Fanfare", "Blue Line Band")];
        h.spotify_done(job, Done::Tracks(tracks), 0);
        let listed = [
            r#"{"clip":"spotify:track:a","title":"Organ Fanfare","artist":"Blue Line Band","length":200000}"#,
            r#"{"clip":"spotify:track:b","title":"Rock The Rink","artist":"The Zambonis","length":200000,"art":"https://i.scdn.co/image/b"}"#,
        ];
        let want: Vec<&str> = ["200 STREAMING OK"].into_iter().chain(listed).chain([""]).collect();
        assert_eq!(lines(&h.line(id, "STREAMING TRACKS", 0)), want, "by title");
        // Its length learned anew while it is on a lane, the lane's time is another: the screens are told (#135).
        h.line(id, "SUBSCRIBE STATE", 0);
        h.line(id, "LOADBG 1-20 spotify:track:a", 0);
        let total = |h: &mut Hub| h.core.info(Some(Addr { channel: 1, layer: Some(20) }), 0).unwrap()["time"]["total"].clone();
        assert_eq!(total(&mut h), 200_000);
        let job = || Job { client: id, req: None, name: "STREAMING".into(), op: JobOp::Link("spotify:track:a".into()) };
        let longer = spotify::Track { ms: 210_000, ..track("a", "Organ Fanfare", "Blue Line Band") };
        let out = h.spotify_done(job(), Done::Tracks(vec![longer]), 0);
        assert!(lines(&out).contains(&"101 MEDIA"), "{:?}", lines(&out));
        assert_eq!(total(&mut h), 210_000);
        let out = h.spotify_done(job(), Done::Tracks(vec![track("a", "Organ Fanfare", "Blue Line Band")]), 0);
        assert!(lines(&out).contains(&"101 MEDIA"));
        let out = h.spotify_done(job(), Done::Tracks(vec![track("a", "Organ Fanfare", "Blue Line Band")]), 0);
        assert!(!lines(&out).contains(&"101 MEDIA"), "nothing new");
        // After a restart they are known still: listed, and CINF has their title and artist.
        let (mut h, id) = start();
        assert_eq!(lines(&h.line(id, "STREAMING TRACKS", 0)), want);
        let out = h.line(id, "CINF spotify:track:b", 0);
        let cinf = serde_json::from_str::<Value>(lines(&out)[1]).unwrap();
        assert_eq!((cinf["title"].as_str(), cinf["art"].as_str()), (Some("Rock The Rink"), Some("https://i.scdn.co/image/b")));
        let out = h.line(id, "CINF spotify:track:a", 0);
        assert!(serde_json::from_str::<Value>(lines(&out)[1]).unwrap().get("art").is_none(), "no cover: no art key");
        // A damaged file is left alone: nothing known, and the server runs.
        disk.clone().put_tracks("{".into()).unwrap();
        let (mut h, id) = start();
        assert_eq!(lines(&h.line(id, "STREAMING TRACKS", 0)), ["200 STREAMING OK", ""]);
    }

    /// Requirements: RP-88. A file from before #82 (no covers) loads; once Spotify is ready each track without a
    /// cover is looked up once (not demo tracks, nor again at the next ready), and the cover found is kept.
    #[test]
    fn covers_are_fetched_for_tracks_learned_without_them() {
        let disk = MemStore::default();
        disk.clone()
            .put_tracks(
                r#"{"version":1,"tracks":[{"clip":"spotify:track:old","title":"Old","artist":"A","length":1000},
                   {"clip":"spotify:track:demo-x","title":"Demo","artist":"B","length":1000}]}"#
                    .into(),
            )
            .unwrap();
        let mut h = Hub::new(crate::script::standard()).with_store(Box::new(disk.clone()));
        let id = h.connect();
        assert_eq!(lines(&h.line(id, "STREAMING TRACKS", 0)).len(), 4, "the old file loads");
        let mut ready = spotify_json(&spotify::Status::off("x"));
        ready["state"] = "ready".into();
        let out = h.spotify_status(ready.clone(), 0);
        let asked: Vec<String> = out.jobs.iter().map(|j| format!("{:?}", j.op)).collect();
        assert_eq!(asked, [r#"Learn("spotify:track:old")"#]);
        h.spotify_status(spotify_json(&spotify::Status::off("x")), 0);
        assert!(h.spotify_status(ready, 0).jobs.is_empty(), "asked once since the start");
        let found = spotify::Track {
            uri: "spotify:track:old".into(),
            title: "Old".into(),
            artist: "A".into(),
            ms: 1000,
            art: Some("https://i.scdn.co/image/o".into()),
        };
        let job = out.jobs.into_iter().next().unwrap();
        h.line(id, "SUBSCRIBE", 0);
        let out = h.spotify_done(job, Done::Tracks(vec![found]), 0);
        let got = lines(&out);
        assert_eq!(got.first().map(|l| l.split(' ').nth(1)), Some(Some("MEDIA")), "no answer, a MEDIA event: {got:?}");
        assert!(got[1].contains(r#""added":["spotify:track:old"]"#));
        assert!(disk.clone().tracks().unwrap().unwrap().contains("https://i.scdn.co/image/o"), "kept");
    }

    fn spotify_ready(h: &mut Hub) {
        let mut ready = spotify_json(&spotify::Status::off("x"));
        ready["state"] = "ready".into();
        h.spotify_status(ready, 0);
    }
    fn found(id: &str) -> Done {
        Done::Tracks(vec![spotify::Track { uri: format!("spotify:track:{id}"), title: "T".into(), artist: "A".into(), ms: 60_000, art: None }])
    }
    const TRACK: &str = "4uLU6hMCjMI75M1A2tKUQC";

    /// Requirements: RP-102 (#160): a track put in the plan is looked up first, as one added at the end.
    #[test]
    fn a_new_spotify_track_can_be_put_in_the_plan() {
        let (mut h, id) = hub();
        spotify_ready(&mut h);
        let out = h.line(id, &format!("LOADBG 1-60 spotify:track:{TRACK} PLAN 1"), 0);
        assert!(out.lines.is_empty() && out.jobs.len() == 1, "{out:?}");
        let out = h.spotify_done(out.jobs[0].clone(), found(TRACK), 10);
        assert_eq!(lines(&out)[0], "202 LOADBG OK");
    }

    /// Requirements: RP-22 (#160).
    #[test]
    fn a_command_resent_while_spotify_is_asked_runs_once() {
        let (mut h, id) = hub();
        spotify_ready(&mut h);
        h.line(id, "HELLO 0.1 desk", 0);
        let load = format!("REQ 7 LOADBG 1-60 spotify:track:{TRACK}");
        let job = h.line(id, &load, 0).jobs.remove(0);
        assert!(h.line(id, &load, 10).jobs.is_empty(), "it is on its way");
        // The screen comes back on a new connection and sends it again: the answer goes there.
        h.disconnect(id);
        let id = h.connect();
        h.line(id, "HELLO 0.1 desk", 20);
        assert!(h.line(id, &load, 20).jobs.is_empty());
        let out = h.spotify_done(job, found(TRACK), 30);
        assert_eq!(out.lines, [(id, "RES 7 202 LOADBG OK".to_string())]);
        assert_eq!(lines(&h.line(id, &load, 40)), ["RES 7 202 LOADBG OK"]);
        assert_eq!(h.core.channels[&1].lanes[&60].entries(), 1);
    }

    /// Requirements: RP-41 (#383): somebody tidies the music folder between two games.
    #[test]
    fn a_session_and_a_game_type_saved_before_follow_a_renamed_file() {
        let disk = MemStore::default();
        let info = |ms| ClipInfo { length: ms, ..Default::default() };
        let start = |clips: &[&str]| {
            let mut core = crate::script::standard();
            clips.iter().for_each(|c| drop(core.media.insert(c.to_string(), info(100_000))));
            let mut h = Hub::new(core).with_store(Box::new(disk.clone()));
            let id = h.connect();
            (h, id)
        };
        let renamed = |from: &str, to: &str| MediaChange {
            added: vec![(to.into(), info(100_000))],
            renamed: vec![(from.into(), to.into())],
            ..Default::default()
        };
        let songs = |h: &Hub| {
            let l = h.core.info(Some(Addr { channel: 1, layer: Some(60) }), 0).unwrap();
            (
                l["background"]["clip"].clone(),
                l["background"].get("missing").is_some(),
                l["waiting"][0]["clip"].clone(),
                l["starts"].clone(),
                l["ends"].clone(),
            )
        };
        let (mut h, id) = start(&["goals/a", "goals/b"]);
        for l in ["LOADBG 1-60 goals/a SEEK 500", "ENDPOINT 1-60 goals/a 9000", "LOADBG 1-60 goals/b", "SESSION SAVE s"] {
            assert!(lines(&h.line(id, l, 0))[0].starts_with("202 "), "{l}");
        }
        let game_type = h.line(id, "GAMETYPE GET", 0).lines[1].1.clone();
        // renamed twice, with a restart between
        h.media(&renamed("goals/a", "goals/x"), 0);
        let (mut h, id) = start(&["goals/x", "goals/b"]);
        h.restore(serde_json::from_str(&disk.state().unwrap()).unwrap());
        h.media(&renamed("goals/x", "goals/moved a"), 0);
        let now = (json!("goals/moved a"), false, json!("goals/b"), json!({"goals/moved a": 500}), json!({"goals/moved a": 9_000}));
        for load in ["SESSION LOAD s".to_string(), format!("GAMETYPE LOAD {game_type}")] {
            h.line(id, "SESSION NEW", 0);
            assert!(lines(&h.line(id, &load, 0))[0].starts_with("20"), "{load}");
            assert_eq!(songs(&h), now, "{load}");
            if load.starts_with("SESSION") {
                assert_eq!(h.session_json(), json!({"name": "s", "modified": false}), "nothing to save");
            }
        }
        let checked: Value = serde_json::from_str(&h.line(id, &format!("GAMETYPE CHECK {game_type}"), 0).lines[1].1).unwrap();
        assert_eq!(checked["missing"], json!([]));
        // Another file has the old name now: that is the one that is meant.
        h.media(&MediaChange { added: vec![("goals/a".into(), info(50_000))], ..Default::default() }, 0);
        h.line(id, "SESSION LOAD s", 0);
        assert_eq!(songs(&h).0, "goals/a");
        // Back to the name it had: nothing is left of the way there.
        h.media(&MediaChange { removed: vec!["goals/a".into()], ..Default::default() }, 0);
        h.media(&renamed("goals/moved a", "goals/a"), 0);
        assert_eq!(h.core.renamed.get("goals/a"), None);
        assert_eq!(h.core.renamed.get("goals/x").map(String::as_str), Some("goals/a"));
    }

    /// Requirements: RP-64 (#160): a file that is not here is missing after a restart too, until it turns up.
    #[test]
    fn a_song_the_folder_lacks_is_missing_after_a_restart() {
        let disk = MemStore::default();
        let (mut h, id) = hub();
        h = h.with_store(Box::new(disk.clone()));
        h.line(id, "LOADBG 1-60 goals/a", 0);
        let mut h = Hub::new(crate::script::standard());
        h.restore(serde_json::from_str(&disk.state().unwrap()).unwrap());
        let id = h.connect();
        h.line(id, "SUBSCRIBE", 0);
        let cue = |h: &Hub| h.core.info(Some(Addr { channel: 1, layer: Some(60) }), 0).unwrap()["background"].clone();
        assert_eq!(cue(&h)["missing"], true);
        let change = MediaChange { added: vec![("goals/a".into(), ClipInfo { length: 1_000, ..Default::default() })], ..Default::default() };
        assert!(lines(&h.media(&change, 0)).contains(&"101 LOADBG"), "the lane's screens hear that it is there");
        assert!(cue(&h).get("missing").is_none());
    }

    /// Requirements: RP-46 (#375): the scripts hear of the hand-overs at the start, and what they change is saved then.
    #[test]
    fn the_session_is_known_after_every_restart() {
        let disk = MemStore::default();
        let start = || {
            let mut core = crate::script::standard();
            core.media.insert("goals/a".into(), ClipInfo { length: 100_000, ..Default::default() });
            Hub::new(core).with_store(Box::new(disk.clone()))
        };
        let mut h = start();
        let id = h.connect();
        for l in ["LOADBG 1-60 goals/a", "LOADBG 1-20 goals/a", r#"SESSION SAVE "x y""#, "LANE SET 1-60 THEN 1-20 BEAT 8"] {
            assert!(lines(&h.line(id, l, 0))[0].starts_with("202 "));
        }
        for n in 1..4 {
            let mut h = start();
            h.restore(serde_json::from_str(&disk.state().unwrap()).unwrap());
            assert_eq!(h.session_json(), json!({"name": "x y", "modified": true}), "restart {n}");
            let saved: Value = serde_json::from_str(&disk.state().unwrap()).unwrap();
            assert_eq!(saved["session"], "x y", "saved at restart {n}");
        }
    }

    /// Requirements: RP-17 (#160): a song that failed as the next press came does not end the one that press started.
    #[test]
    fn a_failure_of_an_earlier_song_is_dropped() {
        let (mut h, id) = hub();
        let lane = Addr { channel: 1, layer: Some(60) };
        h.line(id, "PLAY 1-60 goals/a", 0);
        h.line(id, "STOP 1-60", 10);
        h.line(id, "PLAY 1-60 goals/a", 10);
        assert!(h.failed_take(lane, 1, 20).lines.is_empty());
        assert!(lines(&h.failed_take(lane, 2, 20))[1].contains("FAILED"));
    }

    /// The format is the game's, as the teams are: over a restart, into the next game, and in a session's file. The
    /// venue's own are the server's. One as before it was there is not written, so that no saved session changed.
    /// Requirements: RP-151.
    #[test]
    fn the_game_format_is_kept_with_the_game() {
        let mut hub = Hub::new(crate::script::standard());
        let id = hub.connect();
        assert!(!hub.state_json().contains("format"));
        assert_eq!(lines(&hub.line(id, "MATCH FORMAT SAVE U12 PERIODS 2 LENGTH 15:00", 0)), ["202 MATCH OK"]);
        hub.line(id, "SESSION SAVE Cup", 0);
        hub.line(id, "MATCH GAME 7", 0);
        hub.line(id, "SESSION RESTART", 0);
        assert_eq!(hub.game.format.name, "U12");
        let mut again = Hub::new(crate::script::standard());
        again.restore(serde_json::from_str(&hub.state_json()).unwrap());
        assert_eq!((again.game.format.clone(), again.game.formats.len()), (hub.game.format.clone(), 1));
        hub.line(id, "MATCH FORMAT USE Seniors", 0);
        hub.line(id, "SESSION LOAD Cup FRESH", 0);
        assert_eq!((hub.game.format.periods, hub.game.format.length), (2, 900));
    }

    /// A score that is not OVR's is saved while OVR gives the match data, and no player's name with it.
    /// Requirements: RP-50, RP-115.
    #[test]
    fn a_score_by_hand_next_to_ovrs_match_data_is_saved() {
        let mut hub = Hub::new(crate::script::standard());
        hub.game.poller = true;
        let id = hub.connect();
        hub.line(id, "MATCH MATCHDATA OVR", 0);
        hub.line(id, "MATCH GAME 1", 0);
        hub.ovr_page("1", ovr::parse_events(include_str!("../tests/ovr/events-live-1.html")).unwrap());
        assert_eq!(lines(&hub.line(id, "MATCH SET SCORE 3 2 PERIOD 2", 0)), ["202 MATCH OK"]);
        assert_eq!(hub.game.json()["mismatch"], json!(true));
        let saved = hub.state_json();
        assert!(!saved.contains("Testsson"));
        let mut again = Hub::new(crate::script::standard());
        again.restore(serde_json::from_str(&saved).unwrap());
        assert_eq!((again.game.time.score, again.game.time.period), ((3, 2), 2));
        // Set over OVR's own score it is saved as well; what OVR reports is not.
        hub.line(id, "MATCH GAMETIME OVR", 0);
        assert_eq!(hub.show().match_.score, (3, 2), "the last by hand");
        hub.line(id, "MATCH SET HOME 7", 0);
        assert_eq!(hub.show().match_.score, (7, 1));
    }

    /// A hub with these instances: what each script does in `run`.
    fn automated(runs: &[&str]) -> (Hub, Id) {
        let (mut h, id) = hub();
        h.core.media.insert("pause/p".into(), ClipInfo { length: 200_000, ..Default::default() });
        let text = |run: &str| format!("return {{ name = \"T\", run = function() {run} end }}");
        let all: Vec<(String, String)> = runs.iter().enumerate().map(|(i, r)| (format!("t{i}"), text(r))).collect();
        h.scripts(&all, 0);
        for (i, _) in all {
            let out = h.line(id, &format!("AUTOMATION ADD {i}"), 0);
            assert_eq!(lines(&out)[0], "201 AUTOMATION OK", "{:?}", lines(&out));
        }
        (h, id)
    }

    /// What the scripts logged and sent since the start.
    fn logged(h: &Hub) -> Vec<String> {
        let one = |e: &automation::Entry| e.0.get("line").or(e.0.get("text")).and_then(Value::as_str).unwrap_or_default().to_string();
        h.automation.log(1000).map(one).collect()
    }

    /// Requirements: RP-161.
    #[test]
    fn two_scripts_that_answer_each_other_for_ever_are_stopped_and_the_music_goes_on() {
        let (mut h, id) = automated(&[
            "ovdj.on(\"lane_start\", function(e) if e.lane == \"1-60\" then ovdj.stop(\"1-60\") end end)",
            "ovdj.on(\"lane_stop\", function(e) if e.lane == \"1-60\" then ovdj.play(\"1-60\", {clip = \"goals/a\"}) end end)",
        ]);
        h.line(id, "PLAY 2-10 pause/p", 0);
        h.line(id, "PLAY 1-60 goals/a", 10);
        let errors: Vec<Value> = h.automation.json().as_array().unwrap().iter().map(|i| i["error_id"].clone()).collect();
        assert_eq!(errors, ["automation.answers_others", "automation.answers_others"]);
        assert!(h.core.running(20).iter().any(|(a, _)| a.to_string() == "2-10"));
        assert_eq!(lines(&h.line(id, "PLAY 1-20 pause/p", 30))[0], "202 PLAY OK");
    }

    /// The hub goes on until `to`, ms, as the server lets it.
    fn on_until(h: &mut Hub, from: u64, to: u64) {
        (from..to).step_by(50).for_each(|now| drop(h.tick(now)));
    }

    /// The error of each instance.
    fn errors(h: &Hub) -> Vec<String> {
        h.automation.json().as_array().unwrap().iter().map(|i| i["error"].as_str().unwrap_or_default().into()).collect()
    }

    /// Requirements: RP-161.
    #[test]
    fn scripts_that_answer_each_other_slowly_are_stopped_too_and_say_which_they_are() {
        let on = |from: &str, to: &str, wait: u32| {
            format!(
                "ovdj.on(\"lane_start\", function(e) if e.lane == \"{from}\" then ovdj.after({wait}, function() ovdj.play(\"{to}\", {{clip = \"goals/a\"}}) end) end end)"
            )
        };
        // one that only listens, and answers with what nobody hears, goes on
        let duck = "ovdj.on(\"lane_start\", function() ovdj.send(\"MIXER 1-20 VOLUME 0.5\") end)";
        for wait in [50, 1_000] {
            let (mut h, id) = automated(&[&on("1-50", "1-60", wait), duck, &on("1-60", "1-50", wait)]);
            h.line(id, "AUTOMATION SET 3 NAME \"Second\"", 0);
            h.line(id, "PLAY 2-10 pause/p", 0);
            h.line(id, "PLAY 1-50 goals/a", 10);
            on_until(&mut h, 50, 60_000);
            let they = |other: &str| format!("it and {other} started each other again and again, so they were stopped");
            assert_eq!(errors(&h), [they("Second"), String::new(), they("T")], "{wait}");
            let plays = logged(&h).iter().filter(|l| l.starts_with("PLAY")).count();
            assert_eq!(plays, 2 * 20, "{wait}");
            assert!(h.core.running(60_000).iter().any(|(a, _)| a.to_string() == "2-10"));
        }
        // one alone
        let (mut h, id) = automated(&[&on("1-60", "1-60", 50).replace("lane_start", "song_start")]);
        h.line(id, "PLAY 1-60 goals/a", 10);
        on_until(&mut h, 50, 10_000);
        assert_eq!(errors(&h), ["it started itself again and again, so it was stopped"]);
    }

    /// Requirements: RP-161.
    #[test]
    fn a_script_that_does_much_on_purpose_goes_on() {
        // a wait that begins the next one is no answer
        let count = "local function on() ovdj.send(\"MIXER 1-20 VOLUME 0.5\") ovdj.play(\"1-60\", {clip = \"goals/a\"}) ovdj.after(200, on) end
            ovdj.on(\"pressed\", on)";
        // nor is what a person does, however often
        let stop = "ovdj.on(\"song_start\", function(e) if e.lane == \"1-50\" then ovdj.stop(\"1-50\") end end)";
        let (mut h, id) = automated(&[count, stop]);
        h.line(id, "LOADBG 1-20 pause/p", 0);
        h.line(id, "PLAY 1-20", 10);
        for n in 0..600 {
            h.line(id, "PLAY 1-50 goals/a", n * 100 + 20);
            h.tick(n * 100 + 50);
        }
        assert_eq!(errors(&h), ["", ""]);
        let sent = logged(&h);
        assert!(sent.iter().any(|l| l.starts_with("PLAY 1-60")) && sent.iter().any(|l| l == "STOP 1-50"), "{sent:?}");
    }

    /// Requirements: RP-179.
    #[test]
    fn a_script_knows_the_time_and_when_the_game_of_today_starts() {
        let (h, id) = automated(&["ovdj.on(\"pressed\", function() local s = ovdj.state() ovdj.log(s.start, s.wall) end)"]);
        let mut h =
            h.with_clock(Box::new(|now| Stamp { ms: now, text: format!("2026-12-{}T09:58:30.500+01:00", if now < 1_000 { 20 } else { 21 }) }));
        (h.game.gametime, h.game.matchdata) = crate::game::OVR;
        h.line(id, "MATCH GAME 1", 0);
        h.ovr_page("1", crate::ovr::parse_events(include_str!("../tests/ovr/events-live-1.html")).unwrap());
        let mut says = |now| {
            h.line(id, "LOADBG 1-60 goals/a", now);
            h.line(id, "PLAY 1-60", now);
            h.automation.log(1).next().unwrap().0["text"].as_str().unwrap().to_string()
        };
        assert_eq!(says(10), "10:05 35910.5");
        // tomorrow it is not today's game
        assert_eq!(says(2_000), "nil 35910.5");
    }

    /// Requirements: RP-201, RP-202 (#419).
    #[test]
    fn a_script_arms_a_transition_and_hears_it_and_its_own_songs_do_not_use_it() {
        let run = r#"ovdj.on("transition_armed", function(e) ovdj.log(e.kind, e.length) end)
            ovdj.on("pressed", function(e) if e.lane == "1-20" then ovdj.arm{kind = "crossfade", length = 2.5}; 
                ovdj.log("now", ovdj.transition().length)
                ovdj.after(5000, function() ovdj.play("1-60") end) end end)"#;
        let (mut h, id) = automated(&[run]);
        for l in ["LOADBG 1-20 pause/p", "LOADBG 1-60 goals/a", "PLAY 1-20"] {
            h.line(id, l, 0);
        }
        let all = logged(&h).join("; ");
        assert!(all.contains("crossfade 2.5") && all.contains("now 2.5"), "{all}");
        let fade = |o: &Out| o.audio.iter().find_map(|a| if let Audio::Start { fade_in, .. } = a { Some(*fade_in) } else { None });
        // its own play is a cut, a press uses what is armed
        assert_eq!(fade(&h.tick(5_000)), Some(0));
        h.line(id, "STOP 1-60", 6_000);
        h.line(id, "LOADBG 1-60 goals/a", 6_000);
        assert_eq!(fade(&h.line(id, "PLAY 1-60", 10_000)), Some(2_500));
    }

    /// Requirements: RP-159.
    #[test]
    fn the_scripts_hear_the_lanes_and_why_a_song_ends() {
        let on = |e: &str, say: &str| format!("ovdj.on(\"{e}\", function(e) ovdj.log(\"{e}\", {say}) end)");
        let all = [
            on("song_start", "e.lane, e.clip"),
            on("song_end", "e.lane, e.why"),
            on("lane_start", "e.lane"),
            on("lane_stop", "e.lane"),
            on("pressed", "e.lane"),
        ];
        let (mut h, id) = automated(&[&all.join(" ")]);
        let mut said = 0;
        let mut now = 0;
        let mut news = |h: &mut Hub, line: &str| {
            now += 1000;
            h.line(id, line, now);
            let all = logged(h);
            let new = all[said..].join("; ");
            said = all.len();
            new
        };
        news(&mut h, "LOADBG 1-20 pause/p");
        assert_eq!(news(&mut h, "PLAY 1-20"), "pressed 1-20; song_start 1-20 pause/p; lane_start 1-20");
        // the break music is covered, and comes back
        assert_eq!(news(&mut h, "PLAY 1-60 goals/a"), "song_start 1-60 goals/a; lane_stop 1-20; lane_start 1-60");
        assert_eq!(news(&mut h, "PLAY 1-60 goals/a"), "song_end 1-60 replaced; song_start 1-60 goals/a");
        assert_eq!(news(&mut h, "STOP 1-60"), "song_end 1-60 stopped; lane_stop 1-60; lane_start 1-20");
        // a lane that does not come back
        assert_eq!(news(&mut h, "PLAY 1-50 goals/a"), "song_start 1-50 goals/a; lane_stop 1-20; lane_start 1-50");
        assert_eq!(news(&mut h, "PLAY 1-60 goals/a"), "song_end 1-50 covered; song_start 1-60 goals/a; lane_stop 1-50; lane_start 1-60");
        // a preview is no part of the show
        assert_eq!(news(&mut h, "PLAY 2-10 goals/a PREVIEW"), "");
        assert_eq!(news(&mut h, "STOP 2-10"), "");
        h.tick(200_000);
        assert_eq!(logged(&h)[said..].join("; "), "song_end 1-60 finished; lane_stop 1-60; lane_start 1-20");
    }

    /// Requirements: RP-159.
    #[test]
    fn the_scripts_hear_the_periods_the_clock_and_the_time() {
        let run = "ovdj.on(\"period_start\", function(e) ovdj.log(\"start\", e.period, e.overtime) end) \
             ovdj.on(\"period_end\", function(e) ovdj.log(\"end\", e.period, e.final) end) \
             ovdj.on(\"clock\", function(e) ovdj.log(e.clock, e.left) end) \
             ovdj.on(\"time\", function(e) ovdj.log(\"it is\", e.time) end)";
        let (mut h, id) = automated(&[run]);
        for l in ["PERIOD 1", "CLOCK 19:00", "CLOCK 20:00", "PERIOD 2", "PERIOD 3", "PERIOD 1"] {
            h.line(id, &format!("MATCH SET {l}"), 10);
        }
        assert_eq!(
            logged(&h),
            ["start 1 false", "19:00 60", "end 1 false", "20:00 0", "start 2 false", "end 2 false", "start 3 false"],
            "a period over by the clock ends once"
        );
        // another game, and a new one, are not what happens in this one
        h.line(id, "MATCH SET PERIOD 2 CLOCK 25:00", 20);
        let n = logged(&h).len();
        h.line(id, "SESSION NEW", 30);
        h.tick(59_000);
        assert_eq!(logged(&h)[n..], [""; 0]);
        h.tick(60_000);
        assert_eq!(logged(&h)[n..], ["it is 00:01"]);
    }

    /// Requirements: RP-160.
    #[test]
    fn a_script_may_run_the_show_and_not_change_what_is_the_operators() {
        let (mut h, _) = hub();
        let mut out = Out::default();
        let mut r = Reach { hub: &mut h, out: &mut out };
        for l in [
            "SESSION NEW",
            "SESSION PRIVATE ON",
            "GAMETYPE GET",
            "LANE REMOVE 1-60",
            "LANE ADD 1-70 x",
            "PAIR",
            "UNPAIR x",
            "ADMIN x ON",
            "PLAYLOG",
            "NETWORK",
            "BYE",
            "HELLO 0.1 x",
            "SUBSCRIBE",
            "STREAMING SPOTIFY LOGOUT",
            "AUTOMATION",
            "MATCH GAME 1",
            "VENUE LIST",
            "REQ 1 STOP 1-20",
            "PLAY PFL goals/a",
        ] {
            assert!(r.send(l, &Led::new()).is_err_and(|e| e.starts_with("503") || e.starts_with("403")), "{l}: {:?}", r.send(l, &Led::new()));
        }
        assert_eq!(r.send("NONSENSE", &Led::new()), Err("400 ERROR".into()));
        assert_eq!(r.send("PLAY 1-99", &Led::new()), Err("401 PLAY ERROR there is no lane 1-99".into()));
        assert_eq!(r.send("MIXER 1 MASTERVOLUME", &Led::new()), Ok("1.0".into()));
        assert_eq!(r.send("LANE SET 1-20 LOOP ON", &Led::new()), Ok(String::new()));
    }

    /// Requirements: RP-164.
    #[test]
    fn a_lane_hands_over_to_the_one_that_is_said_for_this_once() {
        let (mut h, id) = hub();
        h.line(id, "LANE SET 1-60 THEN 1-10 MIX 1000", 0);
        for l in ["LOADBG 1-20 goals/a", "PLAY 1-60 goals/a"] {
            h.line(id, l, 0);
        }
        for (l, code) in [
            ("PLAY 1-60 THEN 1-60 MIX 0", "403"),
            ("PLAY 1-60 THEN 1-99 MIX 0", "401"),
            ("PLAY 1-60 THEN 1-20 MIX", "402"),
            ("PLAY 1-60 THEN 1-20", "402"),
            ("PLAY 1-60 THEN 1-50 MIX 0", "404"),
            ("PLAY 1-20 THEN 1-60 MIX 0", "403"),
        ] {
            assert!(lines(&h.line(id, l, 500))[0].starts_with(code), "{l}");
        }
        let out = h.line(id, "PLAY 1-60 THEN 1-20 MIX 3000", 1000);
        assert_eq!(lines(&out)[..2], ["202 PLAY OK", "101 HANDOVER"]);
        assert!(lines(&out)[2].contains("\"to\":\"1-20\",\"mix\":3000"));
        assert_eq!(h.core.running(1000).iter().map(|(a, _)| a.to_string()).collect::<Vec<_>>(), ["1-20"]);
        assert!(lines(&h.line(id, "INFO 1-60", 1000))[1].contains("\"then\":{\"lane\":\"1-10\",\"mix\":1000}"), "what is set stays");
    }

    /// Requirements: RP-165.
    #[test]
    fn a_plain_hand_over_is_written_with_the_lane_and_nowhere_else() {
        let (mut h, id) = hub();
        h.line(id, "LANE SET 1-60 THEN 1-20 MIX 4000", 0);
        let file = |h: &mut Hub| -> Value { serde_json::from_str(lines(&h.line(id, "GAMETYPE GET G", 0))[1]).unwrap() };
        let then = |v: &Value| v["lanes"].as_array().unwrap().iter().find(|l| l["lane"] == "1-60").unwrap()["then"].clone();
        let v = file(&mut h);
        assert_eq!((then(&v), v.get("automation")), (json!({"lane": "1-20", "mix": 4000}), None), "as before the automation");
        // off, or with a name, there is more to it than the lane can say
        h.line(id, "AUTOMATION SET 1 OFF", 0);
        let v = file(&mut h);
        assert_eq!((then(&v), v["automation"][0]["on"].clone()), (Value::Null, json!(false)));
        h.line(id, "AUTOMATION SET 1 ON NAME Fanfare", 0);
        let v = file(&mut h);
        assert_eq!((then(&v), v["automation"][0]["name"].clone()), (json!({"lane": "1-20", "mix": 4000}), json!("Fanfare")));
        // and loading it does not make two of them
        h.line(id, &format!("GAMETYPE LOAD {v}"), 0);
        assert_eq!(h.automation.json().as_array().unwrap().len(), 1);
        assert_eq!(file(&mut h), v);
        // the lane goes, and with it a plain one; the one with a name waits for it
        h.line(id, "LANE SET 1-50 THEN 1-20 MIX 0", 0);
        h.line(id, "LANE REMOVE 1-20", 0);
        let left = h.automation.json();
        assert_eq!((left.as_array().unwrap().len(), &left[0]["error_id"]), (1, &json!("automation.lane_gone")));
    }

    /// Requirements: RP-165.
    #[test]
    fn a_song_that_fails_hands_over_by_the_script() {
        let (mut h, id) = hub();
        h.core.media.insert("pause/p".into(), ClipInfo { length: 200_000, ..Default::default() });
        for l in ["LANE SET 1-60 THEN 1-20 MIX 4000", "LOADBG 1-20 pause/p", "PLAY 1-60 goals/a"] {
            h.line(id, l, 0);
        }
        let to = line::parse_addr("1-60").unwrap();
        assert!(lines(&h.failed(to, 100)).contains(&"101 HANDOVER"));
        assert_eq!(h.core.running(100).iter().map(|(a, _)| a.to_string()).collect::<Vec<_>>(), ["1-20"]);
        assert_eq!(logged(&h), ["PLAY 1-60 THEN 1-20 MIX 4000"]);
    }
}
