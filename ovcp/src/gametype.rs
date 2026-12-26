//! Game types (#49): the lanes of a game and what is prepared in them, as a plain JSON file a club can keep, copy
//! and share. The venue (the channels) is the server's `default.toml`; a game type is loaded by a screen.
//!
//! ```json
//! {"format": "rinkdj-game-type", "version": 1, "name": "Standard", "description": "…",
//!  "lanes": [{"lane": "1-20", "name": "Break music", "color": "#7a6fa8", "icon": "pause", "resume": true,
//!             "auto": true, "mix": 2000, "loop": true, "shuffle": false,
//!             "clips": ["pause/organ-loop", {"clip": "pause/breathe", "seek": 12000}]}]}
//! ```
//!
//! - `GAMETYPE LOAD {json}` puts the file's lanes in place of every lane, all or nothing: a bad file is refused
//!   whole (naming the lane and the field), a channel the venue lacks loads nothing (naming the channel), and
//!   nothing loads while a song plays, is paused or covered. A clip the media folder lacks goes in its lane
//!   anyway, shown missing, and the reply lists it.
//! - `GAMETYPE CHECK {json}` says what loading would do (lanes added, replaced and removed, clips missing, lanes
//!   playing) and changes nothing.
//! - `GAMETYPE GET ["name"]` gives the lanes as they are as a game type, to save.
//!
//! **A plan made at home** (#179): while a venue is planned for ([`crate::venues`]) the file also has `"venue"` and `"songs"`: what
//! each song of the lanes is (its file's mark and length, its title), and its own points and level. Where it is loaded, a song
//! is that computer's own file with the mark; what was set at home counts when the version heard there is as long
//! ([`AGREE`]), else the song plays whole and is marked `check`.
//!
//! The file is untrusted: colours are `#rrggbb`, icons a built-in name or SVG path data (letters of path commands,
//! digits, `.,+-` and spaces), never markup or script.

use std::collections::{BTreeMap, BTreeSet};

use ovdj_names::{Message, PRODUCT, msg};
use serde_json::{Map, Value, json};

use crate::automation::{MAX_INSTANCES, Saved};
use crate::core::{AUTO_MIX, Anchors, Audio, Core, Cue, Lane, Points, Shape, anchors, is_spotify, streams};
use crate::line::{Addr, GAIN_MAX, GAIN_MIN, Piece, Then, parse_addr};
use crate::state::{SavedCue, SavedLane, Show};
use crate::venues;

/// What the file says it is.
pub const FORMAT: &str = "rinkdj-game-type";
/// The format's version this server reads and writes.
pub const VERSION: u64 = 1;
/// The most a file may be, and hold.
pub const MAX_BYTES: usize = 1 << 20;
/// Two versions of a song this near in length, ms, are the same as far as its points go (#179).
pub const AGREE: u64 = 500;
const MAX_LANES: usize = 200;
const MAX_CLIPS: usize = 1000;
pub(crate) const MAX_MIX: u64 = 60_000;
const MAX_WITH: usize = 200;

/// The built-in icons every screen draws (the web screen's pictograms).
pub const ICONS: &[&str] = &[
    "music", "crowd", "mic", "puck", "net", "pause", "whistle", "bolt", "burst", "horn", "drum", "bell", "loop", "trophy", "swap", "flag", "star",
    "clock",
];

/// A colour: `#rrggbb`, kept in lower case.
pub fn color(s: &str) -> Option<String> {
    let h = s.trim().strip_prefix('#')?;
    (h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit())).then(|| format!("#{}", h.to_ascii_lowercase()))
}

/// An icon: a built-in name, or SVG path data for a 24×24 box (`M4 4h16v16H4z`). Path data can hold nothing but
/// path commands, numbers and spaces, so it can never be markup or script.
pub fn icon(s: &str) -> Option<String> {
    let t = s.trim();
    if ICONS.contains(&t) {
        return Some(t.to_string());
    }
    let path = (2..=2000).contains(&t.len()) && t.starts_with(['M', 'm']) && t.chars().all(|c| "MmLlHhVvCcSsQqTtAaZz0123456789.,+-eE ".contains(c));
    path.then(|| t.to_string())
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameType {
    pub name: String,
    pub description: Option<String>,
    pub lanes: Vec<GtLane>,
    /// The venue it was planned for at home, and what the songs are (#179).
    pub venue: Option<String>,
    pub songs: BTreeMap<String, GtSong>,
    /// The automation (#335): scripts with their parameters.
    pub automation: Vec<Saved>,
    /// The sport it is for (#441).
    pub sport: Option<String>,
    /// How a game of it is played (#454): its periods, their length and what comes after.
    pub game: Option<crate::game::Format>,
}

/// The form of a sport's name. Which there are is the screens' matter: one that a screen does not know has a plain background.
pub fn is_sport(s: &str) -> bool {
    (1..=20).contains(&s.len()) && s.chars().all(|c| c.is_ascii_lowercase() || c == '-')
}

/// A song of a plan made at home (#179).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GtSong {
    pub title: Option<String>,
    /// The file's length, ms, and its mark. None for a Spotify song: nothing of Spotify's is in the file.
    pub length: Option<u64>,
    pub mark: Option<String>,
    pub points: Points,
    pub gain: Option<f64>,
    /// The points between which its level moves (#133).
    pub levels: Anchors,
    /// It was heard at home in a version of another length: its points are not right for the file.
    pub check: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GtLane {
    pub addr: Addr,
    pub name: String,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub resume: bool,
    pub auto: bool,
    pub mix: u64,
    pub looping: bool,
    pub shuffle: bool,
    /// STOP pauses its song.
    pub hold: bool,
    /// The shape of its fades (#91).
    pub shape: Shape,
    /// The lane it hands over to (#220), and those a press of it starts too.
    pub then: Option<Then>,
    pub with: Vec<Addr>,
    /// The prepared playlist in order (the first is the cue), each with its start point in ms and its end point
    /// (#77), if any.
    /// Each with its end point on the lane.
    pub clips: Vec<(SavedCue, Option<u64>)>,
}

/// Untrusted text in a message: one line, at most 40 characters, quoted.
fn shown(s: &str) -> String {
    let mut t: String = s.chars().take(40).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if s.chars().count() > 40 {
        t.push('…');
    }
    serde_json::to_string(&t).unwrap_or_default()
}

fn shown_value(v: &Value) -> String {
    match v {
        Value::String(s) => shown(s),
        v => shown(&v.to_string()),
    }
}

/// A name: 1 to 60 characters, not only spaces.
fn name_ok(s: &str) -> Option<String> {
    crate::line::name_ok(s)
}

/// Read a game type file. The error names what is wrong: the lane (its address, else its place in the file and
/// its name) and the field.
pub fn parse(text: &str) -> Result<GameType, Message> {
    if text.len() > MAX_BYTES {
        return Err(msg!("gametype.too_big"));
    }
    read(text).map_err(|why| {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        match v["version"].as_u64().filter(|n| *n > VERSION && v["format"] == FORMAT) {
            Some(n) => msg!("gametype.newer", product = PRODUCT, version = n, reads = VERSION),
            None => msg!("gametype.wrong", why = why),
        }
    })
}

fn read(text: &str) -> Result<GameType, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not a game type file: {e}"))?;
    let o = v.as_object().ok_or("not a game type file: not a JSON object")?;
    if o.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(format!("not a game type file: \"format\" must be \"{FORMAT}\""));
    }
    for k in o.keys() {
        if !["format", "version", "name", "description", "lanes", "venue", "songs", "automation", "sport", "game"].contains(&k.as_str()) {
            return Err(format!("unknown field {}", shown(k)));
        }
    }
    match o.get("version").and_then(Value::as_u64) {
        Some(VERSION) => {}
        _ => return Err(format!("\"version\" must be {VERSION}")),
    }
    let name = o.get("name").and_then(Value::as_str).and_then(name_ok).ok_or("\"name\" must be 1 to 60 characters")?;
    let description = match o.get("description") {
        None | Some(Value::Null) => None,
        Some(Value::String(d)) if d.chars().count() <= 500 => Some(d.trim().to_string()).filter(|d| !d.is_empty()),
        Some(_) => return Err("\"description\" must be text of at most 500 characters".into()),
    };
    let lanes = o.get("lanes").and_then(Value::as_array).ok_or("\"lanes\" must be a list")?;
    if lanes.len() > MAX_LANES {
        return Err(format!("\"lanes\" has more than {MAX_LANES} lanes"));
    }
    let mut out: Vec<GtLane> = Vec::new();
    for (i, l) in lanes.iter().enumerate() {
        out.push(lane(i, l, &out)?);
    }
    let venue = match o.get("venue") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().and_then(name_ok).ok_or("\"venue\" must be 1 to 60 characters")?),
    };
    let mut songs = BTreeMap::new();
    match o.get("songs") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            for (i, s) in a.iter().enumerate() {
                let (clip, s) = song(s).ok_or(format!("song {} in \"songs\" is not as {PRODUCT} writes it", i + 1))?;
                songs.insert(clip, s);
            }
        }
        Some(_) => return Err("\"songs\" must be a list".into()),
    }
    for l in &out {
        for (key, a) in l.then.iter().map(|t| ("then", t.lane)).chain(l.with.iter().map(|a| ("with", *a))) {
            if !out.iter().any(|o| o.addr == a) {
                return Err(format!("lane {} ({}): \"{key}\" is lane {a}, which the file does not have", l.addr, shown(&l.name)));
            }
        }
    }
    let automation = match o.get("automation") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) if a.len() <= MAX_INSTANCES => {
            let one = |(i, v): (usize, &Value)| Saved::read(v).ok_or(format!("\"automation\" {} is not as {PRODUCT} writes it", i + 1));
            a.iter().enumerate().map(one).collect::<Result<_, _>>()?
        }
        Some(_) => return Err(format!("\"automation\" must be a list of at most {MAX_INSTANCES}")),
    };
    let sport = match o.get("sport") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().filter(|s| is_sport(s)).ok_or("\"sport\" must be a word of small letters, like \"hockey\"")?.to_string()),
    };
    let game = match o.get("game") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|_| format!("\"game\" is not a game format as {PRODUCT} writes it"))?),
    };
    Ok(GameType { name, description, lanes: out, venue, songs, automation, sport, game })
}

