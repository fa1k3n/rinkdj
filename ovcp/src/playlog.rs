//! The play log (#232): every song the arena heard in a live session, for the club's reports to STIM, SAMI and IFPI, in a
//! file that shows when it was changed afterwards.
//!
//! - Every play is logged and every play is exported, background music too: nothing chooses which ones are told.
//! - One entry a line in DATA/ovcp-play-log.txt: the SHA-256 of the entry's JSON, a space, the JSON. Every entry has its number
//!   (`n`) and the hash of the one before it (`prev`), so an entry that is changed, taken out or moved breaks the chain where
//!   it was. `sha256sum` is enough to check it without OV DJ.
//! - Entries are only added. A play has two: `play` when it starts and `end` when it is silent again, so a power cut leaves
//!   a play without an end, not no play.
//! - A file written again whole from its start has a chain that holds. Its last hash is another one then: every export has
//!   the last hash, and `PLAYLOG VERIFY hash` says whether an earlier one is still there.
//! - A private session writes no plays. That the log was switched off, and on again, is written.
//! - Not logged: what is only in the headphones, and the microphone.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub use crate::words::{Form, PlayLogOp, Wanted};

use crate::core::{Audio, Core, Fx, Run};
use crate::hub::Done;
use crate::line::{Addr, PFL};

pub const LOG_FILE: &str = "ovcp-play-log.txt";
/// The number and hash of the last entry that is safely on the disk: entries missing at the end are seen by it.
pub const HEAD_FILE: &str = "ovcp-play-log.head";
/// What the first entry has as `prev`.
pub const START: &str = "0000000000000000000000000000000000000000000000000000000000000000";
/// After this long without an entry the next play belongs to another game, also when nobody chose New game.
const ANOTHER_GAME: u64 = 6 * 3_600_000;

/// The time on the wall: ms since 1970, and as the clock in the arena shows it (`2026-12-23T19:04:05.120+01:00`).
#[derive(Clone, Debug, PartialEq)]
pub struct Stamp {
    pub ms: u64,
    pub text: String,
}

impl Stamp {
    /// In UTC: where nobody says what the local time is (tests).
    pub fn utc(ms: u64) -> Stamp {
        let (days, s) = ((ms / 86_400_000) as i64, ms / 1000 % 86_400);
        // Howard Hinnant's civil_from_days
        let z = days + 719_468;
        let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
        let y = yoe + era * 400 + i64::from(m <= 2);
        Stamp { ms, text: format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}+00:00", s / 3600, s / 60 % 60, s % 60, ms % 1000) }
    }
}

/// Gives the time on the wall at the hub's time `now`.
pub type Clock = Box<dyn Fn(u64) -> Stamp + Send>;

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

enum Msg {
    Line(String, u64, String),
    /// Tell when all before is on the disk.
    Sync(mpsc::Sender<()>),
}

/// The log on the disk. Written on a thread of its own: a song must never wait for a slow card.
pub struct Disk {
    path: PathBuf,
    head: PathBuf,
    to: Mutex<mpsc::Sender<Msg>>,
}

/// Where the log is; its clones are the same log.
#[derive(Clone)]
pub enum LogFile {
    Mem(Arc<Mutex<String>>),
    Disk(Arc<Disk>),
}

impl PartialEq for LogFile {
    fn eq(&self, o: &LogFile) -> bool {
        match (self, o) {
            (LogFile::Mem(a), LogFile::Mem(b)) => Arc::ptr_eq(a, b),
            (LogFile::Disk(a), LogFile::Disk(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl std::fmt::Debug for LogFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if matches!(self, LogFile::Mem(_)) { "the play log in memory" } else { "the play log" })
    }
}

impl Default for LogFile {
    fn default() -> LogFile {
        LogFile::Mem(Arc::default())
    }
}

impl LogFile {
    /// The log in DATA. `report` is told what cannot be written.
    pub fn open(data: &Path, report: impl Fn(String) + Send + 'static) -> LogFile {
        let (path, head) = (data.join(LOG_FILE), data.join(HEAD_FILE));
        let (to, from) = mpsc::channel::<Msg>();
        let (p, h) = (path.clone(), head.clone());
        std::thread::spawn(move || {
            // Lines that could not be written wait for the next time: the chain has no hole when the disk has room again.
            let (mut left, mut last, mut told) = (String::new(), None, false);
            while let Ok(first) = from.recv() {
                let mut done = Vec::new();
                for m in std::iter::once(first).chain(from.try_iter()) {
                    match m {
                        Msg::Line(l, n, hash) => {
                            left.push_str(&l);
                            left.push('\n');
                            last = Some((n, hash));
                        }
                        Msg::Sync(tx) => done.push(tx),
                    }
                }
                if !left.is_empty() {
                    match append(&p, left.as_bytes()) {
                        Ok(()) => {
                            (left, told) = (String::new(), false);
                            if let Some((n, hash)) = last.take()
                                && let Err(e) = ovdj_store::write_atomic(&h, format!("{n} {hash}\n").as_bytes(), false)
                            {
                                report(format!("cannot write {}: {e}", h.display()));
                            }
                        }
                        Err(e) if !told => {
                            told = true;
                            report(format!("The play log cannot be written ({}: {e}): plays may be missing from the report", p.display()));
                        }
                        Err(_) => {}
                    }
                }
                for tx in done {
                    let _ = tx.send(());
                }
            }
        });
        LogFile::Disk(Arc::new(Disk { path, head, to: Mutex::new(to) }))
    }

    fn add(&self, line: String, n: u64, hash: &str) {
        match self {
            LogFile::Mem(m) => {
                let mut m = lock(m);
                m.push_str(&line);
                m.push('\n');
            }
            LogFile::Disk(d) => {
                let _ = lock(&d.to).send(Msg::Line(line, n, hash.into()));
            }
        }
    }

    /// All that was added is on the disk after this.
    pub fn flush(&self) {
        if let LogFile::Disk(d) = self {
            let (tx, rx) = mpsc::channel();
            let sent = lock(&d.to).send(Msg::Sync(tx));
            if sent.is_ok() {
                let _ = rx.recv();
            }
        }
    }

    /// The log as it is on the disk now, checked.
    pub fn read(&self) -> Result<Checked, String> {
        self.flush();
        match self {
            LogFile::Mem(m) => Ok(check(&lock(m), None)),
            LogFile::Disk(d) => {
                let text = match std::fs::read(&d.path) {
                    Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                    Err(e) => return Err(format!("the play log cannot be read ({}: {e})", d.path.display())),
                };
                let head = std::fs::read_to_string(&d.head).ok();
                let head = head.as_deref().and_then(|h| h.trim().split_once(' ')).and_then(|(n, h)| Some((n.parse().ok()?, h.to_string())));
                Ok(check(&text, head))
            }
        }
    }
}

/// Add to the end of the file, on a line of its own also after one that a power cut left unfinished.
fn append(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().read(true).append(true).create(true).open(path)?;
    let was = f.metadata()?.len();
    let mut end = *b"\n";
    if was > 0 {
        f.seek(SeekFrom::End(-1))?;
        f.read_exact(&mut end)?;
    }
    let all = if end == *b"\n" { bytes.to_vec() } else { [b"\n", bytes].concat() };
    let r = f.write_all(&all).and_then(|()| f.sync_all());
    if r.is_err() {
        // Half of it (a full disk) would be there twice the next time.
        let _ = f.set_len(was);
    }
    r
}

/// Where the chain does not hold.
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    /// The entry where it is seen.
    pub n: u64,
    pub what: String,
}

/// The log, read and checked.
#[derive(Clone, Debug, Default)]
pub struct Checked {
    pub entries: Vec<Map<String, Value>>,
    pub faults: Vec<Fault>,
    /// Lines that are no entries, with a chain that holds around them: what a power cut left.
    pub cut: usize,
    /// The last entry's number and hash; [`START`] of an empty log.
    pub last: (u64, String),
    hashes: BTreeMap<String, u64>,
}

fn num(e: &Map<String, Value>, k: &str) -> u64 {
    e.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn text<'a>(e: &'a Map<String, Value>, k: &str) -> &'a str {
    e.get(k).and_then(Value::as_str).unwrap_or("")
}

