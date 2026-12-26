//! The match, read as two sections (#191): the **game time** ([`GameTime`]: what a venue's scoreboard shows) and
//! the **match data** ([`Record`]: the game's events; the line-up). Each is fed by one adapter or none, switched while
//! the server runs ([`TimeAdapter`], [`DataAdapter`], [`Game::feed`]). Nothing is merged: when the two disagree about
//! the score the screens are told (`mismatch`). `MATCH SET` always works; an adapter's next report replaces what it set.
//!
//! Like the core it takes commands and the OVR edge's results, and gives replies and events (topic MATCH). The
//! read-out text is built by the screens, not here.
//!
//! Players' names are kept in memory only, for the running game, whatever the adapter.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::core::{Event, Reply};
use crate::line::{MatchOp, Topic};
use crate::ovr::{self, Change, Page, Roster};

/// Failed fetches in a row before OVR counts as down.
pub const FAILS: u32 = 3;

/// What feeds the game time. A score table over RS-232 comes later. By hand is no adapter: `MATCH SET` always works.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeAdapter {
    /// The game followed on OVR. 10 to 25 s late: to show, not to start music from.
    Ovr,
}

/// What feeds the match data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataAdapter {
    Ovr,
}

/// The adapters of the two sections. None: nothing feeds it; the game time is then only what `MATCH SET` says.
pub type Adapters = (Option<TimeAdapter>, Option<DataAdapter>);
/// OVR feeds both.
pub const OVR: Adapters = (Some(TimeAdapter::Ovr), Some(DataAdapter::Ovr));

/// The game time: what a venue's scoreboard shows, whichever adapter gives it. Shaped by what score tables send, as
/// they send the most; an adapter that does not know a field leaves it None. A table counts a period down: its clock
/// here is the periods before it and what is gone of this one ([`GameTime::left`] gives the time left back).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameTime {
    pub score: (u32, u32),
    /// 0 before the game, 1 to the format's last, then overtime, then the shots after it.
    pub period: u32,
    /// The total game time (`27:00` is 7 minutes into the 2nd period), as of the last report.
    pub clock: Option<String>,
    /// Whether the clock runs. OVR and by hand do not say.
    pub running: Option<bool>,
    /// How long the overtime is, in seconds. OVR and by hand do not say.
    pub overtime: Option<u32>,
    pub final_: bool,
    /// Each penalty given, running or not: [`GameTime::running_penalties`] are those of now.
    pub penalties: Vec<Penalty>,
    /// The timeouts taken, home and away.
    pub timeouts: (u32, u32),
}

/// A penalty as a scoreboard has it: a side and a number, no name (that is the line-up's, by the number).
#[derive(Clone, Debug, PartialEq)]
pub struct Penalty {
    /// The team's short form, as the adapter has it.
    pub team: String,
    /// `home` or `away`; None when the team is neither.
    pub side: Option<&'static str>,
    /// None for a team penalty.
    pub number: Option<String>,
    pub minutes: u32,
    /// Total game time; its time left is `end` less the clock.
    pub start: String,
    pub end: String,
}

/// The overtime of a [`Format`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Overtime {
    None,
    /// There is one; how long it is, nobody has said.
    #[default]
    Open,
    Length(u32),
}

/// How a game is played (#289): it differs by league. Chosen per game, kept in the session as the teams are.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(into = "Value", try_from = "Value")]
pub struct Format {
    pub name: String,
    /// 1 to 4.
    pub periods: u32,
    /// A period's length and an intermission's, seconds.
    pub length: u32,
    pub intermission: u32,
    pub overtime: Overtime,
    pub shootout: bool,
}

impl Default for Format {
    fn default() -> Self {
        Format { name: "Seniors".into(), periods: 3, length: 1200, intermission: 900, overtime: Overtime::Open, shootout: true }
    }
}

impl From<Format> for Value {
    fn from(f: Format) -> Value {
        let overtime = match f.overtime {
            Overtime::None => "none".into(),
            Overtime::Open => "open".into(),
            Overtime::Length(s) => mmss(s),
        };
        json!({"name": f.name, "periods": f.periods, "length": mmss(f.length), "intermission": mmss(f.intermission), "overtime": overtime, "shootout": f.shootout})
    }
}

impl TryFrom<Value> for Format {
    type Error = String;
    fn try_from(v: Value) -> Result<Format, String> {
        let time = |k: &str| v[k].as_str().map(secs).ok_or(format!("a game format without {k}"));
        let f = Format {
            name: v["name"].as_str().unwrap_or_default().into(),
            periods: v["periods"].as_u64().unwrap_or(0) as u32,
            length: time("length")?,
            intermission: time("intermission")?,
            overtime: match v["overtime"].as_str() {
                Some("none") => Overtime::None,
                Some("open") | None => Overtime::Open,
                Some(t) => Overtime::Length(secs(t)),
            },
            shootout: v["shootout"].as_bool().unwrap_or(false),
        };
        if f.good() { Ok(f) } else { Err(format!("not a game format: {v}")) }
    }
}

impl Format {
    /// Those every server has.
    pub fn built_in() -> [Format; 3] {
        let f = |name: &str, periods, length| Format { name: name.into(), periods, length, ..Format::default() };
        [Format::default(), f("F14", 2, 1200), f("Youth", 3, 900)]
    }

    /// A name of 1 to 30 characters, 1 to 4 periods (basketball has four, #455), and times that a game can have.
    pub fn good(&self) -> bool {
        (1..=30).contains(&self.name.chars().count())
            && self.name.trim() == self.name
            && !self.name.chars().any(char::is_control)
            && (1..=4).contains(&self.periods)
            && (60..=3600).contains(&self.length)
            && self.intermission <= 3600
            && !matches!(self.overtime, Overtime::Length(s) if !(60..=3600).contains(&s))
    }

    fn is(&self, name: &str) -> bool {
        self.name.to_lowercase() == name.trim().to_lowercase()
    }

    /// The seconds played before `period`.
    fn before(&self, period: u32) -> u32 {
        period.saturating_sub(1).min(self.periods) * self.length
    }

    /// OVR's period: its overtime comes after the format's last, whichever that is.
    fn ovr_period(&self, p: u32) -> u32 {
        if p >= ovr::OVERTIME { self.periods + 1 + (p - ovr::OVERTIME) } else { p }
    }

    /// What screens show as the period: 1 to the format's last, then `OT` (0 before the game).
    fn label(&self, p: u32) -> Value {
        if p > self.periods { "OT".into() } else { p.into() }
    }

    /// The site shows the time within the period over the score; the events run over the whole game. A clock that is
    /// before the period's start is within the period, and the periods before it are added.
    fn total_clock(&self, period: u32, clock: &str) -> String {
        let (start, s) = (self.before(period), secs(clock));
        if s < start { mmss(start + s) } else { clock.to_string() }
    }
}

impl GameTime {
    /// The time left in the period, seconds: None before the game, after it, without a clock, in an overtime of
    /// unknown length, or when the clock is not within the period.
    pub fn left(&self, f: &Format) -> Option<u32> {
        if self.period == 0 {
            return None;
        }
        let length = if self.period > f.periods { self.overtime(f)? } else { f.length };
        length.checked_sub(secs(self.clock.as_deref()?).checked_sub(f.before(self.period))?)
    }

    /// Where the period ends on the total clock, seconds; None before the game and in an overtime of unknown length.
    fn end(&self, f: &Format) -> Option<u32> {
        let length = if self.period > f.periods { self.overtime(f)? } else { f.length };
        (self.period > 0).then(|| f.before(self.period) + length)
    }

    /// How long the overtime is: as reported, else as the format has it.
    pub fn overtime(&self, f: &Format) -> Option<u32> {
        self.overtime.or(if let Overtime::Length(s) = f.overtime { Some(s) } else { None })
    }

    /// The penalties that have started and whose end is after the clock; none after the game.
    pub fn running_penalties(&self) -> impl Iterator<Item = &Penalty> {
        let now = self.clock.as_deref().map_or(0, secs);
        self.penalties.iter().filter(move |p| !self.final_ && secs(&p.start) <= now && secs(&p.end) > now)
    }