fn song(v: &Value) -> Option<(String, GtSong)> {
    let o = v.as_object()?;
    if o.keys().any(|k| !["clip", "title", "length", "mark", "in", "out", "db", "levels", "check"].contains(&k.as_str())) {
        return None;
    }
    let text = |k: &str, most: usize| match o.get(k) {
        None | Some(Value::Null) => Some(None),
        Some(v) => v.as_str().filter(|s| s.chars().count() <= most && !s.chars().any(char::is_control)).map(|s| Some(s.to_string())),
    };
    let ms = |k: &str| match o.get(k) {
        None | Some(Value::Null) => Some(None),
        Some(v) => v.as_u64().map(Some),
    };
    let clip = text("clip", 500)?.filter(|c| !c.trim().is_empty())?;
    let points = Points { start: ms("in")?.filter(|ms| *ms > 0), end: ms("out")? };
    if points.end.is_some_and(|e| e <= points.start.unwrap_or(0)) {
        return None;
    }
    let gain = match o.get("db") {
        None | Some(Value::Null) => None,
        Some(v) => Some((v.as_f64().filter(|g| (GAIN_MIN..=GAIN_MAX).contains(g))? * 10.0).round() / 10.0),
    };
    let levels = match o.get("levels") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => {
            let point = |p: &Value| match p.as_array().map(Vec::as_slice) {
                Some([ms, db]) => Some((ms.as_u64()?, db.as_f64()?)),
                _ => None,
            };
            anchors(v.as_array()?.iter().map(point).collect::<Option<_>>()?)?
        }
    };
    let check = match o.get("check") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool()?,
    };
    Some((clip, GtSong { title: text("title", 300)?, length: ms("length")?, mark: text("mark", 64)?, points, gain, levels, check }))
}

fn lane(i: usize, l: &Value, before: &[GtLane]) -> Result<GtLane, String> {
    let nth = format!("lane {} in the file", i + 1);
    let o = l.as_object().ok_or(format!("{nth}: not an object"))?;
    let raw = o.get("lane").and_then(Value::as_str).unwrap_or("");
    let addr = parse_addr(raw).filter(|a| a.layer.is_some_and(|l| l > 0) && a.channel > 0);
    let Some(addr) = addr else {
        return Err(format!("{nth}: \"lane\" must be an address like 1-20, not {}", shown_value(o.get("lane").unwrap_or(&Value::Null))));
    };
    let name = o.get("name").and_then(Value::as_str).and_then(name_ok);
    let who = match &name {
        Some(n) => format!("lane {addr} ({})", shown(n)),
        None => format!("lane {addr}"),
    };
    let Some(name) = name else { return Err(format!("{who}: \"name\" must be 1 to 60 characters")) };
    if before.iter().any(|b| b.addr == addr) {
        return Err(format!("{who}: \"lane\" {addr} is in the file twice"));
    }
    for k in o.keys() {
        if !["lane", "name", "color", "icon", "resume", "auto", "mix", "loop", "shuffle", "hold", "shape", "then", "with", "pad", "clips"]
            .contains(&k.as_str())
        {
            return Err(format!("{who}: unknown field {}", shown(k)));
        }
    }
    let flag = |k: &str| -> Result<bool, String> {
        match o.get(k) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(format!("{who}: \"{k}\" must be true or false")),
        }
    };
    let (resume, auto, looping, shuffle, pad) = (flag("resume")?, flag("auto")?, flag("loop")?, flag("shuffle")?, flag("pad")?);
    // from before #264: a sound effect was a kind of its own, one sound for every press
    let (auto, looping) = if pad { (false, true) } else { (auto, looping) };
    let hold = flag("hold")?;
    let shape = match o.get("shape") {
        None | Some(Value::Null) => Shape::Smooth,
        Some(s) => s.as_str().and_then(Shape::parse).ok_or(format!("{who}: \"shape\" must be \"smooth\", \"linear\" or \"cut\""))?,
    };
    let then = match o.get("then") {
        None | Some(Value::Null) => None,
        Some(t) => {
            let then = Then::read(t).filter(|t| t.lane != addr && t.ms() <= MAX_MIX);
            Some(then.ok_or(format!("{who}: \"then\" must be another lane and how, like {{\"lane\": \"1-20\", \"mix\": 4000}} or \"beat\": 8"))?)
        }
    };
    let with = match o.get("with") {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(w) => w.as_array().filter(|w| w.len() <= MAX_WITH).and_then(|w| {
            let one = |a: &Value| parse_addr(a.as_str()?).filter(|a| a.layer.is_some() && *a != addr);
            w.iter().map(one).collect::<Option<Vec<Addr>>>()
        }),
    };
    let with = with.ok_or(format!("{who}: \"with\" must be a list of lanes like [\"1-20\"]"))?;
    let mix = match o.get("mix") {
        None | Some(Value::Null) => {
            if auto {
                AUTO_MIX
            } else {
                0
            }
        }
        Some(m) => m.as_u64().filter(|m| *m <= MAX_MIX).ok_or(format!("{who}: \"mix\" must be a number of ms from 0 to {MAX_MIX}"))?,
    };
    let color = match o.get("color") {
        None | Some(Value::Null) => None,
        Some(c) => Some(c.as_str().and_then(color).ok_or(format!("{who}: \"color\" must be a colour like #4a7bd0, not {}", shown_value(c)))?),
    };
    let icon = match o.get("icon") {
        None | Some(Value::Null) => None,
        Some(c) => Some(c.as_str().and_then(icon).ok_or(format!(
            "{who}: \"icon\" must be a built-in icon ({}) or SVG path data, not {}",
            ICONS.join(", "),
            shown_value(c)
        ))?),
    };
    let clips = match o.get("clips") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) if a.len() <= MAX_CLIPS => a.iter().enumerate().map(|(n, c)| clip(&who, n, c)).collect::<Result<_, _>>()?,
        Some(_) => return Err(format!("{who}: \"clips\" must be a list of at most {MAX_CLIPS} songs")),
    };
    Ok(GtLane { addr, name, color, icon, resume, auto, mix, looping, shuffle, hold, shape, then, with, clips })
}