/// Read the log's lines and follow the chain.
pub fn check(log: &str, head: Option<(u64, String)>) -> Checked {
    let mut c = Checked { last: (0, START.into()), ..Checked::default() };
    let mut fault = |n: u64, what: String| c.faults.push(Fault { n, what });
    for line in log.lines().filter(|l| !l.is_empty()) {
        let entry = line.split_once(' ').and_then(|(h, j)| Some((h, j, serde_json::from_str::<Map<String, Value>>(j).ok()?)));
        let Some((hash, json, e)) = entry.filter(|(h, _, e)| h.len() == 64 && num(e, "n") > 0) else {
            c.cut += 1;
            continue;
        };
        let (n, (was, prev)) = (num(&e, "n"), &c.last);
        if sha(json.as_bytes()) != hash {
            fault(n, format!("entry {n} was changed"));
        } else if n > was + 1 {
            let gap = if n == was + 2 { format!("entry {} is", n - 1) } else { format!("entries {} to {} are", was + 1, n - 1) };
            fault(n, format!("{gap} missing"));
        } else if n <= *was {
            fault(n, format!("entry {n} is not in its place"));
        } else if text(&e, "prev") != prev {
            fault(n, format!("entry {n} does not follow the one before it"));
        } else {
            c.hashes.insert(hash.into(), n);
        }
        c.last = (n, hash.into());
        c.entries.push(e);
    }
    if let Some((n, hash)) = head {
        let (last, _) = c.last;
        if n > last {
            let gap = if n == last + 1 { format!("entry {n} is") } else { format!("entries {} to {n} are", last + 1) };
            fault(n, format!("{gap} missing at the end"));
            c.last = (n, hash); // what is added now leaves the gap to be seen
        } else if n > 0 && !log.lines().any(|l| l.starts_with(&hash)) {
            fault(n, format!("entry {n} is not the one that was written"));
        }
    }
    c
}

/// A play that has not ended: how long it has been heard.
struct Open {
    n: u64,
    heard: u64,
    /// Heard since then; None while it is paused or covered.
    since: Option<u64>,
    /// Where in the song it was then, and where it stops.
    pos: u64,
    length: u64,
}

impl Open {
    fn settle(&mut self, now: u64) {
        if let Some(s) = self.since {
            let d = now.saturating_sub(s);
            (self.heard, self.pos, self.since) = (self.heard + d, self.pos + d, Some(now));
        }
    }

    /// It falls silent over `fade` ms, or with the song's end.
    fn silent(&mut self, fade: u64, now: u64) {
        self.settle(now);
        if self.since.take().is_some() {
            let d = fade.min(self.length.saturating_sub(self.pos));
            (self.heard, self.pos) = (self.heard + d, self.pos + d);
        }
    }
}

/// What writes the log: the hub gives it every change ([`PlayLog::follow`]).
pub struct PlayLog {
    file: LogFile,
    last: (u64, String),
    kind: String,
    /// The game the last entry belongs to: the number of its first entry.
    run: u64,
    ovr: Option<String>,
    at: u64,
    private: bool,
    open: BTreeMap<Addr, Open>,
}

impl PlayLog {
    /// Go on with the log there is; what is wrong with it is for the operator.
    pub fn new(file: LogFile, now: &Stamp) -> (PlayLog, Option<String>) {
        let (c, bad) = match file.read() {
            Ok(c) => (c, None),
            Err(e) => (check("", None), Some(e)),
        };
        let e = c.entries.last().cloned().unwrap_or_default();
        let mut log = PlayLog {
            file,
            last: c.last,
            kind: text(&e, "kind").into(),
            run: num(&e, "run"),
            ovr: c.entries.iter().rev().take_while(|x| num(x, "run") == num(&e, "run")).find_map(|x| Some(x.get("game")?.as_str()?.to_string())),
            at: num(&e, "at"),
            private: false,
            open: BTreeMap::new(),
        };
        // A server that starts is live.
        if log.kind == "private" {
            log.put("live", now, json!({}));
        }
        (log, bad)
    }

    pub fn file(&self) -> LogFile {
        self.file.clone()
    }

    pub fn private(&self) -> bool {
        self.private
    }

    /// `PLAYLOG`: what any screen may know.
    pub fn json(&self) -> Value {
        json!({"private": self.private, "entries": self.last.0, "hash": self.last.1})
    }

    fn put(&mut self, kind: &str, at: &Stamp, more: Value) -> u64 {
        let n = self.last.0 + 1;
        if kind == "game" || self.run == 0 {
            (self.run, self.ovr) = (n, None);
        }
        let mut e = json!({"n": n, "prev": self.last.1, "kind": kind, "at": at.ms, "time": at.text, "run": self.run});
        let Value::Object(more) = more else { unreachable!("an entry is an object") };
        e.as_object_mut().expect("an object").extend(more.into_iter().filter(|(_, v)| !v.is_null()));
        let e = e.to_string();
        let hash = sha(e.as_bytes());
        self.file.add(format!("{hash} {e}"), n, &hash);
        (self.last, self.kind, self.at) = ((n, hash), kind.into(), at.ms);
        n
    }

    /// Another game: a session was loaded, or New game chosen. It is live.
    pub fn new_game(&mut self, now: u64, at: &Stamp) {
        self.end_all("STOPPED", now, at);
        if self.last.0 > 0 && (self.private || self.kind != "game") {
            self.put("game", at, json!({}));
        }
        self.private = false;
    }

    /// A private session writes no plays from here on; what still played before it was heard until now.
    pub fn set_private(&mut self, on: bool, now: u64, at: &Stamp) {
        if on == self.private {
            return;
        }
        self.end_all("PRIVATE", now, at);
        self.put(if on { "private" } else { "live" }, at, json!({}));
        self.private = on;
    }