    /// What OVR's page says; `was` is what its page before said.
    fn from_ovr(page: &Page, was: Option<&GameTime>, f: &Format) -> GameTime {
        let last_goal = page.events.iter().rev().find_map(|e| if let ovr::Kind::Goal { score, .. } = e.kind { Some(score) } else { None });
        let period = page.period.or(page.events.last().map(|e| e.period)).map(|p| f.ovr_period(p)).or(was.map(|w| w.period)).unwrap_or(0);
        // The total game time: the site's clock within the period, or the last one kept, and never before the
        // last event.
        let last_event = page.events.last().map(|e| e.clock.clone());
        let clock = page.clock.as_deref().map(|c| f.total_clock(period, c)).or(was.and_then(|w| w.clock.clone()));
        let clock = match (clock, last_event) {
            (Some(c), Some(e)) => Some(if secs(&e) > secs(&c) { e } else { c }),
            (c, e) => c.or(e),
        };
        let side = |code: &str| {
            let is = |t: &Option<ovr::Team>| t.as_ref().is_some_and(|t| t.code == code);
            if is(&page.home) {
                Some("home")
            } else if is(&page.away) {
                Some("away")
            } else {
                None
            }
        };
        let penalties = page.events.iter().filter_map(|e| {
            let ovr::Kind::Penalty { minutes, player, from, to, .. } = &e.kind else { return None };
            let start = from.clone().unwrap_or_else(|| e.clock.clone());
            let end = to.clone().unwrap_or_else(|| mmss(secs(&start) + minutes * 60));
            Some(Penalty {
                team: e.team.clone(),
                side: side(&e.team),
                number: player.as_ref().map(|p| p.number.to_string()),
                minutes: *minutes,
                start,
                end,
            })
        });
        let timeouts = |s: &str| page.events.iter().filter(|e| e.kind == ovr::Kind::Timeout && side(&e.team) == Some(s)).count() as u32;
        GameTime {
            score: page.score.or(last_goal).unwrap_or((0, 0)),
            period,
            clock: clock.filter(|_| !page.final_),
            running: None,
            overtime: None,
            final_: page.final_,
            penalties: penalties.collect(),
            timeouts: (timeouts("home"), timeouts("away")),
        }
    }
}

/// What the clock by hand did (see [`Game::run`]).
pub enum Ran {
    No,
    /// It went on.
    On,
    /// It came to the period's end, and stands.
    Over(Event),
}

/// The match data: the game's record as its adapter last gave it.
#[derive(Default)]
pub struct Record {
    events: Vec<ovr::Event>,
    /// The score of the record, which may differ from the game time's.
    score: (u32, u32),
    stats: Option<ovr::Stats>,
}

#[derive(Default)]
pub struct Game {
    /// The time now, ms, and when the clock by hand was started, stopped or set, with what it said then, in ms: the part of a
    /// second that has gone is kept over a stop (#469).
    now: u64,
    ran: (u64, u64),
    /// The clock by hand has gone on by itself: what it said when somebody last started or set it (#477).
    pub from: Option<String>,
    /// What feeds the game time, and the match data. Server state (`MATCH GAMETIME`, `MATCH MATCHDATA`).
    pub gametime: Option<TimeAdapter>,
    pub matchdata: Option<DataAdapter>,
    /// The game time, as its adapter last gave it, or as set by hand since.
    pub time: GameTime,
    /// The game time was last set by hand: no report has come since.
    pub time_set: bool,
    /// How this game is played (#289), and the venue's own formats beside those built in.
    pub format: Format,
    pub formats: Vec<Format>,
    /// The match data, once its adapter gave some for this game.
    record: Option<Record>,
    /// What OVR's last page says of the game time, whichever adapter feeds it.
    ovr_time: Option<GameTime>,
    /// The game chosen on OVR (its id on stats.swehockey.se).
    pub game: Option<String>,
    /// OVR answers: the last page was read.
    pub connected: bool,
    fails: u32,
    /// The last page read for the game followed.
    pub page: Option<Page>,
    pub roster: Option<Roster>,
    /// The teams set by hand (`MATCH SET HOMENAME …`, #77), for a game without OVR: shown while OVR feeds nothing or
    /// has not named the teams, and until its next page. Kept as the score is (state, sessions); a new game keeps them, another OVR game drops them.
    pub hand: (Option<ovr::Team>, Option<ovr::Team>),
    /// Home and away: the team was set by hand since OVR's last page.
    hand_set: (bool, bool),
    /// Read marks, shared by every screen: event id → (read, changed since it was read).
    marks: HashMap<String, (bool, bool)>,
    /// The read marks of the other games followed since the server started, by game id: following one of them
    /// again brings back its own marks, never another game's. In memory only.
    kept: HashMap<String, HashMap<String, (bool, bool)>>,
    /// Counts the game changes (`MATCH GAME`), so the fetcher starts afresh even after a switch away and back
    /// between two of its reads.
    pub switches: u64,
    /// The OVR fetcher is running (feature `ovr`): the game chosen is polled while the connection is on.
    pub poller: bool,
    /// The day's games can be fetched (feature `ovr`); without it `MATCH GAMES` is 501.
    pub lists: bool,
    /// The district whose games `MATCH GAMES` lists (`[ovr] district`), its number on the site.
    pub district: u32,
    /// The local date (`YYYY-MM-DD`), for `MATCH GAMES` without one; set by the edge.
    pub today: Option<String>,
    /// `MATCH GAMES`: date → the list's JSON rows and when it was read (ms on the hub's clock).
    games: HashMap<String, (Vec<Value>, u64)>,
}

/// How long a day's list is kept before it is read again.
pub const GAMES_FOR_MS: u64 = 60_000;

/// Seconds of `mm:ss`.
pub(crate) fn secs(clock: &str) -> u32 {
    clock.split_once(':').map_or(0, |(m, s)| m.parse::<u32>().unwrap_or(0) * 60 + s.parse::<u32>().unwrap_or(0))
}

fn mmss(secs: u32) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

/// A team by hand, as `MATCH SET` changes it: a name (trimmed, at most 40 characters; empty takes the team off)
/// and a short form (no spaces, at most 4 characters, in capitals; made from the name when there is none). A short
/// form alone changes the team set before; with none set it is `403`.
fn hand_team(was: Option<&ovr::Team>, name: Option<&str>, code: Option<&str>) -> Result<Option<ovr::Team>, u16> {
    if name.is_none() && code.is_none() {
        return Ok(was.cloned());
    }
    let name: String = match name {
        Some(n) => n.trim().chars().filter(|c| !c.is_control()).take(40).collect(),
        None => was.ok_or(403u16)?.name.clone(),
    };
    if name.is_empty() {
        return if code.is_some_and(|c| !c.trim().is_empty()) { Err(403) } else { Ok(None) };
    }
    let given = code.map(|c| c.chars().filter(|c| c.is_alphanumeric()).take(4).collect::<String>());
    let code = match given {
        Some(c) if !c.is_empty() => c,
        // The short form made before stays while only the name changes; a new name gets a new one.
        _ if code.is_none() && was.is_some_and(|w| w.name == name) => was.expect("was").code.clone(),
        _ => name.chars().filter(|c| c.is_alphanumeric()).take(3).collect(),
    };
    Ok(Some(ovr::Team { name, code: code.to_uppercase() }))
}

fn ev(name: &'static str, body: Value) -> Event {
    let Value::Object(body) = body else { unreachable!("events are objects") };
    Event { name, topic: Topic::Match, body }
}