fn clip(who: &str, n: usize, c: &Value) -> Result<(SavedCue, Option<u64>), String> {
    let bad =
        || format!("{who}: song {} in \"clips\" must be a name like \"goals/rock-the-rink\" or {{\"clip\": name, \"seek\": ms, \"end\": ms}}", n + 1);
    let ok = |s: &str| !s.trim().is_empty() && s.chars().count() <= 500 && !s.chars().any(char::is_control);
    match c {
        Value::String(s) if ok(s) => {
            Ok((SavedCue { clip: s.clone(), seek: 0, mix: None, length: None, auto: false, delay: None, fade: None, past: None, place: None }, None))
        }
        Value::Object(o) => {
            if o.keys().any(|k| !["clip", "seek", "end", "length", "auto", "mix", "delay", "fade", "past"].contains(&k.as_str())) {
                return Err(bad());
            }
            let s = o.get("clip").and_then(Value::as_str).filter(|s| ok(s)).ok_or_else(bad)?;
            let seek = match o.get("seek") {
                None | Some(Value::Null) => 0,
                Some(v) => v.as_u64().ok_or_else(bad)?,
            };
            // The end point comes after the start point.
            let end = match o.get("end") {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_u64().filter(|e| *e > seek).ok_or_else(bad)?),
            };
            // An entry's own part, and how it follows the one before (#98).
            let ms = |k: &str| match o.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => v.as_u64().map(Some).ok_or_else(bad),
            };
            let auto = match o.get("auto") {
                None | Some(Value::Null) => false,
                Some(v) => v.as_bool().ok_or_else(bad)?,
            };
            let (length, mix, delay, fade) = (ms("length")?, ms("mix")?, ms("delay")?, ms("fade")?);
            let past = match o.get("past") {
                None | Some(Value::Null) => None,
                Some(v) => Some(serde_json::from_value::<(u64, u64)>(v.clone()).map_err(|_| bad())?),
            };
            if length == Some(0)
                || length.is_some() && end.is_some()
                || delay.is_some() && (!auto || mix.is_some())
                || !Piece::past_fits(past, auto, mix)
            {
                return Err(bad());
            }
            Ok((SavedCue { clip: s.to_string(), seek, mix, length, auto, delay, fade, past, place: None }, end))
        }
        _ => Err(bad()),
    }
}

/// The file's JSON: what [`parse`] reads back.
pub fn to_json(gt: &GameType) -> Value {
    let lanes: Vec<Value> = gt
        .lanes
        .iter()
        .map(|l| {
            let mut v = Map::new();
            v.insert("lane".into(), l.addr.to_string().into());
            v.insert("name".into(), l.name.clone().into());
            if let Some(c) = &l.color {
                v.insert("color".into(), c.clone().into());
            }
            if let Some(i) = &l.icon {
                v.insert("icon".into(), i.clone().into());
            }
            v.insert("resume".into(), l.resume.into());
            v.insert("auto".into(), l.auto.into());
            v.insert("mix".into(), l.mix.into());
            v.insert("loop".into(), l.looping.into());
            if l.shuffle {
                v.insert("shuffle".into(), true.into());
            }
            if l.hold {
                v.insert("hold".into(), true.into());
            }
            if l.shape != Shape::Smooth {
                v.insert("shape".into(), l.shape.name().to_lowercase().into());
            }
            if let Some(t) = &l.then {
                v.insert("then".into(), t.json());
            }
            if !l.with.is_empty() {
                v.insert("with".into(), l.with.iter().map(Addr::to_string).collect::<Vec<_>>().into());
            }
            let clips: Vec<Value> = l
                .clips
                .iter()
                .map(|(c, end)| {
                    let mut v = json!({"clip": c.clip});
                    if c.seek > 0 {
                        v["seek"] = c.seek.into();
                    }
                    for (k, ms) in [("end", *end), ("length", c.length), ("mix", c.mix), ("delay", c.delay), ("fade", c.fade)] {
                        if let Some(ms) = ms {
                            v[k] = ms.into();
                        }
                    }
                    if c.auto {
                        v["auto"] = true.into();
                    }
                    if let Some((before, after)) = c.past {
                        v["past"] = json!([before, after]);
                    }
                    if v.as_object().is_some_and(|o| o.len() == 1) { c.clip.clone().into() } else { v }
                })
                .collect();
            v.insert("clips".into(), clips.into());
            Value::Object(v)
        })
        .collect();
    let mut v = Map::new();
    v.insert("format".into(), FORMAT.into());
    v.insert("version".into(), VERSION.into());
    v.insert("name".into(), gt.name.clone().into());
    if let Some(d) = &gt.description {
        v.insert("description".into(), d.clone().into());
    }
    v.insert("lanes".into(), lanes.into());
    if let Some(venue) = &gt.venue {
        v.insert("venue".into(), venue.clone().into());
    }
    if !gt.songs.is_empty() {
        let songs = gt.songs.iter().map(|(clip, s)| {
            let mut v = json!({"clip": clip});
            for (k, x) in
                [("title", s.title.clone().map(Value::from)), ("length", s.length.map(Value::from)), ("mark", s.mark.clone().map(Value::from))]
                    .into_iter()
                    .chain([("in", s.points.start.map(Value::from)), ("out", s.points.end.map(Value::from)), ("db", s.gain.map(Value::from))])
                    .chain([("levels", (!s.levels.is_empty()).then(|| json!(s.levels)))])
                    .chain([("check", s.check.then_some(Value::Bool(true)))])
            {
                if let Some(x) = x {
                    v[k] = x;
                }
            }
            v
        });
        v.insert("songs".into(), songs.collect());
    }
    if let Some(sport) = &gt.sport {
        v.insert("sport".into(), sport.clone().into());
    }
    if let Some(game) = &gt.game {
        v.insert("game".into(), game.clone().into());
    }
    if !gt.automation.is_empty() {
        v.insert("automation".into(), json!(gt.automation));
    }
    Value::Object(v)
}

/// A lane's whole playlist in the order it plays from the start: what it played (oldest first), the song playing (not a
/// preview), the cue and what waits. Each song once, with its start and end point on the lane; where songs follow each
/// other by themselves or have parts of their own (#98), every entry as it is.
fn playlist(l: &Lane) -> Vec<(SavedCue, Option<u64>)> {
    let mut all: Vec<Cue> = l
        .played
        .iter()
        .rev()
        .cloned()
        .chain(l.fg.iter().filter(|f| !f.preview).map(|f| f.played()))
        .chain(l.bg.iter().chain(&l.waiting).cloned())
        .collect();
    // In the order of the plan, when the lane plays in another one.
    all.sort_by_key(|c| c.place);
    for c in &mut all {
        c.place = None;
    }
    let mixes = all.iter().any(|c| c.piece != Default::default());
    let mut out: Vec<(SavedCue, Option<u64>)> = Vec::new();
    for c in &all {
        if c.piece.length.is_some() {
            out.push((crate::state::cue(c), None));
        } else if mixes || !out.iter().any(|(x, _)| x.clip == c.clip) {
            let seek = l.starts.get(&c.clip).copied().unwrap_or(0);
            let c = SavedCue { seek, mix: c.mix.filter(|_| c.piece.auto), ..crate::state::cue(c) };
            let end = l.ends.get(&c.clip).copied();
            out.push((c, end));
        }
    }
    out
}

/// The lanes as they are, as a game type named `name`.
pub fn from_core(core: &Core, name: &str) -> GameType {
    let mut lanes: Vec<GtLane> = core
        .arena()
        .flat_map(|(c, ch)| {
            ch.lanes.iter().map(move |(n, l)| GtLane {
                addr: Addr { channel: *c, layer: Some(*n) },
                name: l.name.clone(),
                color: l.color.clone(),
                icon: l.icon.clone(),
                resume: l.resume,
                auto: l.auto,
                mix: l.mix,
                looping: l.looping,
                shuffle: l.shuffle,
                hold: l.hold,
                shape: l.shape,
                then: l.then,
                with: l.with.clone(),
                clips: playlist(l),
            })
        })
        .collect();
    let venue = core.there.as_ref().and(core.venues.using.clone());
    let songs = if venue.is_some() { songs_of(core, &mut lanes) } else { BTreeMap::new() };
    GameType {
        name: name_ok(name).unwrap_or_else(|| "My game type".into()),
        description: None,
        lanes,
        venue,
        songs,
        automation: Vec::new(),
        sport: core.sport.clone(),
        game: None,
    }
}

/// What a plan's songs are, for the venue planned for (#179). A Spotify song the DJ confirmed as one of the venue's becomes that one.
fn songs_of(core: &Core, lanes: &mut [GtLane]) -> BTreeMap<String, GtSong> {
    let mut songs = BTreeMap::new();
    for cue in lanes.iter_mut().flat_map(|l| l.clips.iter_mut().map(|(c, _)| c)) {
        let was = cue.clip.clone();
        if is_spotify(&was) {
            let there = |m: &str| core.there.as_ref().is_some_and(|t| t.marks.contains(m));
            if let Some((m, _)) = core.matches.iter().find(|(m, u)| **u == was && there(m)) {
                cue.clip = format!("{}{m}", venues::PREFIX);
            }
        }
        let file = core.file(&cue.clip);
        let mark = file.and_then(|i| i.mark.clone());
        let points = core.points.get(&cue.clip).or_else(|| core.points.get(&was)).copied().unwrap_or_default();
        let gain = core.gains.get(&cue.clip).or_else(|| core.gains.get(&was)).copied();
        let levels = core.levels.get(&cue.clip).or_else(|| core.levels.get(&was)).cloned().unwrap_or_default();
        // A file of this computer is heard as it is; the venue's by its track.
        let check = streams(&cue.clip) && mark.as_ref().is_some_and(|m| core.other.contains(m));
        songs.insert(
            cue.clip.clone(),
            GtSong { title: file.and_then(|i| i.title.clone()), length: file.map(|i| i.length), mark, points, gain, levels, check },
        );
    }
    songs
}