    /// Every play there is ends here: the server stops.
    pub fn end_all(&mut self, reason: &str, now: u64, at: &Stamp) {
        for (_, mut o) in std::mem::take(&mut self.open) {
            o.silent(0, now);
            self.put("end", at, json!({"play": o.n, "heard": o.heard, "reason": reason}));
        }
    }

    pub fn flush(&self) {
        self.file.flush();
    }

    /// Whether the plays that are open are the songs that sound, each where it is (the tests, after every step).
    pub fn agrees(&self, core: &Core, now: u64) -> Result<(), String> {
        let mut left: BTreeSet<Addr> = self.open.keys().copied().collect();
        for (c, ch) in core.channels.iter().filter(|(c, _)| **c != PFL) {
            for (l, lane) in &ch.lanes {
                let a = Addr { channel: *c, layer: Some(*l) };
                let Some(fg) = &lane.fg else { continue };
                let running = fg.run == Run::Running;
                left.remove(&a);
                match self.open.get(&a) {
                    Some(_) if self.private => return Err(format!("the play log has {a} in a private session")),
                    None if running && !self.private => return Err(format!("the play log does not have {a}, which plays")),
                    Some(o) if o.since.is_some() != running => return Err(format!("the play log has {a} heard: {}, it plays: {running}", !running)),
                    Some(o) if running => {
                        let at = (o.pos + now.saturating_sub(o.since.expect("heard"))).min(fg.length);
                        if at != fg.heard(now) {
                            return Err(format!("the play log has {a} at {at}, it is at {}", fg.heard(now)));
                        }
                    }
                    _ => {}
                }
            }
        }
        left.first().map_or(Ok(()), |a| Err(format!("the play log has {a}, where nothing plays")))
    }

    /// What changed in the lanes at `now`: the plays that begin and end. `about` is the session and the match.
    pub fn follow(&mut self, fx: &Fx, core: &Core, about: &dyn Fn() -> Value, now: u64, clock: &Clock) {
        for e in fx.events.iter().filter(|e| matches!(e.name, "PLAY" | "RESUME" | "PAUSE" | "SUSPEND" | "SEEK" | "END")) {
            let Some(a) = e.body.get("layer").and_then(Value::as_str).and_then(crate::line::parse_addr) else { continue };
            let Some(ch) = core.channels.get(&a.channel).filter(|_| a.channel != PFL) else { continue };
            let position = num(&e.body, "position");
            let from = now + num(&e.body, "in"); // one that comes in on the beat is told a moment before
            let faded = |stop: bool| {
                let of = |x: &Audio| match x {
                    Audio::Stop { lane, fade } if stop && *lane == a => Some(*fade),
                    // It goes over into another beat on beat: heard until that crossfade is over.
                    Audio::Match { after, wait, meet, .. } if stop && *after == a => Some(wait + meet.fade),
                    Audio::Pause { lane, fade } if !stop && *lane == a => Some(*fade),
                    _ => None,
                };
                fx.audio.iter().find_map(of).unwrap_or(0)
            };
            match e.name {
                "END" => {
                    if let Some(mut o) = self.open.remove(&a) {
                        o.silent(faded(true), now);
                        self.put("end", &clock(now), json!({"play": o.n, "heard": o.heard, "reason": e.body["reason"]}));
                    }
                }
                "PAUSE" | "SUSPEND" => {
                    if let Some(o) = self.open.get_mut(&a) {
                        o.silent(faded(false), now);
                    }
                }
                "SEEK" => {
                    if let Some(o) = self.open.get_mut(&a) {
                        o.settle(now);
                        (o.pos, o.length) = (position, num(&e.body, "length"));
                    }
                }
                // It came back, but silent: a stop holds it.
                "RESUME" if e.body.get("paused") == Some(&true.into()) => {}
                "RESUME" if self.open.contains_key(&a) => {
                    let o = self.open.get_mut(&a).expect("open");
                    (o.since, o.pos) = (Some(from), position);
                }
                _ if self.private => {}
                // It starts; or it was held in a private session, and goes on in this one.
                _ => {
                    let clip = text(&e.body, "clip");
                    let info = core.media.get(clip);
                    let lane = a.layer.and_then(|l| ch.lanes.get(&l));
                    let at = clock(now);
                    let mut body = about();
                    let ovr = body.get("game").and_then(Value::as_str).map(String::from);
                    let other = ovr.is_some() && self.ovr.is_some() && ovr != self.ovr;
                    if self.last.0 > 0 && self.kind != "game" && (other || at.ms.saturating_sub(self.at) > ANOTHER_GAME) {
                        self.put("game", &at, json!({}));
                    }
                    let title = info.and_then(|i| i.title.clone()).unwrap_or_else(|| clip.rsplit('/').next().unwrap_or(clip).into());
                    let Value::Object(play) = json!({
                        "lane": a.to_string(),
                        "name": lane.map(|l| l.name.clone()),
                        "clip": clip,
                        "source": if clip.starts_with("spotify:") { "spotify" } else { "file" },
                        "title": title,
                        "artist": info.and_then(|i| i.artist.clone()),
                        "composer": info.and_then(|i| i.composer.clone()),
                        "isrc": info.and_then(|i| i.isrc.clone()),
                        "label": info.and_then(|i| i.label.clone()),
                        "sponsor": core.sponsors.get(clip),
                        "from": position,
                        "trial": e.body.get("preview"),
                    }) else {
                        unreachable!("an object")
                    };
                    body.as_object_mut().expect("an object").extend(play);
                    let n = self.put("play", &at, body);
                    self.ovr = ovr.or(self.ovr.take());
                    let length = e.body.get("length").and_then(Value::as_u64).or(info.map(|i| i.length)).unwrap_or(u64::MAX);
                    self.open.insert(a, Open { n, heard: 0, since: Some(from), pos: position, length });
                }
            }
        }
    }
}

/// The answer to one that reads the log; Err: no such game.
pub fn answer(op: &PlayLogOp, c: &Checked) -> Result<Value, u16> {
    match op {
        PlayLogOp::Status => Err(500),
        PlayLogOp::Games => Ok(games(c)),
        PlayLogOp::Export(w) => export(w, c),
        PlayLogOp::Sponsors(w) => {
            let shown = chosen(&Wanted { sponsor: Some("*".into()), ..w.clone() }, c)?;
            Ok(by_sponsor(&shown)
                .into_iter()
                .map(|(name, s)| json!({"sponsor": name, "plays": s.plays.len(), "heard": s.heard, "no_end": s.no_end}))
                .collect())
        }
        PlayLogOp::Verify(hash) => {
            let mut v = json!({"ok": c.faults.is_empty(), "entries": c.entries.len(), "hash": c.last.1, "cut": c.cut,
                "faults": c.faults.iter().map(|f| json!({"entry": f.n, "what": f.what})).collect::<Vec<_>>()});
            if let Some(h) = hash {
                v["found"] = c.hashes.get(&h.to_ascii_lowercase()).copied().into();
            }
            Ok(v)
        }
    }
}