impl Game {
    /// `MATCH INFO`, and `match` in SUBSCRIBE's and INFO's state.
    pub fn json(&self) -> Value {
        let page = self.page.as_ref();
        let Value::Object(mut m) = json!({"game": self.game, "ovr": self.connected}) else { unreachable!() };
        let Value::Object(info) = self.info() else { unreachable!() };
        m.extend(info);
        let Value::Object(link) = self.link() else { unreachable!() };
        m.extend(link);
        m.insert("updated".into(), page.and_then(|p| p.updated.clone()).into());
        m.insert("stats".into(), self.record.as_ref().and_then(|r| r.stats.as_ref()).map_or(Value::Null, ovr::Stats::json));
        m.insert("formats".into(), self.all_formats());
        m.insert("events".into(), self.events().iter().map(|e| self.event_json(e)).collect::<Vec<_>>().into());
        Value::Object(m)
    }

    /// Every format there is, those built in first, each with whether it is one.
    fn all_formats(&self) -> Value {
        let one = |f: &Format, built_in: bool| {
            let mut v = Value::from(f.clone());
            v["built_in"] = built_in.into();
            v
        };
        Format::built_in().iter().map(|f| one(f, true)).chain(self.formats.iter().map(|f| one(f, false))).collect::<Vec<_>>().into()
    }

    /// This game is played so from now on. The game goes on where it is: an overtime stays one, and what OVR has
    /// said is read again with the new format, unless the game time was set by hand since.
    pub fn play_as(&mut self, f: Format) -> Vec<Event> {
        let (link, before) = (self.link(), self.shown());
        let was = std::mem::replace(&mut self.format, f);
        if self.time.period > was.periods {
            self.time.period = self.time.period - was.periods + self.format.periods;
        }
        if let Some(page) = &self.page {
            self.ovr_time = Some(GameTime::from_ovr(page, None, &self.format));
        }
        self.take_ovr(&link, &before, !self.time_set, false)
    }

    /// What OVR's last page says, whichever section it feeds: the score, and each side's penalties. None: nothing read.
    pub(crate) fn site(&self) -> Option<((u32, u32), &[Penalty])> {
        self.ovr_time.as_ref().filter(|_| self.on()).map(|t| (t.score, t.penalties.as_slice()))
    }

    /// The number of who made a team's `n`-th goal, when OVR says it. Its page has the score after each goal, and the first with
    /// that many for the team is the one.
    pub(crate) fn scorer(&self, home: bool, n: u32) -> Option<u32> {
        let goals = self.page.as_ref()?.events.iter().filter_map(|e| match &e.kind {
            ovr::Kind::Goal { score, scorer, .. } => Some((if home { *score } else { (score.1, score.0) }, scorer)),
            _ => None,
        });
        goals.filter(|(s, _)| s.0 == n).min_by_key(|(s, _)| s.1)?.1.as_ref().map(|p| p.number)
    }

    /// Nothing is read of this game yet, or OVR has not answered for a while: the next page has more than what happens now.
    pub(crate) fn catching_up(&self) -> bool {
        self.page.is_none() || !self.connected
    }

    fn events(&self) -> &[ovr::Event] {
        self.record.as_ref().map_or(&[][..], |r| &r.events[..])
    }

    /// An event as screens get it: with its read mark, and whether it changed since it was read.
    fn event_json(&self, e: &ovr::Event) -> Value {
        let mut v = e.json();
        let (read, changed) = self.marks.get(&e.id).copied().unwrap_or_default();
        v["read"] = read.into();
        v["changed"] = changed.into();
        v
    }

    /// Whether OVR feeds a section: the game chosen is followed there.
    pub fn on(&self) -> bool {
        self.gametime == Some(TimeAdapter::Ovr) || self.matchdata == Some(DataAdapter::Ovr)
    }

    /// Whether the line-up is wanted from OVR.
    pub fn lineup_wanted(&self) -> bool {
        self.matchdata == Some(DataAdapter::Ovr)
    }

    /// `OVR`'s body, and in the state: the connection on or off, the game chosen, whether it is polled, the link,
    /// the site's last update.
    fn link(&self) -> Value {
        json!({
            "on": self.on(), "game": self.game, "polling": self.polling(), "connected": self.connected,
            "last_update": self.page.as_ref().and_then(|p| p.updated.clone()),
        })
    }