/// A plan as it is on this computer (#179).
#[derive(Default)]
struct Arrived {
    lanes: Vec<GtLane>,
    /// The songs' own points and levels that count here.
    set: Vec<(String, Points, Option<f64>, Anchors)>,
    /// Songs whose points are to be checked, and the Spotify songs no file here covers.
    check: BTreeSet<String>,
    uncovered: BTreeSet<String>,
}

/// The file here a song of the plan is: the one with its mark, under whatever name; else the one of its name.
fn here(core: &Core, clip: &str, mark: Option<&str>) -> Option<String> {
    let files = || core.media.iter().filter(|(c, _)| !streams(c));
    let is = |i: &crate::core::ClipInfo| mark.is_some() && i.mark.as_deref() == mark;
    let named = core.media.get_key_value(clip).filter(|(c, _)| !streams(c));
    named.filter(|(_, i)| is(i)).or_else(|| files().find(|(_, i)| is(i))).or(named).map(|(c, _)| c.clone())
}

/// Each song of the plan becomes this computer's own file. What was set at home counts when the lengths agree. On a computer where
/// a venue is planned for, the plan is only opened again: what is set there stays.
fn arrive(core: &Core, gt: &GameType) -> Result<Arrived, Refused> {
    let at_home = core.there.is_some();
    let mut a = Arrived { lanes: gt.lanes.clone(), ..Arrived::default() };
    let of_a_venue = |c: &str| venues::mark_of(c).is_some();
    let clips: BTreeSet<&str> = gt.lanes.iter().flat_map(|l| l.clips.iter().map(|(c, _)| c.clip.as_str())).collect();
    if gt.venue.is_none() && !clips.iter().any(|c| of_a_venue(c)) {
        return Ok(a);
    }
    if core.reading.is_some() {
        return Err(Refused { code: 403, why: msg!("gametype.still_reading") });
    }
    let nothing = GtSong::default();
    // Its name here, and whether what was set at home counts (None: it stays as it is).
    let mut now: BTreeMap<&str, (String, bool)> = BTreeMap::new();
    for clip in clips {
        let s = gt.songs.get(clip).unwrap_or(&nothing);
        if is_spotify(clip) {
            if !at_home {
                a.uncovered.insert(clip.into());
                a.set.push((clip.into(), s.points, s.gain, s.levels.clone()));
            }
            continue;
        }
        let Some(to) = here(core, clip, s.mark.as_deref().or(venues::mark_of(clip))) else { continue };
        if at_home && to == clip {
            continue;
        }
        let agrees = !s.check && s.length.is_none_or(|ms| ms.abs_diff(core.media[&to].length) <= AGREE);
        if agrees {
            a.set.push((to.clone(), s.points, s.gain, s.levels.clone()));
        } else if s.points != Points::default() || s.gain.is_some() || !s.levels.is_empty() {
            a.check.insert(to.clone());
        }
        now.insert(clip, (to, agrees));
    }
    for l in &mut a.lanes {
        let mut whole: BTreeSet<String> = BTreeSet::new();
        l.clips.retain_mut(|(c, end)| {
            let Some((to, agrees)) = now.get(c.clip.as_str()) else { return true };
            c.clip = to.clone();
            if *agrees {
                return true;
            }
            let part = c.length.is_some();
            if part || c.seek > 0 || end.is_some() {
                a.check.insert(to.clone());
            }
            (c.seek, c.length, *end) = (0, None, None);
            // A song cut in parts plays whole, once.
            whole.insert(to.clone()) || !part
        });
    }
    Ok(a)
}

/// What a plan made at home comes to here, for the replies: `venue`, `check` and `uncovered`, each only when there is something.
fn plan_json(gt: &GameType, a: &Arrived) -> Map<String, Value> {
    let mut v = Map::new();
    if let Some(venue) = &gt.venue {
        v.insert("venue".into(), venue.clone().into());
    }
    for (k, set) in [("check", &a.check), ("uncovered", &a.uncovered)] {
        if !set.is_empty() {
            v.insert(k.into(), set.iter().map(|c| Value::from(c.as_str())).collect());
        }
    }
    v
}

/// Why a game type cannot load here: the reply's code and its reason.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub code: u16,
    pub why: Message,
}