/// Read the log and answer; takes a while for a log of years, so off the hub.
pub fn done(op: &PlayLogOp, file: &LogFile) -> Done {
    match file.read() {
        Ok(c) => answer(op, &c).map_or_else(Done::Refused, Done::Json),
        Err(e) => {
            eprintln!("{e}");
            Done::Refused(500)
        }
    }
}

fn plays(c: &Checked) -> impl Iterator<Item = &Map<String, Value>> {
    c.entries.iter().filter(|e| text(e, "kind") == "play")
}

fn is(e: &Map<String, Value>, k: &str) -> bool {
    e.get(k) == Some(&Value::Bool(true))
}

/// The games with a play in them, the newest first.
fn games(c: &Checked) -> Value {
    let mut by: BTreeMap<u64, Map<String, Value>> = BTreeMap::new();
    for e in plays(c) {
        let g = by.entry(num(e, "run")).or_insert_with(|| {
            let Value::Object(g) = json!({"game": num(e, "run"), "time": text(e, "time"), "plays": 0}) else { unreachable!() };
            g
        });
        g["plays"] = (num(g, "plays") + 1).into();
        // The teams may be known only after the first songs.
        for (k, to) in [("home", "home"), ("away", "away"), ("session", "session"), ("game", "ovr")] {
            if let Some(v) = e.get(k) {
                g.insert(to.into(), v.clone());
            }
        }
    }
    by.into_values().rev().map(Value::Object).collect()
}

/// `m:ss`, to the nearest second.
fn clock(ms: u64) -> String {
    let s = (ms + 500) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A cell of a CSV file: a spreadsheet must not take a title for a formula.
fn cell(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.into() };
    if s.contains([';', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

fn row<S: AsRef<str>>(cells: &[S]) -> String {
    cells.iter().map(|c| cell(c.as_ref())).collect::<Vec<_>>().join(";") + "\r\n"
}

/// The last lines of a report of `columns` columns. A spreadsheet makes a column as wide as its longest cell: what is long
/// stands alone in the column after them all, and the check sum is a cell of its own, to be copied whole (#442).
fn last_lines(columns: usize, english: bool, c: &Checked) -> String {
    let t = |sv: &'static str, en: &'static str| if english { en } else { sv };
    let line = |first: &[&str], long: &str| {
        let mut cells = vec![""; columns];
        cells[..first.len()].copy_from_slice(first);
        cells.push(long);
        row(&cells)
    };
    let (last, hash) = &c.last;
    let mut out = String::from("\r\n");
    out += &line(&[t("Kontroll", "Check"), &last.to_string(), t("kontrollsumma", "check sum")], hash);
    if !c.faults.is_empty() {
        out += &line(&[t("OBS", "NOTE")], t("spelloggen har ändrats i efterhand", "the play log was changed afterwards"));
    }
    out
}

/// `NOR - HAM`, by the teams' names.
fn teams(e: &Map<String, Value>) -> String {
    match (text(e, "home"), text(e, "away")) {
        ("", "") => String::new(),
        (h, a) => format!("{h} - {a}"),
    }
}

/// A play, how long it was heard (None: no end), and why it ended.
type Shown<'a> = (&'a Map<String, Value>, Option<u64>, &'a str);

fn day(e: &Map<String, Value>) -> String {
    text(e, "time").get(..10).unwrap_or("").to_string()
}

/// The plays that are asked for. A sponsor's are those the arena was to hear: not a song that was only tried.
fn chosen<'a>(w: &Wanted, c: &'a Checked) -> Result<Vec<Shown<'a>>, u16> {
    let ends: BTreeMap<u64, &Map<String, Value>> = c.entries.iter().filter(|e| text(e, "kind") == "end").map(|e| (num(e, "play"), e)).collect();
    if w.game.is_some_and(|g| !plays(c).any(|e| num(e, "run") == g)) {
        return Err(404);
    }
    let shown = plays(c)
        .filter(|e| w.game.is_none_or(|g| num(e, "run") == g))
        .filter(|e| w.from.as_ref().is_none_or(|d| day(e) >= *d) && w.to.as_ref().is_none_or(|d| day(e) <= *d))
        .filter(|e| match (w.sponsor.as_deref(), text(e, "sponsor")) {
            (None, _) => true,
            (Some(_), "") => false,
            (Some(s), of) => (s == "*" || s == of) && !is(e, "trial"),
        })
        .map(|e| {
            let end = ends.get(&num(e, "n"));
            (e, end.map(|x| num(x, "heard")), end.map_or("", |x| text(x, "reason")))
        });
    Ok(shown.collect())
}

/// What was played for a sponsor.
#[derive(Default)]
struct Sponsored<'a> {
    plays: Vec<&'a Shown<'a>>,
    heard: u64,
    no_end: usize,
}

fn by_sponsor<'a>(shown: &'a [Shown<'a>]) -> BTreeMap<&'a str, Sponsored<'a>> {
    let mut by: BTreeMap<&str, Sponsored> = BTreeMap::new();
    for p in shown {
        let s = by.entry(text(p.0, "sponsor")).or_default();
        s.plays.push(p);
        s.heard += p.1.unwrap_or(0);
        s.no_end += usize::from(p.1.is_none());
    }
    by
}