    /// Whether a section is up to date: `ok`, `waiting` (nothing read of this game yet) or `stale` (OVR no longer
    /// answers: the last that was read stays); None for one without an adapter.
    fn state_of(&self, on: bool, read: bool) -> Option<&'static str> {
        on.then_some(match (self.connected, read) {
            (true, _) => "ok",
            (false, false) => "waiting",
            (false, true) => "stale",
        })
    }

    /// The teams shown: OVR's when it feeds a section and names them, unless set by hand since; else those set by hand
    /// (else OVR's last).
    fn team(&self, home: bool) -> Option<&ovr::Team> {
        let page = self.page.as_ref().and_then(|p| if home { p.home.as_ref() } else { p.away.as_ref() });
        let (hand, set) = if home { (self.hand.0.as_ref(), self.hand_set.0) } else { (self.hand.1.as_ref(), self.hand_set.1) };
        if self.on() && !set { page.or(hand) } else { hand.or(page) }
    }

    /// `MATCHINFO`'s body: the game time, the teams, and for each section its adapter and whether it is up to date.
    fn info(&self) -> Value {
        let team = |t: Option<&ovr::Team>| t.map_or(Value::Null, |t| json!({"name": t.name, "code": t.code}));
        let score = |(h, a): (u32, u32)| json!({"home": h, "away": a});
        let t = &self.time;
        let penalties: Vec<Value> = t
            .running_penalties()
            .map(|p| json!({"team": p.team, "side": p.side, "number": p.number, "minutes": p.minutes, "start": p.start, "end": p.end}))
            .collect();
        let record = self.record.as_ref().filter(|_| self.matchdata == Some(DataAdapter::Ovr)).map(|r| r.score);
        json!({
            "score": score(t.score), "period": self.format.label(t.period), "clock": t.clock, "left": t.left(&self.format).map(mmss),
            "running": t.running, "overtime": t.overtime(&self.format).map(mmss), "final": t.final_, "format": self.format,
            "timeouts": score(t.timeouts), "penalties": penalties,
            "home": team(self.team(true)), "away": team(self.team(false)),
            "gametime": {"adapter": self.gametime, "state": self.state_of(self.gametime == Some(TimeAdapter::Ovr), self.ovr_time.is_some())},
            "matchdata": {
                "adapter": self.matchdata, "state": self.state_of(self.matchdata == Some(DataAdapter::Ovr), self.record.is_some()),
                "score": record.map(score),
            },
            "mismatch": record.is_some_and(|r| r != t.score),
        })
    }

    pub(crate) fn info_event(&self) -> Event {
        ev("MATCHINFO", self.info())
    }

    fn shown(&self) -> Value {
        self.info()
    }

    /// Whether the game chosen is read from the site: OVR feeds a section, a game chosen, the fetcher running.
    pub fn polling(&self) -> bool {
        self.on() && self.poller && self.game.is_some()
    }

    /// `OVR` when on/off, the game, polling, the link or the last update changed.
    fn link_event(&self, before: &Value) -> Option<Event> {
        let now = self.link();
        (now != *before).then(|| ev("OVR", now))
    }

    /// Whether the day's list for `date` was read in the last [`GAMES_FOR_MS`].
    pub fn games_fresh(&self, date: &str, now: u64) -> bool {
        self.games.get(date).is_some_and(|(_, at)| now.saturating_sub(*at) < GAMES_FOR_MS)
    }

    /// The day's list read for `date`, its status as of `today` and `time` (`hh:mm`, local).
    pub fn listed(&mut self, date: &str, games: &[ovr::Listed], today: &str, time: &str, now: u64) {
        let rows = games.iter().map(|g| g.json(g.status(date, today, time))).collect();
        self.games.insert(date.to_string(), (rows, now));
        self.lists = true;
    }

    pub fn apply(&mut self, op: &MatchOp) -> Result<(Reply, Vec<Event>), u16> {
        let mut events = Vec::new();
        let reply = match op {
            MatchOp::Info => Reply::One(self.json().to_string()),
            MatchOp::Log(n) => {
                let all = self.events();
                let from = all.len().saturating_sub(n.unwrap_or(all.len()));
                Reply::List(all[from..].iter().map(|e| self.event_json(e).to_string()).collect())
            }
            MatchOp::Read(id, read) => {
                let e = self.events().iter().find(|e| e.id == *id).ok_or(404u16)?.clone();
                self.marks.insert(id.clone(), (*read, false));
                events.push(ev("MATCH", self.event_json(&e)));
                Reply::Ok
            }
            MatchOp::Games(date) => {
                if !self.lists {
                    return Err(501);
                }
                let date = date.as_ref().or(self.today.as_ref()).ok_or(404u16)?;
                let (rows, _) = self.games.get(date).ok_or(500u16)?;
                Reply::One(Value::Array(rows.clone()).to_string())
            }
            MatchOp::Roster => Reply::One(self.roster.as_ref().ok_or(404u16)?.json().to_string()),
            MatchOp::Set(s) => {
                // Always, whatever feeds the match: it holds until the adapter's next report.
                let time = s.home.is_some() || s.away.is_some() || s.period.is_some() || s.clock.is_some() || s.run.is_some();
                let names = (s.home_name.is_some() || s.home_code.is_some(), s.away_name.is_some() || s.away_code.is_some());
                // A side it says nothing of keeps its team by hand; a short form alone is for the team shown.
                let was = |home: bool, hand: &Option<ovr::Team>, set: bool| if set { self.team(home).cloned() } else { hand.clone() };
                let home = hand_team(was(true, &self.hand.0, names.0).as_ref(), s.home_name.as_deref(), s.home_code.as_deref())?;
                let away = hand_team(was(false, &self.hand.1, names.1).as_ref(), s.away_name.as_deref(), s.away_code.as_deref())?;
                let before = self.shown();
                self.hand = (home, away);
                self.hand_set = (self.hand_set.0 || names.0, self.hand_set.1 || names.1);
                self.time_set |= time;
                let gone = self.gone();
                let t = &mut self.time;
                t.score = (s.home.unwrap_or(t.score.0), s.away.unwrap_or(t.score.1));
                t.period = s.period.unwrap_or(t.period);
                if s.clock.is_some() {
                    t.clock = s.clock.clone();
                } else if s.period.is_some() && t.running.is_some() {
                    // a new period by hand begins from its start, and its clock waits to be started
                    // (and before the game there is none)
                    (t.clock, t.running) = if t.period > 0 { (Some(mmss(self.format.before(t.period))), Some(false)) } else { (None, None) };
                }
                // The game goes on after all.
                t.final_ &= s.period.is_none() && s.clock.is_none() && s.run != Some(true);
                if let Some(run) = s.run {
                    t.running = Some(run);
                    if run {
                        t.period = t.period.max(1);
                        // no clock yet, or not one of this period, or one that has gone to its end: from its start
                        let from = self.format.before(t.period);
                        let over = |c: &str| s.clock.is_none() && t.end(&self.format).is_some_and(|end| secs(c) >= end);
                        if t.clock.as_deref().is_none_or(|c| secs(c) < from || over(c)) {
                            t.clock = Some(mmss(from));
                        }
                    }
                }
                if s.period.is_some() || s.clock.is_some() || s.run.is_some() {
                    // the same second as before: what had gone of it has gone
                    let clock = self.time.clock.as_deref().map_or(0, secs) as u64;
                    let same = s.period.is_none() && s.clock.is_none() && gone / 1000 == clock;
                    self.ran = (self.now, if same { gone } else { clock * 1000 });
                    self.from = self.time.clock.clone().filter(|_| self.time.running == Some(true));
                }
                if self.shown() != before {
                    events.push(self.info_event());
                }
                Reply::Ok
            }
            MatchOp::Game(g) => {
                if *g != self.game {
                    events = self.switch(g.clone());
                }
                Reply::Ok
            }
            MatchOp::Formats => Reply::One(json!({"format": self.format, "formats": self.all_formats()}).to_string()),
            MatchOp::UseFormat(name) => {
                let f = Format::built_in().into_iter().chain(self.formats.iter().cloned()).find(|f| f.is(name)).ok_or(404u16)?;
                events = self.play_as(f);
                Reply::Ok
            }
            MatchOp::SaveFormat(f) => {
                if !f.good() || Format::built_in().iter().any(|b| b.is(&f.name)) {
                    return Err(403);
                }
                match self.formats.iter().position(|o| o.is(&f.name)) {
                    Some(i) => self.formats[i] = f.clone(),
                    None if self.formats.len() >= 30 => return Err(403),
                    None => self.formats.push(f.clone()),
                }
                events = vec![ev("MATCHFORMATS", json!({"formats": self.all_formats()}))];
                events.extend(self.play_as(f.clone()));
                Reply::Ok
            }
            MatchOp::RemoveFormat(name) => {
                if Format::built_in().iter().any(|b| b.is(name)) {
                    return Err(403);
                }
                // A game that is played so goes on so.
                let at = self.formats.iter().position(|f| f.is(name)).ok_or(404u16)?;
                self.formats.remove(at);
                events = vec![ev("MATCHFORMATS", json!({"formats": self.all_formats()}))];
                Reply::Ok
            }
            MatchOp::GameTime(a) => {
                events = self.feed((*a, self.matchdata))?;
                Reply::Ok
            }
            MatchOp::MatchData(a) => {
                events = self.feed((self.gametime, *a))?;
                Reply::Ok
            }
        };
        Ok((reply, events))
    }

    /// Switch the adapters. A section keeps what it has until its new adapter gives something: OVR takes over at once
    /// when it is connected, else at the next page read. The game time without an adapter goes on by hand from what it
    /// was; match data without one is kept for when it is on again, its own score not shown. OVR feeding nothing stops
    /// the polling (a page still on its way is dropped); the game chosen stays.
    pub fn feed(&mut self, (time, data): Adapters) -> Result<Vec<Event>, u16> {
        // Nothing would read the site: say so rather than look on.
        let asked = time == Some(TimeAdapter::Ovr) && self.gametime != time || data == Some(DataAdapter::Ovr) && self.matchdata != data;
        if asked && !self.poller {
            return Err(501);
        }
        let (link, before) = (self.link(), self.shown());
        let (new_time, new_data) = (self.gametime != time, self.matchdata != data);
        (self.gametime, self.matchdata) = (time, data);
        if !self.on() {
            self.connected = false;
            self.fails = 0;
        }
        Ok(self.take_ovr(&link, &before, new_time, new_data))
    }

    /// What OVR's last page has, into the sections named that OVR feeds, and the events for all that changed.
    fn take_ovr(&mut self, link: &Value, before: &Value, time: bool, data: bool) -> Vec<Event> {
        let mut out = Vec::new();
        out.extend(self.link_event(link));
        if self.connected {
            if let Some(t) = self.ovr_time.as_ref().filter(|_| time && self.gametime == Some(TimeAdapter::Ovr)) {
                self.time = t.clone();
                self.from = None;
                self.time_set = false;
            }
            if data && self.matchdata == Some(DataAdapter::Ovr) {
                out.extend(self.take_record());
            }
        }
        if self.shown() != *before {
            out.push(self.info_event());
        }
        out
    }

    /// Follow another game (or none): everything of the old one goes (its events, line-up, teams, score, period,
    /// clock, penalties, the teams set by hand) and the new one starts from nothing, with its own read marks if
    /// it was followed before. The game time stays when it is not OVR's: the wrong game followed, and changed for
    /// the right one, does not touch the scoreboard. The screens get `MATCHGAME` with the whole match state, to replace what they
    /// have, then `OVR` and `MATCHINFO` as they changed.
    fn switch(&mut self, g: Option<String>) -> Vec<Event> {
        let link = self.link();
        let before = self.shown();
        let marks = std::mem::take(&mut self.marks);
        if let Some(old) = self.game.take()
            && !marks.is_empty()
        {
            self.kept.insert(old, marks);
        }
        self.marks = g.as_ref().and_then(|g| self.kept.remove(g)).unwrap_or_default();
        self.game = g;
        self.switches += 1;
        self.connected = false;
        self.fails = 0;
        self.page = None;
        self.roster = None;
        self.record = None;
        self.ovr_time = None;
        self.time = match self.gametime {
            Some(TimeAdapter::Ovr) => GameTime::default(),
            // and a clock by hand that goes, goes on (#457)
            None => GameTime {
                score: self.time.score,
                period: self.time.period,
                clock: self.time.clock.take(),
                running: self.time.running,
                ..GameTime::default()
            },
        };
        self.from = self.from.take().filter(|_| self.gametime.is_none());
        self.time_set &= self.gametime.is_none();
        self.hand = (None, None);
        self.hand_set = (false, false);
        let mut events = vec![ev("MATCHGAME", self.json())];
        events.extend(self.link_event(&link));
        if self.shown() != before {
            events.push(self.info_event());
        }
        events
    }

    /// A page read for `game`. The first page after being down says `OVR` connected; then each change is a
    /// `MATCH` event (a removed one has `"removed":true` and no details), and score, period or clock changes a
    /// `MATCHINFO`. A page for a game no longer followed is dropped.
    pub fn page(&mut self, game: &str, page: Page) -> Vec<Event> {
        if self.game.as_deref() != Some(game) || !self.on() {
            return Vec::new();
        }
        self.fails = 0;
        let (link, before) = (self.link(), self.shown());
        self.connected = true;
        self.ovr_time = Some(GameTime::from_ovr(&page, self.ovr_time.as_ref(), &self.format));
        self.page = Some(page);
        self.hand_set = (false, false);
        self.take_ovr(&link, &before, true, true)
    }

    /// The last page's events, stats and score into the match data; gives a `MATCH` event for each change.
    fn take_record(&mut self) -> Vec<Event> {
        let Some(page) = &self.page else { return Vec::new() };
        let mut out = Vec::new();
        let first = self.record.is_none();
        let changes = ovr::diff(self.events(), &page.events);
        // The first page of a game followed again: its kept marks stay on the events that are still there.
        if first {
            self.marks.retain(|id, _| page.events.iter().any(|e| e.id == *id));
        }
        let score = self.ovr_time.as_ref().map_or((0, 0), |t| t.score);
        self.record = Some(Record { events: page.events.clone(), score, stats: page.stats.clone() });
        for c in changes {
            out.push(match c {
                Change::New(e) => {
                    if !first {
                        self.marks.remove(&e.id);
                    }
                    ev("MATCH", self.event_json(&e))
                }
                Change::Corrected(e) => {
                    // A read event that changes stays read, and says it changed.
                    if let Some(m) = self.marks.get_mut(&e.id).filter(|m| m.0) {
                        m.1 = true;
                    }
                    ev("MATCH", self.event_json(&e))
                }
                Change::Removed(e) => {
                    let (read, _) = self.marks.remove(&e.id).unwrap_or_default();
                    ev(
                        "MATCH",
                        json!({"id": e.id, "type": e.kind.name(), "period": e.period, "clock": e.clock, "team": e.team, "removed": true, "read": read, "changed": false}),
                    )
                }
            });
        }
        out
    }

    pub fn roster(&mut self, game: &str, roster: Roster) {
        if self.game.as_deref() == Some(game) {
            self.roster = Some(roster);
        }
    }

    /// OVR follows a game that has begun and is not over.
    pub fn under_way(&self) -> bool {
        self.connected && self.ovr_time.as_ref().is_some_and(|t| t.period > 0 && !t.final_)
    }

    /// When the game followed begins, as OVR has it: `2026-12-20 10:05`.
    pub fn starts(&self) -> Option<&str> {
        self.page.as_ref()?.start.as_deref()
    }

    /// While the clock by hand goes: when it was started, on the hub's clock, and what it said then, ms (#459).
    pub fn going(&self) -> Option<(u64, u64)> {
        (self.time.running == Some(true)).then_some(self.ran)
    }

    /// The server is back, and the clock by hand, which said `said` ms when it was started, has gone for `away` ms: it goes on from there. When the period
    /// would be over by then, or an overtime of unknown length has gone for an hour, it stands. Gives whether it goes on.
    pub fn go_on(&mut self, said: u64, away: u64) -> bool {
        let gone = said + away;
        self.from = Some(mmss((said / 1000) as u32));
        let is = (gone / 1000) as u32;
        let end = self.time.end(&self.format);
        let on = is < end.unwrap_or(self.format.before(self.time.period) + 3600);
        if let Some(clock) = if on { Some(is) } else { end } {
            self.time.clock = Some(mmss(clock));
        }
        self.time.running = Some(on);
        self.ran = (self.now, if on { gone } else { self.time.clock.as_deref().map_or(0, secs) as u64 * 1000 });
        on
    }

    /// Where the clock by hand is, ms.
    fn gone(&self) -> u64 {
        let clock = self.time.clock.as_deref().map_or(0, secs) as u64 * 1000;
        match self.time.running {
            Some(true) => self.ran.1 + self.now.saturating_sub(self.ran.0),
            // set by something else since it stopped
            _ if self.ran.1 / 1000 != clock / 1000 => clock,
            _ => self.ran.1,
        }
    }

    /// The clock by hand goes on (#414), to the period's end, and one that is past it, as when the periods were made shorter,
    /// is brought back to it (#458). In an overtime of unknown length it goes until it is stopped.
    pub fn run(&mut self, now: u64) -> Ran {
        self.now = now;
        if self.time.running != Some(true) {
            return Ran::No;
        }
        let was = self.time.clock.as_deref().map_or(0, secs);
        let is = (self.gone() / 1000) as u32;
        if let Some(end) = self.time.end(&self.format).filter(|end| is >= *end) {
            self.time.clock = Some(mmss(end));
            self.time.running = Some(false);
            self.ran = (now, end as u64 * 1000);
            return Ran::Over(self.info_event());
        }
        if is == was {
            return Ran::No;
        }
        self.time.clock = Some(mmss(is));
        Ran::On
    }

    /// A fetch failed; after [`FAILS`] in a row, `OVR` says not connected and the sections it feeds are `stale`: they
    /// keep what was read last (or is set by hand meanwhile) until OVR answers again.
    pub fn failed(&mut self, game: &str) -> Vec<Event> {
        if self.game.as_deref() != Some(game) || !self.on() {
            return Vec::new();
        }
        self.fails += 1;
        if self.fails >= FAILS && self.connected {
            let (link, before) = (self.link(), self.shown());
            self.connected = false;
            return self.take_ovr(&link, &before, false, false);
        }
        Vec::new()
    }

    /// For the state: `match` next to `channels`.
    pub fn state(&self, into: &mut Map<String, Value>) {
        into.insert("match".into(), self.json());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::MatchSet;

    /// Both sections from OVR, and the fetcher running.
    fn from_ovr() -> Game {
        Game { gametime: Some(TimeAdapter::Ovr), matchdata: Some(DataAdapter::Ovr), poller: true, ..Game::default() }
    }

    /// Requirements: RP-174.
    #[test]
    fn who_scored_is_told_from_the_score_after_the_goal() {
        let goal = |home: u32, away: u32, n: Option<u32>| {
            let scorer = n.map(|number| ovr::Player { number, first: "A".into(), last: "B".into() });
            let kind = ovr::Kind::Goal { score: (home, away), situation: "EQ".into(), scorer, assists: vec![] };
            ovr::Event { id: format!("{home}-{away}"), period: 1, clock: "01:00".into(), team: "T".into(), kind }
        };
        let mut g = Game { page: None, ..Game::default() };
        assert_eq!(g.scorer(true, 1), None);
        let events = vec![goal(0, 1, Some(9)), goal(1, 1, Some(17)), goal(1, 2, Some(4)), goal(2, 2, None)];
        g.page = Some(Page { events, ..Page::default() });
        let all = |home: bool| (1..=3).map(|n| g.scorer(home, n)).collect::<Vec<_>>();
        assert_eq!(all(true), [Some(17), None, None], "the second is not told yet, and there is no third");
        assert_eq!(all(false), [Some(9), Some(4), None]);
    }

    fn live(n: u32) -> Page {
        ovr::parse_events(if n == 1 { include_str!("../tests/ovr/events-live-1.html") } else { include_str!("../tests/ovr/events-live-2.html") })
            .unwrap()
    }

    fn names(ev: &[Event]) -> Vec<&'static str> {
        ev.iter().map(|e| e.name).collect()
    }

    /// Requirements: RP-45.
    #[test]
    fn the_clock_runs_over_the_whole_game() {
        // The site's clock within the 2nd period, and one already over the whole game.
        let f = Format::default();
        assert_eq!(f.total_clock(2, "07:00"), "27:00");
        assert_eq!(f.total_clock(2, "27:00"), "27:00");
        assert_eq!(f.total_clock(1, "09:30"), "09:30");
        assert_eq!(f.total_clock(4, "02:10"), "62:10");
        assert_eq!((f.label(0), f.label(3), f.label(4), f.label(5)), (json!(0), json!(3), json!("OT"), json!("OT")));
    }

    /// Requirements: RP-86.
    #[test]
    fn teams_by_hand_are_cleaned_shown_until_ovr_names_them_and_go_with_another_game() {
        let set = |g: &mut Game, s: MatchSet| g.apply(&MatchOp::Set(s)).map(|(_, e)| e);
        let mut g = from_ovr();
        let ev = set(
            &mut g,
            MatchSet {
                home_name: Some("  Testby HC ".into()),
                away_name: Some("Norrby IK".into()),
                away_code: Some("nor k".into()),
                ..MatchSet::default()
            },
        )
        .unwrap();
        assert_eq!(ev[0].name, "MATCHINFO");
        assert_eq!(
            (ev[0].body["home"].clone(), ev[0].body["away"].clone()),
            (json!({"name": "Testby HC", "code": "TES"}), json!({"name": "Norrby IK", "code": "NORK"}))
        );
        // A short form alone changes the team set before; a new name alone gets a new short form.
        set(&mut g, MatchSet { home_code: Some("tby".into()), ..MatchSet::default() }).unwrap();
        assert_eq!(g.json()["home"], json!({"name": "Testby HC", "code": "TBY"}));
        set(&mut g, MatchSet { away_name: Some("Hammarby Ö".into()), ..MatchSet::default() }).unwrap();
        assert_eq!(g.json()["away"], json!({"name": "Hammarby Ö", "code": "HAM"}));
        // Nothing changed: no event. An empty name takes the team off; a short form for no team is refused.
        assert!(set(&mut g, MatchSet { home_code: Some("TBY".into()), ..MatchSet::default() }).unwrap().is_empty());
        set(&mut g, MatchSet { away_name: Some("".into()), ..MatchSet::default() }).unwrap();
        assert_eq!(g.json()["away"], Value::Null);
        assert_eq!(set(&mut g, MatchSet { away_code: Some("X".into()), ..MatchSet::default() }).unwrap_err(), 403);
        let long = "x".repeat(50);
        set(&mut g, MatchSet { away_name: Some(long), ..MatchSet::default() }).unwrap();
        assert_eq!(g.json()["away"]["name"].as_str().unwrap().len(), 40);
        // OVR's page names the teams: they are shown, and a name set by hand holds until its next page.
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        assert_eq!((g.json()["home"].clone(), g.hand.0.clone()), (Value::Null, None), "another game drops the names by hand");
        set(&mut g, MatchSet { home_name: Some("Hemby".into()), ..MatchSet::default() }).unwrap();
        assert_eq!(g.json()["home"]["name"], json!("Hemby"));
        g.page("1", ovr::parse_events(include_str!("../tests/ovr/events-live-1.html")).unwrap());
        assert_eq!(g.json()["home"], json!({"name": "Testby HC", "code": "TBY"}));
        // A short form alone is for the team shown; the other side stays OVR's.
        set(&mut g, MatchSet { home_code: Some("TES".into()), ..MatchSet::default() }).unwrap();
        assert_eq!((g.json()["home"].clone(), g.json()["away"]["code"].clone()), (json!({"name": "Testby HC", "code": "TES"}), json!("PRV")));
        set(&mut g, MatchSet { home_name: Some("X".into()), ..MatchSet::default() }).unwrap();
        assert_eq!(g.json()["home"]["name"], json!("X"));
        assert_eq!(names(&g.page("1", live(1))), ["MATCHINFO"]);
        assert_eq!(g.json()["home"]["code"], json!("TBY"));
    }

    /// Requirements: RP-47.
    #[test]
    fn read_marks_follow_corrections() {
        let page = |assists: usize| {
            let mut p = ovr::parse_events(include_str!("../tests/ovr/events-live-1.html")).unwrap();
            let ovr::Kind::Goal { assists: a, .. } = &mut p.events[4].kind else { panic!() };
            a.extend((0..assists).map(|n| ovr::Player { number: n as u32, first: "A".into(), last: "B".into() }));
            p
        };
        let mut g = from_ovr();
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        g.page("1", page(0));
        let id = "0724-goal-PRV".to_string();
        let (_, ev) = g.apply(&MatchOp::Read(id.clone(), true)).unwrap();
        assert_eq!((ev[0].body["read"].clone(), ev[0].body["changed"].clone()), (json!(true), json!(false)));
        let ev = g.page("1", page(1));
        let m = ev.iter().find(|e| e.name == "MATCH").unwrap();
        assert_eq!((m.body["id"].as_str(), m.body["read"].clone(), m.body["changed"].clone()), (Some(id.as_str()), json!(true), json!(true)));
        // Unread, then corrected again: no changed.
        g.apply(&MatchOp::Read(id.clone(), false)).unwrap();
        let ev = g.page("1", page(2));
        assert_eq!(ev.iter().find(|e| e.name == "MATCH").unwrap().body["changed"], json!(false));
        assert_eq!(g.apply(&MatchOp::Read("nope".into(), true)).err(), Some(404));
        assert_eq!(g.apply(&MatchOp::Games(None)).err(), Some(501));
    }

    /// Requirements: RP-48.
    #[test]
    fn another_game_starts_from_nothing_with_its_own_marks() {
        let live = || ovr::parse_events(include_str!("../tests/ovr/events-live-1.html")).unwrap();
        let goal = "0724-goal-PRV".to_string();
        let mut g = from_ovr();
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        g.page("1", live());
        g.apply(&MatchOp::Read(goal.clone(), true)).unwrap();
        assert_eq!(g.time.score, (0, 1));

        // Another game, nothing on it yet: the old game's events, teams, score and clock go.
        let (_, ev) = g.apply(&MatchOp::Game(Some("2".into()))).unwrap();
        assert_eq!(ev.iter().map(|e| e.name).collect::<Vec<_>>(), ["MATCHGAME", "OVR", "MATCHINFO"]);
        let st = &ev[0].body;
        assert_eq!((st["game"].clone(), st["events"].clone(), st["home"].clone()), (json!("2"), json!([]), Value::Null));
        assert_eq!((st["score"].clone(), st["clock"].clone(), st["period"].clone()), (json!({"home": 0, "away": 0}), Value::Null, json!(0)));
        let mut empty = live();
        empty.events.clear();
        empty.score = None;
        g.page("2", empty);
        assert!(g.json()["events"].as_array().unwrap().is_empty());
        assert_eq!(g.apply(&MatchOp::Read(goal.clone(), true)).err(), Some(404));

        // Back to the first game: its own read mark comes back with its events.
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        g.page("1", live());
        let events = g.json()["events"].as_array().unwrap().clone();
        assert_eq!(events.iter().filter(|e| e["read"] == json!(true)).map(|e| e["id"].clone()).collect::<Vec<_>>(), [json!(goal)]);

        // A game never followed has none of them, though its events have the same ids.
        g.apply(&MatchOp::Game(Some("3".into()))).unwrap();
        g.page("3", live());
        assert!(g.json()["events"].as_array().unwrap().iter().all(|e| e["read"] == json!(false)));

        // OFF: nothing of any game.
        let (_, ev) = g.apply(&MatchOp::Game(None)).unwrap();
        assert_eq!((ev[0].name, ev[0].body["game"].clone(), ev[0].body["events"].clone()), ("MATCHGAME", Value::Null, json!([])));
        assert_eq!((g.time.score, g.time.period, g.time.clock.clone(), g.roster.is_none()), ((0, 0), 0, None, true));
        // The same game again changes nothing.
        assert!(g.apply(&MatchOp::Game(None)).unwrap().1.is_empty());
    }

    /// Requirements: RP-80.
    #[test]
    fn the_ovr_connection_is_on_while_ovr_feeds_a_section_and_keeps_the_game() {
        let time = |a| MatchOp::GameTime(a);
        let data = |a| MatchOp::MatchData(a);
        let mut g = Game::default();
        // Nothing reads the site: OVR is refused, off is fine.
        assert_eq!(g.apply(&time(Some(TimeAdapter::Ovr))).err(), Some(501));
        assert_eq!(g.apply(&data(Some(DataAdapter::Ovr))).err(), Some(501));
        assert!(g.apply(&data(None)).unwrap().1.is_empty(), "already off");
        g.poller = true;
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        // Off: the game is chosen but not polled, and a page is dropped.
        assert!(!g.polling());
        assert!(g.page("1", live(1)).is_empty());
        let (_, ev) = g.apply(&data(Some(DataAdapter::Ovr))).unwrap();
        assert_eq!((ev[0].name, ev[0].body["on"].clone(), ev[0].body["polling"].clone()), ("OVR", json!(true), json!(true)));
        assert_eq!(names(&g.apply(&time(Some(TimeAdapter::Ovr))).unwrap().1), ["MATCHINFO"], "on already");
        g.page("1", live(1));
        assert!(g.connected);
        // One of the two off: still read for the other. Both off: not connected, the game and what was read of it kept.
        assert_eq!(names(&g.apply(&data(None)).unwrap().1), ["MATCHINFO"]);
        assert!(g.on() && g.connected);
        let (_, ev) = g.apply(&time(None)).unwrap();
        assert_eq!(names(&ev), ["OVR", "MATCHINFO"]);
        assert_eq!(
            ev[0].body,
            json!({"on": false, "game": "1", "polling": false, "connected": false, "last_update": "2026-12-20 10:20:00"})
                .as_object()
                .unwrap()
                .clone()
        );
        assert_eq!((g.game.as_deref(), g.time.score), (Some("1"), (0, 1)));
        assert!(g.failed("1").is_empty() && g.page("1", live(1)).is_empty(), "nothing read while off");
        // On again: the same page only says connected, nothing new.
        g.feed(OVR).unwrap();
        assert_eq!(names(&g.page("1", live(1))), ["OVR", "MATCHINFO"], "up to date again");
        // MATCH GAME OFF: no game, the connection stays on, nothing polled.
        g.apply(&MatchOp::Game(None)).unwrap();
        assert_eq!((g.on(), g.polling(), g.json()["on"].clone()), (true, false, json!(true)));
    }

    /// Requirements: RP-151.
    #[test]
    fn a_game_is_played_as_its_format_says() {
        let [_, f14, youth] = Format::built_in();
        assert_eq!((f14.label(2), f14.label(3)), (json!(2), json!("OT")));
        assert_eq!((youth.total_clock(2, "05:00"), f14.total_clock(3, "01:10")), ("20:00".into(), "41:10".into()));
        let t = |period, clock: &str| GameTime { period, clock: Some(clock.into()), ..GameTime::default() };
        assert_eq!(t(2, "20:00").left(&youth), Some(600));
        assert_eq!(t(3, "41:10").left(&f14), None, "an overtime nobody has said the length of");
        assert_eq!(t(3, "41:10").left(&Format { overtime: Overtime::Length(300), ..f14.clone() }), Some(230));
        // OVR's overtime comes after the format's last period, and is read again when the format is chosen later.
        let mut g = from_ovr();
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        g.page("1", Page { period: Some(ovr::OVERTIME), clock: Some("01:10".into()), score: Some((1, 1)), ..Page::default() });
        assert_eq!((g.info()["period"].clone(), g.info()["clock"].clone()), (json!("OT"), json!("61:10")));
        g.apply(&MatchOp::UseFormat("f14".into())).unwrap();
        assert_eq!((g.time.period, g.info()["period"].clone(), g.info()["clock"].clone()), (3, json!("OT"), json!("41:10")));
        // By hand since: what was set stays.
        g.apply(&MatchOp::Set(MatchSet { period: Some(2), clock: Some("30:00".into()), ..MatchSet::default() })).unwrap();
        g.apply(&MatchOp::UseFormat("Seniors".into())).unwrap();
        assert_eq!((g.time.period, g.time.clock.as_deref()), (2, Some("30:00")));
        assert!(serde_json::from_value::<Format>(json!({"name": "x", "periods": 9, "length": "20:00", "intermission": "15:00"})).is_err());
    }

    /// The model is shaped by what a score table sends, a period counted down; OVR and a total clock fill the same.
    /// Requirements: RP-114.
    #[test]
    fn the_time_left_in_the_period_comes_from_the_total_clock() {
        let left = |period, clock: Option<&str>, overtime| {
            GameTime { period, clock: clock.map(String::from), overtime, ..GameTime::default() }.left(&Format::default()).map(mmss)
        };
        assert_eq!(left(1, Some("00:00"), None).as_deref(), Some("20:00"));
        assert_eq!(left(2, Some("27:00"), None).as_deref(), Some("13:00"));
        assert_eq!(left(2, Some("40:00"), None).as_deref(), Some("00:00"), "the period's end");
        assert_eq!(left(4, Some("61:10"), Some(300)).as_deref(), Some("03:50"));
        assert_eq!(left(4, Some("61:10"), None), None, "an overtime of unknown length");
        assert_eq!((left(0, None, None), left(0, Some("00:00"), None), left(1, None, None)), (None, None, None));
        assert_eq!((left(2, Some("05:00"), None), left(1, Some("27:00"), None)), (None, None), "a clock from another period");
    }

    fn hand(run: Option<bool>, period: Option<u32>, clock: Option<&str>) -> MatchOp {
        MatchOp::Set(MatchSet { run, period, clock: clock.map(String::from), ..MatchSet::default() })
    }

    /// Time passes for a clock by hand, as the hub has it: in steps of 50 ms.
    fn pass(g: &mut Game, ms: u64) -> bool {
        let (from, mut over) = (g.now, false);
        for at in (from..=from + ms).step_by(50) {
            over |= matches!(g.run(at), Ran::Over(_));
        }
        over
    }

    /// #469. Requirements: RP-183.
    #[test]
    fn a_stop_of_the_clock_by_hand_loses_no_part_of_a_second() {
        let mut g = Game::default();
        g.apply(&hand(None, Some(1), Some("00:00"))).unwrap();
        for _ in 0..20 {
            g.apply(&hand(Some(true), None, None)).unwrap();
            pass(&mut g, 1800);
            g.apply(&hand(Some(false), None, None)).unwrap();
            pass(&mut g, 700);
        }
        assert_eq!(g.time.clock.as_deref(), Some("00:36"));
        // started again and again while it goes: it goes on as if nobody had
        for _ in 0..8 {
            g.apply(&hand(Some(true), None, None)).unwrap();
            pass(&mut g, 900);
        }
        assert_eq!(g.time.clock.as_deref(), Some("00:43"));
        // set by hand, it is at the start of that second
        g.apply(&hand(None, None, Some("05:00"))).unwrap();
        pass(&mut g, 950);
        assert_eq!(g.time.clock.as_deref(), Some("05:00"));
    }

    /// #457. Requirements: RP-183.
    #[test]
    fn the_clock_by_hand_goes_on_when_a_game_is_chosen_or_taken_away() {
        let mut g = Game { poller: true, matchdata: Some(DataAdapter::Ovr), ..Game::default() };
        g.apply(&hand(Some(true), Some(1), Some("19:50"))).unwrap();
        pass(&mut g, 1500);
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        pass(&mut g, 1500);
        assert_eq!((g.time.clock.as_deref(), g.time.running), (Some("19:53"), Some(true)));
        g.apply(&MatchOp::Game(None)).unwrap();
        assert!(pass(&mut g, 8000), "the period ends");
        assert_eq!((g.time.clock.as_deref(), g.time.running), (Some("20:00"), Some(false)));
    }

    /// #458. Requirements: RP-183.
    #[test]
    fn a_clock_by_hand_past_the_periods_end_stands_at_it_and_the_period_is_over() {
        let short = Format { name: "Short".into(), length: 900, ..Format::default() };
        let mut g = Game::default();
        g.apply(&hand(Some(true), Some(1), Some("18:00"))).unwrap();
        pass(&mut g, 2000);
        g.apply(&MatchOp::SaveFormat(short)).unwrap();
        assert!(pass(&mut g, 100));
        assert_eq!((g.time.clock.as_deref(), g.time.running, g.time.left(&g.format)), (Some("15:00"), Some(false), Some(0)));
        g.apply(&MatchOp::UseFormat(Format::default().name)).unwrap();
        g.apply(&hand(Some(true), Some(1), Some("20:01"))).unwrap();
        assert!(pass(&mut g, 100));
        assert_eq!(g.time.clock.as_deref(), Some("20:00"));
        // started once more, the period begins from its start
        g.apply(&hand(Some(true), None, None)).unwrap();
        assert!(!pass(&mut g, 1050));
        assert_eq!(g.time.clock.as_deref(), Some("00:01"));
    }

    /// Requirements: RP-114, RP-115.
    #[test]
    fn each_section_has_what_its_own_adapter_gives() {
        let mut g = Game { poller: true, matchdata: Some(DataAdapter::Ovr), ..Game::default() };
        g.apply(&MatchOp::Set(MatchSet { home: Some(3), period: Some(1), ..MatchSet::default() })).unwrap();
        // The right game chosen while the score is kept by hand: the score stays.
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        assert_eq!(g.time.score, (3, 0));
        let ev = g.page("1", live(1));
        assert_eq!(ev.iter().filter(|e| e.name == "MATCH").count(), 6);
        let m = g.json();
        assert_eq!((m["score"].clone(), m["clock"].clone()), (json!({"home": 3, "away": 0}), Value::Null), "OVR does not touch it");
        assert_eq!(m["matchdata"], json!({"adapter": "ovr", "state": "ok", "score": {"home": 0, "away": 1}}));
        assert_eq!((m["gametime"].clone(), m["mismatch"].clone()), (json!({"adapter": null, "state": null}), json!(true)));
        assert_eq!(m["home"]["code"], json!("TBY"), "the game's teams show next to the score by hand");
        // The same score on both sides: no mismatch.
        g.apply(&MatchOp::Set(MatchSet { home: Some(0), away: Some(1), ..MatchSet::default() })).unwrap();
        assert_eq!(g.json()["mismatch"], json!(false));
        // No match data any more: nothing is read, and there is no other score.
        g.apply(&MatchOp::Set(MatchSet { home: Some(4), ..MatchSet::default() })).unwrap();
        g.feed((None, None)).unwrap();
        assert!(!g.on() && !g.polling() && g.page("1", live(2)).is_empty());
        assert_eq!(
            (g.json()["matchdata"].clone(), g.json()["mismatch"].clone()),
            (json!({"adapter": null, "state": null, "score": null}), json!(false))
        );

        // The other way round: OVR's score and clock, and none of its events or names.
        let mut g = Game { poller: true, gametime: Some(TimeAdapter::Ovr), ..Game::default() };
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        assert_eq!(names(&g.page("1", live(1))), ["OVR", "MATCHINFO"]);
        let m = g.json();
        assert_eq!((m["score"]["away"].clone(), m["clock"].clone(), m["left"].clone()), (json!(1), json!("09:30"), json!("10:30")));
        assert_eq!(m["timeouts"], json!({"home": 1, "away": 0}));
        assert_eq!((m["events"].clone(), m["matchdata"]["score"].clone(), m["mismatch"].clone()), (json!([]), Value::Null, json!(false)));
        assert!(!g.lineup_wanted());
        // Its match data switched on: the page read last is there at once.
        let ev = g.feed((g.gametime, Some(DataAdapter::Ovr))).unwrap();
        assert_eq!((ev.len(), ev[0].name, ev[6].name), (7, "MATCH", "MATCHINFO"));
    }

    /// Requirements: RP-43, RP-115.
    #[test]
    fn a_change_by_hand_holds_until_the_adapters_next_report() {
        let set = |g: &mut Game, away| g.apply(&MatchOp::Set(MatchSet { away: Some(away), ..MatchSet::default() })).unwrap().1;
        let mut g = from_ovr();
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        g.page("1", live(1));
        assert_eq!(names(&set(&mut g, 5)), ["MATCHINFO"]);
        assert_eq!((g.time.score, g.time_set, g.json()["mismatch"].clone()), ((0, 5), true, json!(true)));
        // Neither a failed read nor switching the match data is a report of the game time.
        g.failed("1");
        g.feed((g.gametime, None)).unwrap();
        g.feed(OVR).unwrap();
        assert_eq!(g.time.score, (0, 5));
        // The report is OVR's next page, also when it is the same as the last.
        assert_eq!(names(&g.page("1", live(1))), ["MATCHINFO"]);
        assert_eq!((g.time.score, g.time_set), ((0, 1), false));
    }

    /// Requirements: RP-115.
    #[test]
    fn a_failed_adapter_leaves_its_last_state_stale_and_the_operator_goes_on_by_hand() {
        let set = |g: &mut Game, away| g.apply(&MatchOp::Set(MatchSet { away: Some(away), ..MatchSet::default() })).unwrap();
        let state = |g: &Game| (g.json()["gametime"]["state"].clone(), g.json()["matchdata"]["state"].clone());
        let mut g = from_ovr();
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        assert_eq!(state(&g), (json!("waiting"), json!("waiting")));
        g.page("1", live(1));
        assert_eq!(state(&g), (json!("ok"), json!("ok")));
        g.failed("1");
        assert!(g.failed("1").is_empty());
        assert_eq!(names(&g.failed("1")), ["OVR", "MATCHINFO"]);
        assert_eq!((state(&g), g.time.score), ((json!("stale"), json!("stale")), (0, 1)));
        // By hand from what was there, right away.
        set(&mut g, 2);
        assert_eq!((g.time.score, g.time.clock.as_deref()), ((0, 2), Some("09:30")));
        // For good, whatever OVR says later: no adapter for the game time. The match data stays OVR's.
        assert_eq!(names(&g.feed((None, g.matchdata)).unwrap()), ["MATCHINFO"]);
        g.page("1", live(1));
        assert_eq!((state(&g), g.time.score, g.json()["mismatch"].clone()), ((Value::Null, json!("ok")), (0, 2), json!(true)));
        // Back to OVR while it is connected: its score at once, not at the next page.
        let ev = g.feed((Some(TimeAdapter::Ovr), g.matchdata)).unwrap();
        assert_eq!((names(&ev), g.time.score), (vec!["MATCHINFO"], (0, 1)));
    }

    /// Requirements: RP-114.
    #[test]
    fn a_game_said_to_be_over_goes_on_by_hand() {
        let mut g = from_ovr();
        g.apply(&MatchOp::Game(Some("1".into()))).unwrap();
        g.page("1", ovr::parse_events(include_str!("../tests/ovr/events-final.html")).unwrap());
        g.apply(&MatchOp::Set(MatchSet { home: Some(4), ..MatchSet::default() })).unwrap();
        assert!(g.time.final_, "a score put right after the game");
        g.apply(&MatchOp::Set(MatchSet { period: Some(3), ..MatchSet::default() })).unwrap();
        assert!(!g.time.final_);
    }
}