/// The channels the file has lanes on that the venue lacks: nothing loads.
fn channels_lacking(core: &Core, gt: &GameType) -> Result<(), Refused> {
    let mut lacking: Vec<u32> = gt.lanes.iter().map(|l| l.addr.channel).filter(|c| !core.in_arena(*c)).collect();
    lacking.dedup();
    match lacking.as_slice() {
        [] => Ok(()),
        [c] => Err(Refused { code: 401, why: msg!("channel.missing", channel = *c) }),
        cs => Err(Refused { code: 401, why: msg!("channels.missing", channels = cs.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")) }),
    }
}

/// The lanes in use, by name (see [`Core::playing`]).
fn playing(core: &Core) -> Vec<String> {
    core.playing().iter().map(Addr::to_string).collect()
}

/// Whether a clip can be played here: in the media folder, or a Spotify track while Spotify is on. While the folder is still
/// being read nobody knows, and the lanes tell of it after.
fn found(core: &Core, clip: &str, spotify_on: bool) -> bool {
    core.media.contains_key(clip)
        || core.file(clip).is_some()
        || if is_spotify(clip) { spotify_on } else { core.reading.is_some() && !core.missing.contains(clip) }
}

impl GameType {
    /// Its songs by the names their files have now (#383).
    pub fn follow(mut self, core: &Core) -> GameType {
        self.lanes.iter_mut().flat_map(|l| &mut l.clips).for_each(|(c, _)| c.follow(core));
        self.automation.iter_mut().for_each(|a| {
            a.follow(|c| core.renamed(c));
        });
        self.songs = self.songs.into_iter().map(|(c, s)| (core.renamed(&c).cloned().unwrap_or(c), s)).collect();
        self
    }
}

fn missing_json(core: &Core, gt: &GameType, lanes: &[GtLane], spotify_on: bool) -> Vec<Value> {
    lanes
        .iter()
        .flat_map(|l| {
            l.clips.iter().filter(|(c, _)| !found(core, &c.clip, spotify_on)).map(|(c, _)| {
                let mut v = json!({"lane": l.addr.to_string(), "clip": c.clip});
                if let Some(t) = gt.songs.get(&c.clip).and_then(|s| s.title.as_deref()) {
                    v["title"] = t.into();
                }
                v
            })
        })
        .collect()
}

/// What loading would do, changing nothing: `GAMETYPE CHECK`.
pub fn check(core: &Core, gt: &GameType, spotify_on: bool) -> Result<Value, Refused> {
    channels_lacking(core, gt)?;
    let plan = arrive(core, gt)?;
    let now: BTreeMap<Addr, &Lane> =
        core.arena().flat_map(|(c, ch)| ch.lanes.iter().map(move |(n, l)| (Addr { channel: *c, layer: Some(*n) }, l))).collect();
    let lane = |a: &Addr, name: &str| json!({"lane": a.to_string(), "name": name});
    let added: Vec<Value> = gt.lanes.iter().filter(|l| !now.contains_key(&l.addr)).map(|l| lane(&l.addr, &l.name)).collect();
    let replaced: Vec<Value> =
        gt.lanes.iter().filter_map(|l| now.get(&l.addr).map(|was| json!({"lane": l.addr.to_string(), "name": l.name, "was": was.name}))).collect();
    let removed: Vec<Value> = now.iter().filter(|(a, _)| !gt.lanes.iter().any(|l| l.addr == **a)).map(|(a, l)| lane(a, &l.name)).collect();
    let mut v = json!({
        "name": gt.name,
        "description": gt.description,
        "added": added,
        "replaced": replaced,
        "removed": removed,
        "missing": missing_json(core, gt, &plan.lanes, spotify_on),
        "playing": playing(core),
    });
    v.as_object_mut().expect("an object").extend(plan_json(gt, &plan));
    Ok(v)
}

/// What a load did.
#[derive(Debug, Default, PartialEq)]
pub struct Loaded {
    /// For the sound edge: every lane's volume.
    pub audio: Vec<Audio>,
    /// The songs whose marks (to be checked, not covered) are others now.
    pub marked: BTreeSet<String>,
    /// `venue`, `check` and `uncovered` of a plan made at home, for the reply.
    pub plan: Map<String, Value>,
    /// `[{"lane", "clip"}]`: songs the media folder lacks, in their lanes as missing.
    pub missing: Vec<Value>,
    /// Spotify tracks whose length the server does not know yet.
    pub learn: Vec<String>,
}

/// Put the game type's lanes in place of every lane: `GAMETYPE LOAD`. All or nothing: refused, nothing changed,
/// when a channel is lacking or a song plays, is paused or covered.
pub fn load(core: &mut Core, gt: &GameType, spotify_on: bool) -> Result<Loaded, Refused> {
    channels_lacking(core, gt)?;
    let busy = playing(core);
    if !busy.is_empty() {
        return Err(Refused { code: 403, why: msg!("gametype.stop_music", lanes = busy.join(", ")) });
    }
    let plan = arrive(core, gt)?;
    let mut held = crate::core::Fx::default();
    core.end_held(&mut held);
    let missing = missing_json(core, gt, &plan.lanes, spotify_on);
    let said = plan_json(gt, &plan);
    let mut learn = Vec::new();
    let mut show = Show { sport: gt.sport.clone(), ..Show::default() };
    // Every channel of the venue: one the file has no lanes on is left with none.
    for (c, _) in core.arena() {
        show.lanes.insert(*c, BTreeMap::new());
    }
    for l in &plan.lanes {
        let mut cues = Vec::new();
        let mut starts = BTreeMap::new();
        let mut ends = BTreeMap::new();
        for (entry, end) in &l.clips {
            let (clip, seek) = (&entry.clip, &entry.seek);
            // A start point past the song's end (another file of that name here) starts at 0; an end point past
            // it plays to the end.
            let length = core.media.get(clip).map(|i| i.length);
            let seek = match length {
                Some(n) if *seek >= n => 0,
                _ => *seek,
            };
            if seek > 0 && entry.length.is_none() {
                starts.insert(clip.clone(), seek);
            }
            if let Some(e) = end.filter(|e| length.is_none_or(|n| *e < n) && *e > seek) {
                ends.insert(clip.clone(), e);
            }
            if is_spotify(clip) && spotify_on && !core.media.contains_key(clip) && !learn.contains(clip) {
                learn.push(clip.clone());
            }
            cues.push(SavedCue { seek, ..entry.clone() });
        }
        let mut cues = cues.into_iter();
        let saved = SavedLane {
            name: l.name.clone(),
            resume: l.resume,
            volume: 1.0,
            auto: Some(l.auto),
            mix: Some(l.mix),
            looping: Some(l.looping),
            shuffle: l.shuffle.then_some(true),
            hold: l.hold.then_some(true),
            shape: (l.shape != Shape::Smooth).then(|| l.shape.name().to_lowercase()),
            then: l.then.map(|t| t.json()),
            with: l.with.iter().map(Addr::to_string).collect(),
            cued: cues.next(),
            waiting: cues.collect(),
            played: Vec::new(),
            starts,
            ends,
            color: l.color.clone(),
            icon: l.icon.clone(),
            pad: false,
        };
        show.lanes.entry(l.addr.channel).or_default().insert(l.addr.layer.expect("a lane"), saved);
    }
    let mut audio = held.audio;
    audio.extend(crate::state::apply_show(core, &show));
    // Shown missing in their lanes, as a file that went away is; found again when it turns up.
    for m in &missing {
        if let Some(c) = m["clip"].as_str() {
            core.missing.insert(c.to_string());
        }
    }
    let mut marked: BTreeSet<String> = plan.uncovered.symmetric_difference(&core.uncovered).cloned().collect();
    core.uncovered = plan.uncovered;
    for (clip, points, gain, levels) in plan.set {
        if points != Points::default() {
            core.points.insert(clip.clone(), points);
        }
        if let Some(g) = gain {
            core.gains.insert(clip.clone(), g);
            audio.push(Audio::Gain { clip: clip.clone(), db: Some(g) });
        }
        if !levels.is_empty() {
            core.levels.insert(clip.clone(), levels.clone());
            audio.push(Audio::Levels { clip: clip.clone(), points: levels });
        }
        if core.check.remove(&clip) {
            marked.insert(clip);
        }
    }
    marked.extend(plan.check.iter().cloned());
    core.check.extend(plan.check);
    Ok(Loaded { audio, missing, learn, marked, plan: said })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ClipInfo;
    use crate::hub::{Hub, Out};
    use crate::line::PFL;

    /// Requirements: RP-125.
    #[test]
    fn the_headphones_are_no_part_of_a_game_type_or_a_session() {
        let mut core = crate::script::standard();
        core.add_pfl(0.0);
        core.apply(&crate::line::parse("MIXER 1-20 PFL ON").cmd.unwrap(), 0).unwrap();
        let mut gt = from_core(&core, "x");
        assert!(gt.lanes.iter().all(|l| l.addr.channel != PFL));
        assert!(!crate::state::show(&core, &Default::default()).lanes.contains_key(&PFL));
        let v = check(&core, &gt, false).unwrap();
        assert_eq!((v["removed"].as_array().unwrap().len(), v["added"].as_array().unwrap().len()), (0, 0));
        load(&mut core, &gt, false).unwrap();
        assert_eq!(core.channels[&PFL].lanes.len(), 1, "its lane stays");
        // A file, or a session, with lanes on that channel: as a channel the venue lacks.
        gt.lanes[0].addr.channel = PFL;
        assert_eq!(load(&mut core, &gt, false).unwrap_err().code, 401);
        let mut show = crate::state::show(&core, &Default::default());
        let lanes = show.lanes[&1].clone();
        show.lanes.insert(PFL, lanes);
        assert_eq!(crate::state::channels_missing(&core, &show), [PFL]);
        crate::state::apply_show(&mut core, &show);
        assert_eq!(core.channels[&PFL].lanes.len(), 1);
        // a lane that is gone takes its PFL with it, and one that stays keeps it
        assert_eq!(core.pfl.len(), 1);
        show.lanes.get_mut(&1).unwrap().remove(&20);
        let audio = crate::state::apply_show(&mut core, &show);
        assert!(core.pfl.is_empty() && audio.iter().any(|a| matches!(a, crate::core::Audio::Pfl { on: false, .. })));
    }

    fn clip(len: u64) -> ClipInfo {
        ClipInfo { length: len, title: None, artist: None, art: None, ..Default::default() }
    }

    fn hub() -> Hub {
        let mut core = Core::with_channels([1, 2]);
        for c in ["goals/a", "goals/b", "pause/a", "pause/b", "sfx/horn"] {
            core.media.insert(c.into(), clip(100_000));
        }
        Hub::new(core)
    }

    fn lines(out: &Out) -> Vec<&str> {
        out.lines.iter().map(|(_, l)| l.as_str()).collect()
    }

    const SMALL: &str = r##"{"format":"rinkdj-game-type","version":1,"name":"Small","lanes":[
        {"lane":"1-20","name":"Break music","color":"#7A6FA8","icon":"pause","resume":true,"auto":true,"loop":true,"clips":["pause/a",{"clip":"pause/b","seek":5000,"end":60000}]},
        {"lane":"1-60","name":"Home goal","icon":"M4 4h16v16H4z","clips":["goals/a","goals/gone"]},
        {"lane":"2-20","name":"Horn","pad":true,"clips":["sfx/horn"]}]}"##;

    fn one_line(s: &str) -> String {
        s.lines().map(str::trim).collect()
    }

    /// Requirements: RP-62, RP-64, RP-66.
    #[test]
    fn a_game_type_replaces_every_lane_and_a_missing_clip_loads_shown_missing() {
        let mut h = hub();
        let id = h.connect();
        h.line(id, "LANE ADD 1-35 \"Big save\"", 0);
        let out = h.line(id, &format!("GAMETYPE LOAD {}", one_line(SMALL)), 0);
        let l = lines(&out);
        assert_eq!(l[0], "201 GAMETYPE OK");
        let reply: Value = serde_json::from_str(l[1]).unwrap();
        assert_eq!(reply["missing"], json!([{"lane": "1-60", "clip": "goals/gone"}]));
        assert_eq!(reply["lanes"], 3);
        let ch1 = &h.core.channels[&1].lanes;
        assert_eq!(ch1.keys().copied().collect::<Vec<_>>(), [20, 60], "1-35 is gone");
        let b = &ch1[&20];
        assert_eq!(
            (b.resume, b.auto, b.mix, b.looping, b.color.as_deref(), b.icon.as_deref()),
            (true, true, 2000, true, Some("#7a6fa8"), Some("pause"))
        );
        assert_eq!(b.bg.as_ref().unwrap().clip, "pause/a");
        assert_eq!(b.waiting[0].clip, "pause/b");
        assert_eq!(b.starts["pause/b"], 5000);
        assert_eq!(b.ends["pause/b"], 60000);
        assert!(h.core.channels[&2].lanes[&20].looping, "a sound effect of an older file: its one sound for every press (#264)");
        let info = h.core.info(None, 0).unwrap();
        assert_eq!(info["channels"]["1"]["layers"]["60"]["waiting"][0]["missing"], true, "shown missing in its lane");
        assert_eq!(info["channels"]["2"]["layers"]["20"]["loop"], true);
        assert_eq!(info["channels"]["1"]["layers"]["20"]["color"], "#7a6fa8");
    }

    /// Requirements: RP-62.
    #[test]
    fn a_game_type_is_refused_while_a_song_plays_and_nothing_changes() {
        let mut h = hub();
        let id = h.connect();
        h.line(id, "LANE ADD 1-60 \"Home goal\"", 0);
        h.line(id, "PLAY 1-60 goals/a", 0);
        let out = h.line(id, &format!("GAMETYPE LOAD {}", one_line(SMALL)), 100);
        assert_eq!(lines(&out), ["403 GAMETYPE ERROR stop the music first: 1-60 is playing, paused or covered"]);
        assert_eq!(h.core.channels[&1].lanes.len(), 1);
        assert!(h.core.channels[&2].lanes.is_empty());
        // Checking is allowed, and says what plays.
        let out = h.line(id, &format!("GAMETYPE CHECK {}", one_line(SMALL)), 100);
        let plan: Value = serde_json::from_str(lines(&out)[1]).unwrap();
        assert_eq!(plan["playing"], json!(["1-60"]));
        assert_eq!(plan["replaced"], json!([{"lane": "1-60", "name": "Home goal", "was": "Home goal"}]));
    }

    /// Requirements: RP-63.
    #[test]
    fn a_channel_the_venue_lacks_loads_nothing_and_is_named() {
        let mut h = hub();
        let id = h.connect();
        h.line(id, "LANE ADD 1-35 \"Big save\"", 0);
        let file = one_line(SMALL).replace("\"2-20\"", "\"3-20\"");
        let out = h.line(id, &format!("GAMETYPE LOAD {file}"), 0);
        assert_eq!(lines(&out), ["401 GAMETYPE ERROR channel 3 is not in this server's setup (default.toml)"]);
        assert_eq!(h.core.channels[&1].lanes.keys().copied().collect::<Vec<_>>(), [35], "nothing loaded");
    }

    /// Requirements: RP-65.
    #[test]
    fn a_bad_file_is_refused_whole_naming_the_lane_and_the_field() {
        let bad = |from: &str, to: &str| parse(&SMALL.replace(from, to)).unwrap_err();
        assert_eq!(bad("#7A6FA8", "red"), "lane 1-20 (\"Break music\"): \"color\" must be a colour like #4a7bd0, not \"red\"");
        assert_eq!(bad("\"auto\":true", "\"auto\":\"yes\""), "lane 1-20 (\"Break music\"): \"auto\" must be true or false");
        assert_eq!(bad("\"lane\":\"1-60\"", "\"lane\":\"1-x\""), "lane 2 in the file: \"lane\" must be an address like 1-20, not \"1-x\"");
        assert_eq!(bad("\"lane\":\"1-60\"", "\"lane\":\"1-20\""), "lane 1-20 (\"Home goal\"): \"lane\" 1-20 is in the file twice");
        assert_eq!(bad("\"name\":\"Horn\"", "\"name\":\"\""), "lane 2-20: \"name\" must be 1 to 60 characters");
        assert_eq!(bad("\"pad\":true", "\"pda\":true"), "lane 2-20 (\"Horn\"): unknown field \"pda\"");
        assert!(bad("\"goals/gone\"", "7").starts_with("lane 1-60 (\"Home goal\"): song 2 in \"clips\""));
        // An end point comes after the start point (#77).
        assert!(bad("\"end\":60000", "\"end\":5000").starts_with("lane 1-20 (\"Break music\"): song 2 in \"clips\""));
        assert_eq!(*bad("\"version\":1", "\"version\":2"), format!("made by a newer {PRODUCT} (version 2); this server reads version 1"));
        assert!(parse("{\"lanes\": []}").unwrap_err().contains("\"format\""));
        assert!(parse("not json").unwrap_err().starts_with("not a game type file"));
        // Over the network: 403, and nothing loads.
        let mut h = hub();
        let id = h.connect();
        let out = h.line(id, &format!("GAMETYPE LOAD {}", one_line(&SMALL.replace("#7A6FA8", "red"))), 0);
        assert_eq!(lines(&out), ["403 GAMETYPE ERROR lane 1-20 (\"Break music\"): \"color\" must be a colour like #4a7bd0, not \"red\""]);
        assert!(h.core.channels[&1].lanes.is_empty());
        assert_eq!(lines(&h.line(id, "GAMETYPE LOAD", 0)), ["402 GAMETYPE ERROR"]);
    }

    /// Requirements: RP-67.
    #[test]
    fn an_icon_is_a_built_in_name_or_path_data_never_markup() {
        assert_eq!(icon("puck").as_deref(), Some("puck"));
        assert_eq!(icon("M4 4h16v16H4z").as_deref(), Some("M4 4h16v16H4z"));
        assert_eq!(icon("m2.5,3 l-1e1 0Z").as_deref(), Some("m2.5,3 l-1e1 0Z"));
        for bad in [
            "<svg onload=alert(1)>",
            "M0 0\"/><script>alert(1)</script>",
            "javascript:alert(1)",
            "url(#x)",
            "M0 0 L1 1;",
            "Puck",
            "",
            "M",
            "M0 0\nL1 1",
        ] {
            assert_eq!(icon(bad), None, "{bad}");
        }
        let unsafe_file = SMALL.replace("\"icon\":\"pause\"", "\"icon\":\"<svg><script>alert(1)</script></svg>\"");
        let e = parse(&unsafe_file).unwrap_err();
        assert!(e.starts_with("lane 1-20 (\"Break music\"): \"icon\" must be a built-in icon"), "{e}");
        // LANE SET and LANE ADD refuse it too (403), and a saved file's unsafe icon is dropped.
        let mut h = hub();
        let id = h.connect();
        h.line(id, "LANE ADD 1-60 Goal", 0);
        assert_eq!(lines(&h.line(id, "LANE SET 1-60 ICON \"<svg onload=alert(1)>\"", 0)), ["403 LANE ERROR that is not an icon the server knows"]);
        assert_eq!(lines(&h.line(id, "LANE ADD 1-70 X ICON \"javascript:x\"", 0)), ["403 LANE ERROR that is not an icon the server knows"]);
        assert_eq!(lines(&h.line(id, "LANE SET 1-60 COLOR blue", 0)), ["403 LANE ERROR blue is not a colour: write one like #ff8800"]);
        let mut show = Show::default();
        let lane = SavedLane {
            name: "X".into(),
            resume: false,
            volume: 1.0,
            auto: None,
            mix: None,
            looping: None,
            shuffle: None,
            hold: None,
            shape: None,
            then: None,
            with: Vec::new(),
            cued: None,
            waiting: vec![],
            played: vec![],
            starts: BTreeMap::new(),
            ends: BTreeMap::new(),
            color: Some("red".into()),
            icon: Some("<script>".into()),
            pad: true,
        };
        show.lanes.entry(1).or_default().insert(5, lane);
        let mut core = Core::with_channels([1]);
        crate::state::apply_show(&mut core, &show);
        let l = &core.channels[&1].lanes[&5];
        assert_eq!((l.color.as_deref(), l.icon.as_deref(), l.looping), (None, None, true));
    }

    /// Requirements: RP-66.
    #[test]
    fn color_and_icon_are_lane_settings_in_events_and_the_list() {
        let mut h = hub();
        let id = h.connect();
        h.line(id, "SUBSCRIBE STATE", 0);
        let out = h.line(id, "LANE ADD 2-20 Horn LOOP ON COLOR #AA3311 ICON horn", 0);
        assert_eq!(lines(&out)[1], "101 LANE");
        let e: Value = serde_json::from_str(lines(&out)[2]).unwrap();
        assert_eq!((e["loop"].clone(), e["color"].clone(), e["icon"].clone()), (json!(true), json!("#aa3311"), json!("horn")));
        let out = h.line(id, "LANE LIST 2", 0);
        assert_eq!(lines(&out)[1], "2-20 Horn RESUME OFF AUTO OFF MIX 0 LOOP ON COLOR #aa3311 ICON horn");
        let out = h.line(id, "LANE SET 2-20 COLOR NONE ICON \"M1 1h2\"", 0);
        let e: Value = serde_json::from_str(lines(&out)[2]).unwrap();
        assert_eq!((e.get("color"), e["icon"].clone()), (None, json!("M1 1h2")));
        assert_eq!(lines(&h.line(id, "LANE LIST 2", 0))[1], "2-20 Horn RESUME OFF AUTO OFF MIX 0 LOOP ON ICON \"M1 1h2\"");
    }

    /// Requirements: RP-68.
    #[test]
    fn get_then_load_gives_the_same_lanes_and_playlists() {
        let mut h = hub();
        let id = h.connect();
        h.line(id, &format!("GAMETYPE LOAD {}", one_line(SMALL)), 0);
        // Played songs come back in the order they play from the start.
        h.line(id, "PLAY 1-60", 0);
        h.line(id, "STOP 1-60", 1000);
        let out = h.line(id, "GAMETYPE GET \"Next week\"", 2000);
        assert_eq!(lines(&out)[0], "201 GAMETYPE OK");
        let saved = lines(&out)[1].to_string();
        let gt = parse(&saved).unwrap();
        assert_eq!(gt.name, "Next week");
        let mut first = parse(SMALL).unwrap();
        first.name = "Next week".into();
        first.lanes[0].color = Some("#7a6fa8".into());
        assert_eq!(gt, first);
        // Loaded on another server, it is the same again.
        let mut other = hub();
        let id2 = other.connect();
        assert_eq!(lines(&other.line(id2, &format!("GAMETYPE LOAD {saved}"), 0))[0], "201 GAMETYPE OK");
        assert_eq!(lines(&other.line(id2, "GAMETYPE GET \"Next week\"", 0))[1], saved);
        assert_eq!(lines(&other.line(id2, "LANE LIST", 0)), lines(&h.line(id, "LANE LIST", 2000)));
    }

    /// Requirements: RP-120.
    #[test]
    fn a_plan_made_at_home_says_what_its_songs_are_and_opens_there_as_it_was() {
        let mut core = Core::with_channels([1, 2]);
        core.media.insert("own/song".into(), crate::core::ClipInfo { length: 9000, mark: Some("o1".into()), ..Default::default() });
        let mut h = Hub::new(core);
        let id = h.connect();
        let mut say = |l: &str| lines(&h.line(id, l, 0)).iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let track = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
        say("LANE ADD 1-60 \"Home goal\"");
        // Planned with before it was confirmed as the venue's song.
        say(
            r#"GAMETYPE LOAD {"format":"rinkdj-game-type","version":1,"name":"G","lanes":[{"lane":"1-60","name":"Home goal","clips":["spotify:track:4uLU6hMCjMI75M1A2tKUQC","venue:h2","own/song","spotify:track:4uLU6hMCjMI75M1A2tKUQD"]}]}"#,
        );
        assert!(!say("GAMETYPE GET G")[1].contains("songs"), "an ordinary game type is as before");
        say(
            r#"VENUE IMPORT {"format":"ovdj-songs","version":1,"venue":"Rink","made":1,"songs":[{"clip":"a/horn","title":"Horn","length":8000,"mark":"h1"},{"clip":"a/two","title":"Two","length":7000,"mark":"h2"}]}"#,
        );
        assert_eq!(say(&format!("STREAMING MATCH venue:h1 {track}"))[0], "202 STREAMING OK");
        assert_eq!(say("POINTS venue:h1 IN 500")[0], "202 POINTS OK");
        assert_eq!(say("GAIN own/song -2")[0], "202 GAIN OK");
        let plan = say("GAMETYPE GET G")[1].clone();
        let v: Value = serde_json::from_str(&plan).unwrap();
        assert_eq!(v["venue"], "Rink");
        assert_eq!(v["lanes"][0]["clips"], json!(["venue:h1", "venue:h2", "own/song", "spotify:track:4uLU6hMCjMI75M1A2tKUQD"]));
        // The track's length was never told here: its points are to be checked. Nothing of Spotify's but the song's address.
        assert_eq!(
            v["songs"],
            json!([
                {"clip": "own/song", "length": 9000, "mark": "o1", "db": -2.0},
                {"clip": "spotify:track:4uLU6hMCjMI75M1A2tKUQD"},
                {"clip": "venue:h1", "title": "Horn", "length": 8000, "mark": "h1", "in": 500, "check": true},
                {"clip": "venue:h2", "title": "Two", "length": 7000, "mark": "h2"},
            ])
        );
        assert_eq!(to_json(&parse(&plan).unwrap()), v);
        // Opened again at home: what is set there now stays, and nothing is marked.
        say("GAIN own/song -4");
        let opened: Value = serde_json::from_str(&say(&format!("GAMETYPE LOAD {plan}"))[1]).unwrap();
        assert_eq!(
            opened,
            json!({"name": "G", "lanes": 1, "missing": [{"lane": "1-60", "clip": "spotify:track:4uLU6hMCjMI75M1A2tKUQD"}], "venue": "Rink"})
        );
        assert_eq!(say("GAIN own/song")[1], "-4.0");
        for bad in [
            r#""songs":[{"clip":"a","in":5,"out":5}]"#,
            r#""songs":[{"clip":"a","db":99}]"#,
            r#""songs":[{"clip":"a","x":1}]"#,
            r#""songs":{}"#,
            r#""venue":7"#,
        ] {
            assert!(parse(&format!(r#"{{"format":"{FORMAT}","version":1,"name":"G","lanes":[],{bad}}}"#)).is_err(), "{bad}");
        }
    }

    fn shipped() -> Vec<(String, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../clients/ovcp-web/gametypes");
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap()))
            .collect();
        files.sort();
        files
    }

    /// Requirements: RP-70.
    #[test]
    fn the_shipped_game_types_load_on_a_venue_with_channels_1_and_2() {
        let files = shipped();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["basketball.json", "f10-poolspel.json", "handball.json", "index.json", "normal-match.json", "standard.json", "wrestling.json"]
        );
        let index: Value = serde_json::from_str(&files.iter().find(|(n, _)| n == "index.json").unwrap().1).unwrap();
        for (file, text) in files.iter().filter(|(n, _)| n != "index.json") {
            let gt = parse(text).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert!(index.as_array().unwrap().iter().any(|e| e["file"] == file.as_str() && e["name"] == gt.name.as_str()), "{file} in index.json");
            let mut core = Core::with_channels([1, 2]);
            load(&mut core, &gt, false).unwrap_or_else(|e| panic!("{file}: {e:?}"));
            assert_eq!(from_core(&core, &gt.name).lanes, gt.lanes, "{file}: what loads is what the file says");
        }
    }

    /// Requirements: RP-70.
    #[test]
    fn the_standard_game_type_is_the_normal_match_of_before() {
        let (_, text) = shipped().into_iter().find(|(n, _)| n == "standard.json").unwrap();
        let gt = parse(&text).unwrap();
        let mut core = Core::with_channels([1, 2]);
        load(&mut core, &gt, false).unwrap();
        let lanes: Vec<(String, &str, bool, bool, u64, bool)> = core
            .channels
            .iter()
            .flat_map(|(c, ch)| ch.lanes.iter().map(move |(n, l)| (format!("{c}-{n}"), l.name.as_str(), l.resume, l.auto, l.mix, l.looping)))
            .collect();
        assert_eq!(
            lanes,
            [
                ("1-10".into(), "Intermission", true, true, 2000, true),
                ("1-20".into(), "Break music", true, true, 2000, true),
                ("1-30".into(), "Power play", false, false, 0, true),
                ("1-40".into(), "Penalty", false, false, 0, true),
                ("1-50".into(), "Away goal", false, false, 0, true),
                ("1-60".into(), "Home goal", false, false, 0, true),
                ("2-10".into(), "Crowd SFX", false, false, 0, true),
            ]
        );
        assert!(core.channels.values().flat_map(|c| c.lanes.values()).all(|l| l.color.is_some() && l.icon.is_some()));
    }

    /// Requirements: RP-70. No lane runs out of songs in the middle of a game (#428).
    #[test]
    fn every_lane_of_the_game_types_for_a_match_starts_over() {
        for (file, text) in shipped().iter().filter(|(n, _)| n != "index.json" && n != "f10-poolspel.json") {
            let mut core = Core::with_channels([1, 2]);
            load(&mut core, &parse(text).unwrap(), false).unwrap();
            for l in core.channels.values().flat_map(|c| c.lanes.values()) {
                assert!(l.looping, "{file}: {}", l.name);
            }
        }
    }

    /// Requirements: RP-187. A show (#453): an entrance cuts in over whatever plays, the bell rings on top of it, the winner's theme is
    /// there again, and the intermission music does not come back in the middle of a match.
    #[test]
    fn a_wrestling_show() {
        let mut h = hub();
        let id = h.connect();
        let (_, text) = shipped().into_iter().find(|(n, _)| n == "wrestling.json").unwrap();
        let mut gt: Value = serde_json::from_str(&text).unwrap();
        for (lane, clips) in [
            (0, json!(["pause/a"])),
            (1, json!([{"clip": "sfx/horn", "length": 2000}, {"clip": "goals/a", "auto": true}])),
            (6, json!(["goals/b"])),
            (7, json!(["sfx/horn"])),
        ] {
            gt["lanes"][lane]["clips"] = clips;
        }
        assert_eq!(lines(&h.line(id, &format!("GAMETYPE LOAD {gt}"), 0))[0], "201 GAMETYPE OK");
        fn plays(h: &Hub) -> Vec<String> {
            let of = |c: u32| h.core.channels[&c].lanes.values().filter_map(|l| l.fg.as_ref().map(|f| f.clip.clone())).collect::<Vec<_>>();
            [of(1), of(2)].concat()
        }
        let mut press = |line: &str, at: u64| {
            assert!(lines(&h.line(id, line, at))[0].starts_with("202"), "{line}");
            plays(&h)
        };
        assert_eq!(press("PLAY 1-10", 0), ["pause/a"]);
        assert_eq!(press("PLAY 1-20", 10_000), ["sfx/horn"], "the sting before the theme");
        assert_eq!(press("PLAY 2-10", 11_000), ["sfx/horn", "sfx/horn"], "the bell rings on top of it");
        assert_eq!(press("PLAY 1-70", 12_000), ["goals/b", "sfx/horn"], "from the lane above");
        assert_eq!(press("PLAY 1-20", 14_000), ["sfx/horn", "sfx/horn"], "and from the one below, and it is there again");
        assert_eq!(press("STOP 2-10", 14_500), ["sfx/horn"]);
        assert!(press("STOP 1-20 MIX 0", 15_000).is_empty(), "nothing comes back into the match");
        h.tick(20_000);
        assert!(plays(&h).is_empty());
    }

    /// Requirements: RP-188.
    #[test]
    fn the_sport_comes_with_the_game_type_and_the_session() {
        let mut h = hub();
        let id = h.connect();
        let sport = |h: &Hub| h.core.info(None, 0).unwrap()["sport"].clone();
        let say = |h: &mut Hub, line: &str| lines(&h.line(id, line, 0)).iter().map(|l| l.to_string()).collect::<Vec<_>>();
        assert_eq!(sport(&h), Value::Null);
        for (name, text) in shipped().into_iter().filter(|(n, _)| n != "index.json") {
            assert!(say(&mut h, &format!("GAMETYPE LOAD {}", text.replace('\n', " ")))[0].starts_with("201"), "{name}");
            let own = name.strip_suffix(".json").filter(|n| ["wrestling", "handball", "basketball"].contains(n));
            assert_eq!(sport(&h), own.unwrap_or("hockey"), "{name}");
        }
        assert_eq!(say(&mut h, "GAMETYPE SPORT handball")[1], r#"{"sport":"handball"}"#);
        assert!(say(&mut h, "SESSION SAVE s")[0].starts_with("20"));
        let kept: Value = serde_json::from_str(&say(&mut h, "GAMETYPE GET mine")[1]).unwrap();
        assert_eq!(kept["sport"], "handball", "a venue's own game type has what was chosen");
        // one without a sport, as those from before
        let mut none = kept.clone();
        none.as_object_mut().unwrap().remove("sport");
        assert!(say(&mut h, &format!("GAMETYPE LOAD {none}"))[0].starts_with("201"));
        assert_eq!(sport(&h), Value::Null, "not the one before it");
        assert!(say(&mut h, "SESSION LOAD s")[0].starts_with("20"));
        assert_eq!(sport(&h), "handball");
        assert!(say(&mut h, &format!("GAMETYPE LOAD {kept}"))[0].starts_with("201"));
        assert_eq!(say(&mut h, "GAMETYPE SPORT none")[1], r#"{"sport":null}"#);
        assert_eq!(sport(&h), Value::Null);
        for (line, code) in [("GAMETYPE SPORT", "402"), ("GAMETYPE SPORT ../x", "403"), ("GAMETYPE SPORT a b", "403")] {
            assert!(say(&mut h, line)[0].starts_with(code), "{line}: {:?}", say(&mut h, line));
        }
        let bad = to_json(&parse(&kept.to_string()).unwrap()).to_string().replace("handball", "Hand Ball");
        assert!(say(&mut h, &format!("GAMETYPE LOAD {bad}"))[0].contains("\"sport\" must be a word"));
    }

    /// Requirements: RP-189.
    #[test]
    fn handball_and_basketball_are_played_their_own_way() {
        let mut h = hub();
        let id = h.connect();
        let file = |name: &str| shipped().into_iter().find(|(n, _)| n == name).unwrap().1.replace('\n', " ");
        let load = |h: &mut Hub, text: &str| assert!(lines(&h.line(id, &format!("GAMETYPE LOAD {text}"), 0))[0].starts_with("201"), "{text}");
        let played = |h: &Hub| (h.game.format.name.clone(), h.game.format.periods, h.game.format.length, h.game.format.intermission);
        // Seniors or F14 is the DJ's choice, and hockey's game types say nothing of it
        h.line(id, "MATCH FORMAT USE F14", 0);
        load(&mut h, &file("standard.json"));
        assert_eq!(played(&h).0, "F14");
        load(&mut h, &file("handball.json"));
        assert_eq!(played(&h), ("Handball".into(), 2, 1800, 600));
        assert_eq!(h.core.channels[&1].lanes[&60].name, "Home goal");
        load(&mut h, &file("basketball.json"));
        assert_eq!(played(&h), ("Basketball".into(), 4, 600, 120));
        assert_eq!(h.game.format.overtime, crate::game::Overtime::Length(300));
        assert_eq!(h.core.channels[&1].lanes[&40].name, "Starting five");
        // the one saved from it has it too, and the scripts
        let mine: Value = serde_json::from_str(lines(&h.line(id, "GAMETYPE GET mine", 0))[1]).unwrap();
        assert_eq!((&mine["game"]["periods"], &mine["sport"], mine["automation"].as_array().unwrap().len()), (&json!(4), &json!("basketball"), 4));
        // the fourth quarter is the last, and what comes after it is overtime
        assert!(lines(&h.line(id, "MATCH SET PERIOD 4 CLOCK 35:00", 0))[0].starts_with("202"));
        assert_eq!(h.game.time.left(&h.game.format), Some(300));
        load(&mut h, &file("standard.json"));
        assert_eq!(played(&h), ("Seniors".into(), 3, 1200, 900), "not basketball's");
        load(&mut h, &mine.to_string());
        assert_eq!(played(&h).1, 4);
        let bad = mine.to_string().replace("\"periods\":4", "\"periods\":5");
        assert!(lines(&h.line(id, &format!("GAMETYPE LOAD {bad}"), 0))[0].contains("\"game\" is not a game format"));
    }

    /// Requirements: RP-93.
    #[test]
    fn a_mix_is_kept_in_a_game_type() {
        let file = r#"{"format":"FMT","version":1,"name":"G","lanes":[{"lane":"1-60","name":"Home goal","clips":[
            {"clip":"goals/a","length":10000},{"clip":"goals/b","seek":15000,"length":16000,"auto":true},
            {"clip":"goals/a","seek":41000,"length":11000,"auto":true,"mix":1000,"past":[500,400]},{"clip":"goals/b","auto":true,"delay":500},"goals/a"]}]}"#
            .replace("FMT", FORMAT);
        let gt = parse(&file).unwrap();
        assert_eq!(parse(&to_json(&gt).to_string()).unwrap(), gt);
        for bad in [
            "\"length\":0",
            "\"length\":5,\"end\":9",
            "\"delay\":5",
            "\"auto\":true,\"mix\":1,\"delay\":5",
            "\"auto\":3",
            "\"past\":[1,1]",
            "\"auto\":true,\"mix\":1,\"past\":[1,1]",
            "\"auto\":true,\"mix\":9,\"past\":3",
        ] {
            assert!(parse(&file.replace("\"length\":10000", bad)).is_err(), "{bad}");
        }
    }
}