/// The report to a sponsor (#403), as a spreadsheet or as text to print or to save as a PDF.
fn sponsor_report(w: &Wanted, shown: &[Shown], c: &Checked) -> String {
    let t = |sv: &'static str, en: &'static str| if w.english { en } else { sv };
    let unknown = t("okänd", "unknown");
    let all = by_sponsor(shown);
    let hash = &c.last.1;
    let mut out = String::new();
    if w.form == Form::Csv {
        out.push('\u{feff}');
        let heads = [("Sponsor", "Sponsor"), ("Datum", "Date"), ("Tid", "Time"), ("Match", "Game"), ("Titel", "Title"), ("Hördes", "Heard")];
        out += &row(&heads.map(|(sv, en)| t(sv, en)));
        for (name, s) in &all {
            for (e, heard, _) in &s.plays {
                let heard = heard.map_or(unknown.into(), clock);
                out += &row(&[name, day(e).as_str(), text(e, "time").get(11..19).unwrap_or(""), &teams(e), text(e, "title"), &heard]);
            }
        }
        out += "\r\n";
        out += &row(&["Sponsor", t("Antal", "Times"), t("Hördes sammanlagt", "Heard in all"), t("Okänd längd", "Unknown length")]);
        for (name, s) in &all {
            out += &row(&[*name, &s.plays.len().to_string(), &clock(s.heard), &s.no_end.to_string()]);
        }
        return out + &last_lines(heads.len(), w.english, c);
    }
    out += t("SPONSORRAPPORT\n", "SPONSOR REPORT\n");
    for (name, s) in &all {
        let (n, heard) = (s.plays.len(), clock(s.heard));
        let times = if n == 1 { t("gång", "time") } else { t("gånger", "times") };
        out += &format!("\n{name}\n{}\n", "-".repeat(name.chars().count()));
        out += &format!("{} {n} {times}, {} {heard}\n", t("Spelades", "Played"), t("hördes sammanlagt", "heard in all"));
        if s.no_end > 0 {
            out += &format!("{}: {}\n", t("Därav med okänd längd", "Of these with an unknown length"), s.no_end);
        }
        let mut head = String::new();
        for (e, heard, _) in &s.plays {
            let game = [day(e), teams(e)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ");
            if game != head {
                out += &format!("\n{game}\n");
                head = game;
            }
            let heard = heard.map_or(unknown.into(), clock);
            out += &format!("  {}  {heard:>6}  {}\n", text(e, "time").get(11..19).unwrap_or(""), text(e, "title"));
        }
    }
    out += t(
        "\nTiden är hur länge arenan hörde ljudet, i minuter och sekunder.\n",
        "\nThe length is how long the arena heard it, in minutes and seconds.\n",
    );
    out += &format!("{}: {hash}\n", t("Kontrollsumma", "Check sum"));
    if !c.faults.is_empty() {
        out += t("OBS: spelloggen har ändrats i efterhand\n", "NOTE: the play log was changed afterwards\n");
    }
    out
}

fn export(w: &Wanted, c: &Checked) -> Result<Value, u16> {
    let shown = chosen(w, c)?;
    let no_composer = shown.iter().filter(|(e, ..)| text(e, "composer").is_empty()).count();
    let no_isrc = shown.iter().filter(|(e, ..)| text(e, "isrc").is_empty()).count();
    let no_end = shown.iter().filter(|(_, heard, _)| heard.is_none()).count();
    let ok = c.faults.is_empty();
    let (last, hash) = &c.last;
    let mut out = String::new();
    match w.form {
        Form::Csv | Form::Text if w.sponsor.is_some() => out = sponsor_report(w, &shown, c),
        // For STIM the work and who wrote it, for SAMI and IFPI the recording. Neither names any columns: a report has what
        // they ask for. In Swedish, as they read it.
        Form::Csv => {
            out.push('\u{feff}');
            let heads = ["Datum", "Starttid", "Titel", "Upphovsman", "Artist", "Skivbolag", "ISRC", "Speltid", "Användning", "Källa", "Match"];
            out += &row(&heads);
            for (e, heard, _) in &shown {
                let trial = if is(e, "trial") { " (provspelning)" } else { "" };
                out += &row(&[
                    day(e).as_str(),
                    text(e, "time").get(11..19).unwrap_or(""),
                    text(e, "title"),
                    text(e, "composer"),
                    text(e, "artist"),
                    text(e, "label"),
                    text(e, "isrc"),
                    &heard.map_or("okänd".into(), clock),
                    &format!("{}{trial}", text(e, "name")),
                    if text(e, "source") == "spotify" { "Spotify" } else { "Fil" },
                    &teams(e),
                ]);
            }
            out += &last_lines(heads.len(), false, c);
        }
        Form::Json => {
            let list: Vec<Value> = shown
                .iter()
                .map(|(e, heard, reason)| {
                    let mut e = (*e).clone();
                    for k in ["kind", "prev"] {
                        e.shift_remove(k);
                    }
                    e.insert("heard".into(), (*heard).into());
                    e.insert("reason".into(), if reason.is_empty() { Value::Null } else { (*reason).into() });
                    Value::Object(e)
                })
                .collect();
            let v = json!({"format": "ovdj-play-log", "version": 1, "plays": list, "entries": last, "hash": hash, "ok": ok});
            out = serde_json::to_string_pretty(&v).expect("JSON") + "\n";
        }
        Form::Text => {
            let mut head = String::new();
            for (e, heard, _) in &shown {
                let game = [day(e), teams(e)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ");
                if game != head {
                    out += &format!("{}{game}\n", if head.is_empty() { "" } else { "\n" });
                    head = game;
                }
                let by = [text(e, "artist"), text(e, "composer")];
                let by = match by {
                    ["", ""] => String::new(),
                    [a, ""] => format!(" - {a}"),
                    ["", c] => format!(" ({c})"),
                    [a, c] => format!(" - {a} ({c})"),
                };
                let heard = heard.map_or("?".into(), clock);
                out += &format!("{}  {}{by}  {heard}  {}\n", text(e, "time").get(11..16).unwrap_or(""), text(e, "title"), text(e, "name"));
            }
            out += &format!("\nLast entry of the log: {last}, hash {hash}\n");
            if !ok {
                out += "NOTE: the log was changed afterwards\n";
            }
        }
    }
    let days: BTreeSet<String> = shown.iter().map(|(e, ..)| day(e)).collect();
    let when = match (days.first(), days.last()) {
        (Some(a), Some(b)) if a != b => format!("{a}-to-{b}"),
        (Some(a), _) => a.clone(),
        _ => w.from.clone().unwrap_or_else(|| "empty".into()),
    };
    let ext = match w.form {
        Form::Csv => "csv",
        Form::Json => "json",
        Form::Text => "txt",
    };
    let name = format!("{}-{when}.{ext}", if w.sponsor.is_some() { "sponsors" } else { "play-log" });
    Ok(json!({"name": name, "text": out, "plays": shown.len(), "no_composer": no_composer, "no_isrc": no_isrc, "no_end": no_end,
        "entries": last, "hash": hash, "ok": ok}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{ClipInfo, Event};
    use crate::line::Topic;

    /// 2026-12-23 19:00 UTC
    const T: u64 = 1_798_052_400_000;

    fn clock_() -> Clock {
        Box::new(|now| Stamp::utc(T + now))
    }

    fn core() -> Core {
        let mut c = crate::script::standard();
        let song = |title: &str| ClipInfo { length: 100_000, title: Some(title.into()), artist: Some("The Ice Kings".into()), ..Default::default() };
        c.media.insert(
            "goals/a".into(),
            ClipInfo { composer: Some("A. Writer".into()), isrc: Some("SEABC1234567".into()), label: Some("Ice Records".into()), ..song("Engine") },
        );
        c.media.insert("pause/p".into(), song("Pause"));
        c.media.insert("spotify:track:x".into(), song("Stream"));
        c
    }

    fn fx(evs: Vec<(&'static str, Value)>, audio: Vec<Audio>) -> Fx {
        let events = evs.into_iter().map(|(name, b)| Event { name, topic: Topic::State, body: b.as_object().unwrap().clone() }).collect();
        Fx { events, audio, warnings: vec![] }
    }

    struct T1 {
        log: PlayLog,
        core: Core,
        about: Value,
    }

    impl T1 {
        fn new() -> T1 {
            T1 { log: PlayLog::new(LogFile::default(), &Stamp::utc(T)).0, core: core(), about: json!({"home": "Norrvik", "away": "Hamnstad"}) }
        }
        fn at(&mut self, now: u64, name: &'static str, body: Value, audio: Vec<Audio>) {
            let about = self.about.clone();
            self.log.follow(&fx(vec![(name, body)], audio), &self.core, &|| about.clone(), now, &clock_());
        }
        fn play(&mut self, now: u64, lane: &str, clip: &str) {
            self.at(now, "PLAY", json!({"layer": lane, "clip": clip, "position": 0, "length": 100_000}), vec![]);
        }
        fn end(&mut self, now: u64, lane: &str, reason: &str, fade: u64) {
            let a = crate::line::parse_addr(lane).unwrap();
            self.at(now, "END", json!({"layer": lane, "reason": reason}), vec![Audio::Stop { lane: a, fade }]);
        }
        fn raw(&self) -> String {
            let LogFile::Mem(m) = &self.log.file else { unreachable!() };
            lock(m).clone()
        }
        fn read(&self) -> Checked {
            self.log.file.read().unwrap()
        }
        fn heard(&self) -> Vec<(u64, String)> {
            self.read().entries.iter().filter(|e| text(e, "kind") == "end").map(|e| (num(e, "heard"), text(e, "reason").to_string())).collect()
        }
    }

    fn want(form: Form) -> Wanted {
        Wanted { game: None, from: None, to: None, form, sponsor: None, english: false }
    }

    /// Requirements: RP-139.
    #[test]
    fn the_day_is_right() {
        for (ms, day) in [(0, "1970-01-01T00:00:00.000"), (951_782_400_000, "2000-02-29T00:00:00.000"), (T + 1_234, "2026-12-23T19:00:01.234")] {
            assert_eq!(Stamp::utc(ms).text, format!("{day}+00:00"));
        }
    }

    /// Requirements: RP-139.
    #[test]
    fn a_play_has_two_entries_with_what_was_heard() {
        let mut t = T1::new();
        t.play(1_000, "1-60", "goals/a");
        let c = t.read();
        assert_eq!(c.entries.len(), 1, "it is there from its start");
        let e = &c.entries[0];
        assert_eq!((text(e, "title"), text(e, "composer"), text(e, "isrc"), text(e, "source")), ("Engine", "A. Writer", "SEABC1234567", "file"));
        assert_eq!((text(e, "name"), text(e, "label"), text(e, "time")), ("Home goal", "Ice Records", "2026-12-23T19:00:01.000+00:00"));
        t.end(11_000, "1-60", "STOPPED", 800);
        assert_eq!(t.heard(), [(10_800, "STOPPED".into())], "to the end of its fade");
        assert!(t.read().faults.is_empty());
    }

    /// Requirements: RP-139.
    #[test]
    fn pauses_are_not_heard_and_a_fade_ends_with_the_song() {
        let mut t = T1::new();
        let a = crate::line::parse_addr("1-20").unwrap();
        t.play(0, "1-20", "pause/p");
        // Covered by a goal song over 400 ms, back 20 s later.
        t.at(10_000, "SUSPEND", json!({"layer": "1-20", "clip": "pause/p", "position": 10_000}), vec![Audio::Pause { lane: a, fade: 400 }]);
        t.at(12_000, "PAUSE", json!({"layer": "1-20", "position": 10_400}), vec![]);
        t.at(20_000, "RESUME", json!({"layer": "1-20", "clip": "pause/p", "position": 10_400, "paused": true}), vec![]);
        t.at(30_000, "RESUME", json!({"layer": "1-20", "clip": "pause/p", "position": 10_400}), vec![]);
        // On to near its end: a fade of 4 s has only 1 s of the song.
        t.at(35_000, "SEEK", json!({"layer": "1-20", "clip": "pause/p", "position": 97_000, "length": 100_000}), vec![]);
        t.end(37_000, "1-20", "FINISHED", 4_000);
        assert_eq!(t.heard(), [(10_400 + 5_000 + 2_000 + 1_000, "FINISHED".into())]);
        assert_eq!(t.read().entries.len(), 2, "one play");
    }

    /// Requirements: RP-139.
    #[test]
    fn two_songs_that_meet_on_the_beat_are_heard_as_long_as_they_sound() {
        let mut t = T1::new();
        let (a, b) = (crate::line::parse_addr("1-20").unwrap(), crate::line::parse_addr("1-60").unwrap());
        t.play(0, "1-20", "pause/p");
        // Told at 10 s: the other comes in 300 ms later, over 4 s.
        let meet = crate::grid::Meet { at: 10_300, from: 500, fade: 4_000, knots: vec![] };
        let audio = vec![Audio::Match { lane: b, clip: "goals/a".into(), after: a, wait: 300, meet }];
        let about = t.about.clone();
        let evs = vec![
            ("END", json!({"layer": "1-20", "reason": "STOPPED"})),
            ("PLAY", json!({"layer": "1-60", "clip": "goals/a", "position": 500, "length": 100_000, "in": 300})),
        ];
        t.log.follow(&fx(evs, audio), &t.core, &|| about.clone(), 10_000, &clock_());
        t.end(20_000, "1-60", "STOPPED", 0);
        assert_eq!(t.heard(), [(14_300, "STOPPED".into()), (9_700, "STOPPED".into())]);
    }

    /// Requirements: RP-140.
    #[test]
    fn a_private_session_writes_no_plays_and_the_gap_is_seen() {
        let mut t = T1::new();
        t.play(0, "1-60", "goals/a");
        t.log.set_private(true, 5_000, &Stamp::utc(T + 5_000));
        t.end(6_000, "1-60", "STOPPED", 0);
        t.play(7_000, "1-60", "goals/a");
        t.at(8_000, "PAUSE", json!({"layer": "1-60", "position": 1_000}), vec![]);
        let kinds = |t: &T1| t.read().entries.iter().map(|e| text(e, "kind").to_string()).collect::<Vec<_>>();
        assert_eq!(kinds(&t), ["play", "end", "private"]);
        assert_eq!(t.heard(), [(5_000, "PRIVATE".into())]);
        t.log.set_private(false, 9_000, &Stamp::utc(T + 9_000));
        // The song held in the private session goes on in the live one: it is heard there.
        t.at(10_000, "RESUME", json!({"layer": "1-60", "clip": "goals/a", "position": 1_000}), vec![]);
        assert_eq!(kinds(&t), ["play", "end", "private", "live", "play"]);
        // A new game is live, and so is a server that starts again.
        t.log.set_private(true, 11_000, &Stamp::utc(T + 11_000));
        t.log.new_game(12_000, &Stamp::utc(T + 12_000));
        assert!(!t.log.private());
        t.log.set_private(true, 13_000, &Stamp::utc(T + 13_000));
        let (log, _) = PlayLog::new(t.log.file(), &Stamp::utc(T + 14_000));
        assert!(!log.private());
        assert_eq!(kinds(&t)[5..], ["end", "private", "game", "private", "live"]);
        assert!(t.read().faults.is_empty());
    }

    /// Requirements: RP-141.
    #[test]
    fn a_change_a_gap_and_a_new_order_are_found_where_they_are() {
        let mut t = T1::new();
        for i in 0..5 {
            t.play(i * 10_000, "1-60", "goals/a");
            t.end(i * 10_000 + 5_000, "1-60", "STOPPED", 0);
        }
        let raw = t.raw();
        let lines: Vec<&str> = raw.lines().collect();
        let said = |l: &[&str]| check(&(l.join("\n") + "\n"), None).faults.iter().map(|f| f.what.clone()).collect::<Vec<_>>();
        assert!(said(&lines).is_empty());
        let changed = lines[3].replace("5000", "1000");
        let mut l = lines.clone();
        l[3] = &changed;
        assert_eq!(said(&l), ["entry 4 was changed"]);
        // Its hash made right again: the next one tells.
        let (_, json) = changed.split_once(' ').unwrap();
        let again = format!("{} {json}", sha(json.as_bytes()));
        l[3] = &again;
        assert_eq!(said(&l), ["entry 5 does not follow the one before it"]);
        let mut l = lines.clone();
        l.drain(4..6);
        assert_eq!(said(&l), ["entries 5 to 6 are missing"]);
        let mut l = lines.clone();
        l.swap(2, 3);
        assert!(!said(&l).is_empty());
        // Entries gone from the end: only the head knows, and what comes after leaves the gap.
        let c = t.read();
        let short = check(&(lines[..8].join("\n") + "\n"), Some(c.last.clone()));
        assert_eq!(short.faults[0].what, "entries 9 to 10 are missing at the end");
        assert_eq!(short.last, c.last);
        // What a power cut left is no fault: the chain holds around it.
        let torn = format!("{}\n{}\n{}\n", lines[..4].join("\n"), &lines[4][..40], lines[4..].join("\n"));
        let c = check(&torn, None);
        assert_eq!((c.faults.len(), c.cut, c.entries.len()), (0, 1, 10));
    }

    /// Requirements: RP-141.
    #[test]
    fn a_log_written_again_from_its_start_does_not_have_the_hash_handed_in() {
        let mut t = T1::new();
        t.play(0, "1-60", "goals/a");
        t.end(5_000, "1-60", "STOPPED", 0);
        let handed_in = export(&want(Form::Csv), &t.read()).unwrap()["hash"].as_str().unwrap().to_string();
        t.play(6_000, "1-60", "goals/a");
        let verify = |t: &T1| answer(&PlayLogOp::Verify(Some(handed_in.to_uppercase())), &t.read()).unwrap();
        assert_eq!((verify(&t)["ok"].clone(), verify(&t)["found"].clone()), (json!(true), json!(2)));
        let mut other = T1::new();
        other.play(0, "1-60", "pause/p");
        other.end(5_000, "1-60", "STOPPED", 0);
        assert_eq!((verify(&other)["ok"].clone(), verify(&other)["found"].clone()), (json!(true), Value::Null));
    }

    /// Requirements: RP-139, RP-141.
    #[test]
    fn every_play_is_exported() {
        let mut t = T1::new();
        t.play(0, "1-20", "pause/p"); // background music, and it still plays
        t.play(1_000, "1-60", "goals/a");
        t.end(31_400, "1-60", "FINISHED", 0);
        t.play(40_000, "1-60", "spotify:track:x");
        t.end(40_300, "1-60", "STOPPED", 0); // a slip of the hand
        t.at(60_000, "PLAY", json!({"layer": "1-60", "clip": "goals/a", "position": 0, "length": 9_000, "preview": true}), vec![]);
        t.end(69_000, "1-60", "FINISHED", 0);
        let x = export(&want(Form::Csv), &t.read()).unwrap();
        let csv = x["text"].as_str().unwrap();
        let rows: Vec<&str> = csv.trim_start_matches('\u{feff}').split("\r\n").collect();
        assert_eq!(rows[0], "Datum;Starttid;Titel;Upphovsman;Artist;Skivbolag;ISRC;Speltid;Användning;Källa;Match");
        assert_eq!(rows[1], "2026-12-23;19:00:00;Pause;;The Ice Kings;;;okänd;Break music;Fil;Norrvik - Hamnstad");
        assert_eq!(rows[2], "2026-12-23;19:00:01;Engine;A. Writer;The Ice Kings;Ice Records;SEABC1234567;0:30;Home goal;Fil;Norrvik - Hamnstad");
        assert_eq!(rows[3], "2026-12-23;19:00:40;Stream;;The Ice Kings;;;0:00;Home goal;Spotify;Norrvik - Hamnstad");
        assert!(rows[4].ends_with(";Home goal (provspelning);Fil;Norrvik - Hamnstad"));
        let (n, hash) = t.read().last;
        assert_eq!(rows[5..], ["", format!("Kontroll;{n};kontrollsumma;;;;;;;;;{hash}").as_str(), ""], "{csv}");
        assert_eq!((&x["plays"], &x["no_composer"], &x["no_isrc"], &x["no_end"]), (&json!(4), &json!(2), &json!(2), &json!(1)));
        assert_eq!(x["name"], "play-log-2026-12-23.csv");
        let x = export(&want(Form::Json), &t.read()).unwrap();
        let v: Value = serde_json::from_str(x["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            (v["plays"].as_array().unwrap().len(), &v["plays"][1]["heard"], &v["plays"][1]["reason"]),
            (4, &json!(30_400), &json!("FINISHED"))
        );
        let x = export(&want(Form::Text), &t.read()).unwrap();
        let text = x["text"].as_str().unwrap();
        assert!(text.starts_with("2026-12-23  Norrvik - Hamnstad\n19:00  Pause - The Ice Kings  ?  Break music\n"), "{text}");
        assert!(text.contains("19:00  Engine - The Ice Kings (A. Writer)  0:30  Home goal\n"), "{text}");
    }

    /// Requirements: RP-141.
    #[test]
    fn a_game_begins_with_new_game_another_ovr_game_or_another_day() {
        let mut t = T1::new();
        t.about = json!({"game": "1001", "home": "Norrvik"});
        t.play(0, "1-60", "goals/a");
        t.about = json!({"game": "1002", "home": "Norrvik"});
        t.play(1_000, "1-50", "goals/a");
        t.log.new_game(2_000, &Stamp::utc(T + 2_000));
        t.log.new_game(3_000, &Stamp::utc(T + 3_000));
        t.play(4_000, "1-60", "goals/a");
        t.play(8 * 3_600_000, "1-50", "goals/a");
        let g = games(&t.read());
        let g = g.as_array().unwrap();
        assert_eq!(g.len(), 4, "{g:?}");
        assert_eq!((&g[3]["ovr"], &g[2]["ovr"], &g[3]["plays"]), (&json!("1001"), &json!("1002"), &json!(1)));
        assert_eq!(g[0]["time"], "2026-12-24T03:00:00.000+00:00");
        // One game, or some days.
        let of = |w: Wanted| export(&w, &t.read()).map(|x| x["plays"].as_u64().unwrap());
        assert_eq!(of(Wanted { game: g[2]["game"].as_u64(), ..want(Form::Csv) }), Ok(1));
        assert_eq!(of(Wanted { game: Some(9_999), ..want(Form::Csv) }), Err(404));
        assert_eq!(of(Wanted { to: Some("2026-12-23".into()), ..want(Form::Csv) }), Ok(3));
        assert_eq!(of(Wanted { from: Some("2026-12-24".into()), ..want(Form::Csv) }), Ok(1));
        // A server that starts again goes on in the same game.
        let (log, _) = PlayLog::new(t.log.file(), &Stamp::utc(T + 9 * 3_600_000));
        assert_eq!(Some(log.run), g[0]["game"].as_u64());
    }

    /// Requirements: RP-175.
    #[test]
    fn a_sponsor_gets_what_was_played_for_it() {
        let mut t = T1::new();
        t.play(0, "1-60", "goals/a"); // before it had a sponsor
        t.end(5_000, "1-60", "STOPPED", 0);
        t.core.sponsors.insert("goals/a".into(), "The Ice Bakery".into());
        t.core.sponsors.insert("spotify:track:x".into(), "=Åkes Bil".into());
        t.play(10_000, "1-60", "goals/a");
        t.end(18_000, "1-60", "FINISHED", 0);
        t.play(20_000, "1-20", "pause/p");
        t.play(30_000, "1-50", "goals/a");
        t.end(42_400, "1-50", "STOPPED", 0);
        t.play(50_000, "1-60", "spotify:track:x");
        // only tried
        t.at(60_000, "PLAY", json!({"layer": "1-50", "clip": "goals/a", "position": 0, "length": 9_000, "preview": true}), vec![]);
        t.end(69_000, "1-50", "FINISHED", 0);
        let c = t.read();
        let sum = &c.last.1;
        assert_eq!(
            answer(&PlayLogOp::Sponsors(want(Form::Csv)), &c).unwrap(),
            json!([{"sponsor": "=Åkes Bil", "plays": 1, "heard": 0, "no_end": 1}, {"sponsor": "The Ice Bakery", "plays": 2, "heard": 20_400, "no_end": 0}])
        );
        let of = |form, s: &str, english| export(&Wanted { sponsor: Some(s.into()), english, ..want(form) }, &c).unwrap();
        let x = of(Form::Csv, "*", false);
        let rows: Vec<&str> = x["text"].as_str().unwrap().trim_start_matches('\u{feff}').split("\r\n").collect();
        let last = format!("Kontroll;{};kontrollsumma;;;;{sum}", c.last.0);
        let is = [
            "Sponsor;Datum;Tid;Match;Titel;Hördes",
            "'=Åkes Bil;2026-12-23;19:00:50;Norrvik - Hamnstad;Stream;okänd",
            "The Ice Bakery;2026-12-23;19:00:10;Norrvik - Hamnstad;Engine;0:08",
            "The Ice Bakery;2026-12-23;19:00:30;Norrvik - Hamnstad;Engine;0:12",
            "",
            "Sponsor;Antal;Hördes sammanlagt;Okänd längd",
            "'=Åkes Bil;1;0:00;1",
            "The Ice Bakery;2;0:20;0",
            "",
            &last,
            "",
        ];
        assert_eq!(rows, is);
        assert_eq!((&x["plays"], &x["name"], &x["hash"]), (&json!(3), &json!("sponsors-2026-12-23.csv"), &json!(sum)));
        // One sponsor's has nothing of another's.
        let x = of(Form::Text, "The Ice Bakery", true);
        let is = format!(
            "SPONSOR REPORT\n\nThe Ice Bakery\n--------------\nPlayed 2 times, heard in all 0:20\n\n2026-12-23  Norrvik - Hamnstad\n  19:00:10    0:08  Engine\n  19:00:30    0:12  Engine\n\nThe length is how long the arena heard it, in minutes and seconds.\nCheck sum: {sum}\n"
        );
        assert_eq!(x["text"], is);
        assert_eq!(of(Form::Csv, "Nobody", false)["plays"], 0);
    }

    /// Requirements: RP-141, RP-175. A spreadsheet makes a column as wide as its longest cell (#442).
    #[test]
    fn the_last_lines_make_no_column_wider() {
        let mut t = T1::new();
        t.core.sponsors.insert("goals/a".into(), "The Ice Bakery".into());
        t.play(0, "1-60", "goals/a");
        t.end(30_000, "1-60", "FINISHED", 0);
        let mut c = t.read();
        c.faults.push(Fault { n: 1, what: "was changed".into() });
        for (sponsor, english) in [(None, false), (Some("*"), false), (Some("*"), true)] {
            let x = export(&Wanted { sponsor: sponsor.map(str::to_string), english, ..want(Form::Csv) }, &c).unwrap();
            let text = x["text"].as_str().unwrap();
            let (before, end) = text.trim_end().rsplit_once("\r\n\r\n").unwrap();
            let cells = |s: &str| s.split("\r\n").map(|l| l.split(';').map(|c| c.chars().count()).collect::<Vec<_>>()).collect::<Vec<_>>();
            let (data, end) = (cells(before), cells(end));
            assert_eq!((end.len(), end[0].len()), (2, data[0].len() + 1), "{text}");
            for l in &end {
                for (i, n) in l[..data[0].len()].iter().enumerate() {
                    // a word in the titles' column: no title is as short as the one here
                    let most = data.iter().filter_map(|d| d.get(i)).max().unwrap().max(if i == 2 { &13 } else { &0 });
                    assert!(n <= most, "column {i} is made wider: {text}");
                }
            }
            assert!(text.contains(&format!(";{}\r\n", c.last.1)), "the check sum is a cell of its own: {text}");
        }
    }

    /// Requirements: RP-141.
    #[test]
    fn a_title_is_no_formula() {
        assert_eq!(cell("=1+1"), "'=1+1");
        assert_eq!(cell("a;\"b\""), "\"a;\"\"b\"\"\"");
        assert_eq!(cell("Åsa"), "Åsa");
    }

    /// Requirements: RP-139, RP-141.
    #[test]
    fn on_the_disk_it_goes_on_after_a_power_cut_and_tells_what_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let open = || LogFile::open(dir.path(), |e| panic!("{e}"));
        let mut t = T1::new();
        t.log = PlayLog::new(open(), &Stamp::utc(T)).0;
        t.play(0, "1-60", "goals/a");
        t.end(5_000, "1-60", "STOPPED", 0);
        t.log.flush();
        let path = dir.path().join(LOG_FILE);
        // Half an entry, as a power cut leaves it.
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"0123 {\"n\":3,").unwrap();
        t.log = PlayLog::new(open(), &Stamp::utc(T)).0;
        t.play(6_000, "1-60", "goals/a");
        let c = t.read();
        assert_eq!((c.entries.len(), c.faults.len(), c.cut), (3, 0, 1));
        // The last entries taken away while the server was off.
        let raw = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, raw.lines().next().unwrap().to_string() + "\n").unwrap();
        t.log = PlayLog::new(open(), &Stamp::utc(T)).0;
        assert_eq!(t.read().faults[0].what, "entries 2 to 3 are missing at the end");
        t.play(7_000, "1-60", "goals/a");
        assert_eq!(t.read().faults[0].what, "entries 2 to 3 are missing", "and it is still seen after more was added");
        // The whole file gone.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(t.read().faults.len(), 1);
    }
}
