//! The automation (#335): Lua scripts that hear what happens in the show and send OVCP commands, also with no screen connected.
//!
//! - A **script** is a file that gives a table: its name, the parameters it takes, and `run`. The shipped ones are in the
//!   program ([`SHIPPED`]); a venue's own are read from a folder by the edge.
//! - An **instance** is a script with its parameters filled in, on or off. The same script may be there many times. The
//!   instances belong to the show: sessions and game types have them.
//! - Each instance that is on has a Lua of its own, with nothing in it but the language, some of `string`, `table`, `math` and
//!   `utf8`, and `ovdj` (see `ovcp/README.md`). What could run long without the engine seeing it (patterns, `pcall`) is left out.
//! - Every call has a limit of steps, time and memory. A script that fails, or goes over it, is off from there on: the reason is
//!   in the log and on the instance, and the show goes on.
//!
//! No I/O here: the hub gives the texts, the time and what a command does ([`Host`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mlua::{Function, HookTriggers, Lua, LuaOptions, LuaString, MultiValue, StdLib, Table, Value as LuaValue, VmState};
use ovdj_names::{Message, msg};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::line::{Addr, How, PFL, Then, parse_addr, quote};

/// The scripts that come with the program: their ID and text.
pub const SHIPPED: &[(&str, &str)] = &[
    (HAND_OVER, include_str!("../scripts/hand-over.lua")),
    ("goal-song", include_str!("../scripts/goal-song.lua")),
    ("period-end", include_str!("../scripts/period-end.lua")),
    ("countdown", include_str!("../scripts/countdown.lua")),
    ("one-minute", include_str!("../scripts/one-minute.lua")),
    ("penalty-ends", include_str!("../scripts/penalty-ends.lua")),
    ("intermission-ends", include_str!("../scripts/intermission-ends.lua")),
    ("alert", include_str!("../scripts/alert.lua")),
];
/// The one that is a lane's hand-over (`LANE SET … THEN`).
const HAND_OVER: &str = "hand-over";

/// The most instances of a show, and the most scripts of a folder.
pub const MAX_INSTANCES: usize = 50;
pub const MAX_SCRIPTS: usize = 200;
/// The largest script, bytes.
pub const MAX_TEXT: usize = 64 * 1024;
/// What one call may use: Lua's steps (some ms of work), time (only for what is slow without many steps), and memory.
const STEPS: u64 = 200_000;
const TIME: Duration = Duration::from_secs(1);
const MEMORY: usize = 4 * 1024 * 1024;
/// How often the steps are looked at, and what a call of `ovdj` counts as.
const EVERY: u32 = 100;
const CALL: u64 = 500;
/// The most commands of an instance in [`WHILE`].
const COMMANDS: usize = 200;
const WHILE: u64 = 10_000;
/// How many commands of an instance in [`ROUNDS`] may have led to the next one of its own: two scripts that start each other's
/// lanes would go on for ever, however slowly (#448).
const ANSWERS: usize = 20;
const ROUNDS: u64 = 60_000;
/// The most that an instance may wait for, and listen to.
const MAX_TIMERS: usize = 200;
const MAX_HANDLERS: usize = 100;
/// The longest `ovdj.after`, ms: a day.
const LONGEST: f64 = 86_400_000.0;
/// The most alerts of an instance at a time, and how long one without an end is shown, ms.
const MAX_ALERTS: usize = 5;
const ALERT_MS: u64 = 20_000;
/// How much of the log is kept.
const LOG: usize = 300;
/// The highest number of an instance that a file can give.
const MAX_ID: u32 = 1_000_000;

/// What a script can hear with `ovdj.on`.
pub const EVENTS: [&str; 14] = [
    RUN,
    "song_start",
    ENDING,
    "song_end",
    "lane_start",
    "lane_stop",
    "pressed",
    "transition_armed",
    "goal",
    "penalty",
    "period_start",
    "period_end",
    "clock",
    "time",
];

/// The commands of scripts that led to something, the last one last: of which instance, and when. Empty for what comes from a
/// person, the clock, OVR or a song that ended by itself. What `ovdj.after` waited for has what led to the wait.
pub type Led = Vec<(u32, u64)>;

/// Somebody presses a shortcut that runs this instance (#351): only it hears that.
pub const RUN: &str = "run";

/// A song is about to end: what is said now is done then.
pub const ENDING: &str = "song_ending";

/// What the scripts reach of the engine.
pub trait Host {
    /// An OVCP command: what it answered, or the refusal's first line.
    /// Does a command; what happens by it was led to by `led`.
    fn send(&mut self, line: &str, led: &Led) -> Result<String, String>;
    /// When the song of this lane ends, `then` takes over. False: another instance said so before.
    fn arm(&mut self, from: Addr, then: Then) -> Result<bool, String>;
    /// What holds now, as `ovdj.state()` gives it.
    fn state(&mut self) -> Value;
    /// The buses of the arena.
    fn buses(&self) -> Vec<u32>;
}

/// An instance as it is saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// Its number, which the shortcuts that run it know it by (#351); a file from before has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
    pub script: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub on: bool,
    #[serde(default)]
    pub params: Map<String, Value>,
}

fn yes() -> bool {
    true
}

impl Saved {
    /// From a file, which may have anything in it.
    pub fn read(v: &Value) -> Option<Saved> {
        let s: Saved = serde_json::from_value(v.clone()).ok()?;
        let flat = |v: &Value| !v.is_object() && !v.is_array() && v.as_str().is_none_or(|s| s.chars().count() <= 500) || players(v).is_some();
        let known = v.as_object()?.keys().all(|k| ["id", "script", "name", "on", "params"].contains(&k.as_str()));
        (known && good_id(&s.script) && s.name.as_deref().is_none_or(good_name) && s.params.len() <= 50 && s.params.values().all(flat)).then_some(s)
    }

    /// The songs of its players by the names their files have now (#383), as `now` tells them. False: nothing is new.
    pub(crate) fn follow<'a>(&mut self, now: impl Fn(&str) -> Option<&'a String>) -> bool {
        let mut any = false;
        for p in self.params.values_mut().filter(|v| players(v).is_some()).flat_map(|v| v.as_array_mut().expect("a list")) {
            if let Some(clip) = p["clip"].as_str().and_then(&now) {
                p["clip"] = clip.as_str().into();
                any = true;
            }
        }
        any
    }

    /// Lane `from` is lane `to` now.
    fn moved(&mut self, keys: &[String], from: Addr, to: Addr) -> bool {
        let mut any = false;
        for k in keys {
            if let Some(v) = self.params.get_mut(k).filter(|v| v.as_str().and_then(parse_addr) == Some(from)) {
                *v = to.to_string().into();
                any = true;
            }
        }
        any
    }
}

/// A team's players and their songs (#402), `[{"number":17,"clip":"goals/x"}]`: each number (0 to 99) once. Their names are never
/// saved (RP-50), so a list with anything more of a player in it is refused.
fn players(v: &Value) -> Option<BTreeMap<u64, &str>> {
    fn one(p: &Value) -> Option<(u64, &str)> {
        let only = p.as_object()?.len() == 2;
        let (number, clip) = (p["number"].as_u64()?, p["clip"].as_str()?);
        (only && number < 100 && !clip.is_empty() && clip.chars().count() <= 500).then_some((number, clip))
    }
    let list = v.as_array()?;
    let all: BTreeMap<u64, &str> = list.iter().map(one).collect::<Option<_>>()?;
    (all.len() == list.len()).then_some(all)
}

/// A script's ID, its file's name: 1 to 60 letters, digits, `-`, `_`, `.` or spaces.
fn good_id(id: &str) -> bool {
    (1..=60).contains(&id.chars().count())
        && id.trim() == id
        && !id.starts_with('.')
        && id.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
}

pub fn good_name(n: &str) -> bool {
    (1..=60).contains(&n.chars().count()) && !n.trim().is_empty() && !n.chars().any(char::is_control)
}

/// A parameter of a script, as its table says it.
#[derive(Clone, Debug, PartialEq)]
struct Param {
    key: String,
    kind: Kind,
    /// As the screens get it.
    json: Value,
    default: Option<Value>,
    optional: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Lane,
    Choice(Vec<String>),
    /// Seconds and other numbers, from and to.
    Number(f64, f64),
    Text,
    Toggle,
    /// A time of the day, `18:45`.
    Time,
    /// Players of a team, each with a song ([`players`]).
    Players,
}

impl Param {
    fn takes(&self, v: &Value) -> bool {
        match &self.kind {
            Kind::Lane => v.as_str().and_then(parse_addr).is_some_and(|a| a.channel != PFL && a.layer.is_some_and(|l| l > 0)),
            Kind::Choice(of) => v.as_str().is_some_and(|s| of.iter().any(|o| o == s)),
            Kind::Number(from, to) => v.as_f64().is_some_and(|n| (*from..=*to).contains(&n)),
            Kind::Text => v.as_str().is_some_and(|s| s.chars().count() <= 500),
            Kind::Toggle => v.is_boolean(),
            Kind::Time => v.as_str().is_some_and(time_of_day),
            Kind::Players => players(v).is_some(),
        }
    }
}

fn time_of_day(s: &str) -> bool {
    let n = |p: &str, most: u32| p.len() == 2 && p.parse::<u32>().is_ok_and(|n| n < most);
    s.is_ascii() && s.split_once(':').is_some_and(|(h, m)| n(h, 24) && n(m, 60))
}

/// A script, read.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    pub id: String,
    pub shipped: bool,
    pub text: String,
    /// What it says of itself, or why it cannot be read.
    about: Result<About, String>,
}

#[derive(Clone, Debug, PartialEq)]
struct About {
    json: Map<String, Value>,
    params: Vec<Param>,
    hands: Option<Hands>,
}

/// The parameters that are a lane's hand-over, for a script that does that: from which lane, to which, how, and over how many
/// seconds or beats.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hands {
    from: String,
    to: String,
    how: String,
    length: String,
    beats: String,
}

impl Script {
    pub fn read(id: &str, text: &str, shipped: bool) -> Script {
        let about = if text.len() > MAX_TEXT { Err(format!("larger than {} kB", MAX_TEXT / 1024)) } else { about(id, text) };
        Script { id: id.into(), shipped, text: text.into(), about }
    }

    /// As `AUTOMATION SCRIPTS` lists it.
    pub fn json(&self) -> Value {
        let mut v = json!({"id": self.id, "shipped": self.shipped});
        let o = v.as_object_mut().expect("an object");
        match &self.about {
            Ok(a) => o.extend(a.json.clone()),
            Err(why) => {
                o.insert("name".into(), self.id.clone().into());
                o.insert("params".into(), json!([]));
                o.insert("error".into(), why.clone().into());
            }
        }
        v
    }

    fn hands(&self) -> Option<&Hands> {
        self.about.as_ref().ok()?.hands.as_ref()
    }

    /// A parameter as it is given, or as the script has it.
    fn value(&self, params: &Map<String, Value>, key: &str) -> Option<Value> {
        params.get(key).cloned().or_else(|| self.about.as_ref().ok()?.params.iter().find(|p| p.key == key)?.default.clone())
    }

    /// The lane that it hands over from with these parameters, and what to.
    fn then(&self, params: &Map<String, Value>) -> Option<(Addr, Then)> {
        let h = self.hands()?;
        let lane = |k: &str| self.value(params, k)?.as_str().and_then(parse_addr);
        let number = |k: &str| self.value(params, k)?.as_f64();
        let how = match self.value(params, &h.how)?.as_str()? {
            "beat" => How::Beat(number(&h.beats)?.round() as u64),
            _ => How::Mix((number(&h.length)? * 1000.0).round() as u64),
        };
        let from = lane(&h.from)?;
        Some((from, Then::new(lane(&h.to)?, how).filter(|t| t.lane != from)?))
    }

    fn lanes(&self) -> Vec<String> {
        let p = self.about.as_ref().map(|a| a.params.as_slice()).unwrap_or_default();
        p.iter().filter(|p| p.kind == Kind::Lane).map(|p| p.key.clone()).collect()
    }

    /// The parameters given are what the script takes.
    fn check(&self, params: &Map<String, Value>) -> Result<(), Message> {
        let a = self.about.as_ref().map_err(|why| msg!("automation.script_unreadable", script = self.id.clone(), why = why.clone()))?;
        if let Some(k) = params.keys().find(|k| !a.params.iter().any(|p| p.key == **k)) {
            return Err(msg!("automation.no_param", param = k.clone()));
        }
        for p in &a.params {
            match params.get(&p.key) {
                Some(v) if p.takes(v) => {}
                None if p.default.is_some() || p.optional => {}
                None => return Err(msg!("automation.param_missing", param = p.key.clone())),
                Some(_) => return Err(msg!("automation.param_wrong", param = p.key.clone())),
            }
        }
        Ok(())
    }
}

/// A text for people: one, or one for each language, `{en = "…", sv = "…"}`.
fn words(v: Option<&Value>, most: usize) -> Option<Value> {
    let ok = |s: &str| !s.trim().is_empty() && s.chars().count() <= most;
    match v? {
        Value::String(s) if ok(s) => Some(s.as_str().into()),
        Value::Object(o) if o.contains_key("en") && o.values().all(|v| v.as_str().is_some_and(ok)) => Some(o.clone().into()),
        _ => None,
    }
}

/// Reads what a script says of itself. Its `run` is not called.
fn about(id: &str, text: &str) -> Result<About, String> {
    let vm = Vm::new().map_err(|e| why(&e))?;
    let t = vm.table(id, text)?;
    if !matches!(t.raw_get::<LuaValue>("run"), Ok(LuaValue::Function(_))) {
        return Err("it has no function run".into());
    }
    let v = from_lua(&LuaValue::Table(t), 0);
    let mut out = Map::new();
    out.insert("name".into(), words(v.get("name"), 60).ok_or("it has no name (1 to 60 characters)")?);
    for (k, most) in [("about", 1000), ("line", 200)] {
        match v.get(k) {
            None => {}
            t => {
                out.insert(k.into(), words(t, most).ok_or(format!("{k} is not a text"))?);
            }
        }
    }
    let none = Map::new();
    let given = match v.get("params") {
        None => &none,
        // an empty table
        Some(Value::Array(a)) if a.is_empty() => &none,
        Some(Value::Object(o)) if o.len() <= 50 => o,
        Some(_) => return Err("params is not a table of named parameters".into()),
    };
    let mut params = Vec::new();
    for (key, p) in given {
        params.push((p["order"].as_f64().unwrap_or(f64::MAX), param(key, p).map_err(|why| format!("params.{key}: {why}"))?));
    }
    // Lua's tables have no order: the one they say, then by name.
    params.sort_by(|(a, x), (b, y)| a.total_cmp(b).then_with(|| x.key.cmp(&y.key)));
    let params: Vec<Param> = params.into_iter().map(|(_, p)| p).collect();
    for p in &params {
        if let Some(k) = p.json["when"].as_object().into_iter().flatten().map(|(k, _)| k).find(|k| !params.iter().any(|o| o.key == **k)) {
            return Err(format!("params.{}: when names {k}, which is no parameter", p.key));
        }
    }
    out.insert("params".into(), params.iter().map(|p| p.json.clone()).collect::<Vec<_>>().into());
    let hands = match v.get("handover") {
        None => None,
        Some(h) => {
            let all: Hands = serde_json::from_value(h.clone()).map_err(|_| "handover names the parameters from, to, how, length and beats")?;
            let is = |k: &str, good: fn(&Kind) -> bool| params.iter().any(|p| p.key == k && good(&p.kind));
            let lane = |k: &Kind| *k == Kind::Lane;
            let how = |k: &Kind| *k == Kind::Choice(vec!["crossfade".into(), "beat".into()]);
            let number = |k: &Kind| matches!(k, Kind::Number(..));
            if ![is(&all.from, lane), is(&all.to, lane), is(&all.how, how), is(&all.length, number), is(&all.beats, number)].iter().all(|x| *x) {
                return Err("handover: from and to are lanes, how is crossfade or beat, length and beats are numbers".into());
            }
            out.insert("handover".into(), h.clone());
            Some(all)
        }
    };
    Ok(About { json: out, params, hands })
}

fn param(key: &str, p: &Value) -> Result<Param, String> {
    let o = p.as_object().ok_or("not a table")?;
    if let Some(k) =
        o.keys().find(|k| !["type", "label", "default", "of", "labels", "min", "max", "when", "order", "optional", "side"].contains(&k.as_str()))
    {
        return Err(format!("{k} is not known"));
    }
    let kind = o.get("type").and_then(Value::as_str).unwrap_or("");
    let number = |k: &str, or: f64| o.get(k).map_or(Some(or), Value::as_f64).ok_or(format!("{k} is not a number"));
    let mut json = json!({"key": key, "type": kind, "label": key});
    let kind = match kind {
        "lane" => Kind::Lane,
        "text" => Kind::Text,
        "toggle" => Kind::Toggle,
        "time" => Kind::Time,
        "players" => {
            // whose line-up has their names
            json["side"] = o.get("side").and_then(Value::as_str).filter(|s| ["home", "away"].contains(s)).ok_or("side is home or away")?.into();
            Kind::Players
        }
        "seconds" | "number" => {
            let (min, max) = if kind == "seconds" { (0.0, 60.0) } else { (-1e6, 1e6) };
            let (min, max) = (number("min", min)?, number("max", max)?);
            if min > max {
                return Err("min is more than max".into());
            }
            (json["min"], json["max"]) = (tidy(min), tidy(max));
            Kind::Number(min, max)
        }
        "choice" => {
            let of = o.get("of").and_then(Value::as_array).filter(|a| (1..=20).contains(&a.len())).ok_or("a choice needs of = {…}")?;
            let of: Vec<String> = of.iter().map(|v| v.as_str().map(String::from)).collect::<Option<_>>().ok_or("of is a list of texts")?;
            let label = |c: &String| match o.get("labels").and_then(|l| l.get(c)) {
                None => Ok(c.as_str().into()),
                l => words(l, 60).ok_or(format!("labels.{c} is not a text")),
            };
            let list = of.iter().map(|c| Ok(json!({"value": c, "label": label(c)?}))).collect::<Result<Vec<_>, String>>()?;
            json["of"] = list.into();
            Kind::Choice(of)
        }
        _ => return Err("type is lane, choice, seconds, number, text, toggle, time or players".into()),
    };
    if let Some(l) = o.get("label") {
        json["label"] = words(Some(l), 60).ok_or("label is not a text")?;
    }
    if let Some(w) = o.get("when") {
        let w = w.as_object().filter(|w| w.len() == 1).ok_or("when is another parameter and its value, {how = \"beat\"}")?;
        json["when"] = w.clone().into();
    }
    let optional = o.get("optional").is_some_and(|v| *v == Value::Bool(true));
    if optional {
        json["optional"] = true.into();
    }
    let p = Param { key: key.into(), kind, json, default: o.get("default").cloned(), optional };
    match p.default.clone() {
        Some(d) if !p.takes(&d) => Err("the default is not a value it takes".into()),
        Some(d) => {
            let mut p = p;
            p.json["default"] = d;
            Ok(p)
        }
        None => Ok(p),
    }
}

/// A number as JSON has it: 4 and not 4.0.
fn tidy(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 1e15 { (n as i64).into() } else { json!(n) }
}

fn from_lua(v: &LuaValue, deep: usize) -> Value {
    match v {
        LuaValue::Boolean(b) => (*b).into(),
        LuaValue::Integer(n) => (*n).into(),
        LuaValue::Number(n) if n.is_finite() => tidy(*n),
        LuaValue::String(s) => s.to_string_lossy().into(),
        LuaValue::Table(t) if deep < 6 => {
            let n = t.raw_len();
            if n > 0 || t.is_empty() {
                (1..=n.min(1000)).map(|i| t.raw_get::<LuaValue>(i).map_or(Value::Null, |v| from_lua(&v, deep + 1))).collect::<Vec<_>>().into()
            } else {
                let pairs = t.pairs::<LuaValue, LuaValue>().filter_map(Result::ok);
                pairs.filter_map(|(k, v)| Some((k.as_string()?.to_string_lossy(), from_lua(&v, deep + 1)))).collect::<Map<_, _>>().into()
            }
        }
        _ => Value::Null,
    }
}

fn to_lua(lua: &Lua, v: &Value) -> mlua::Result<LuaValue> {
    Ok(match v {
        Value::Null => LuaValue::Nil,
        Value::Bool(b) => LuaValue::Boolean(*b),
        Value::Number(n) => n.as_i64().map_or_else(|| LuaValue::Number(n.as_f64().unwrap_or(0.0)), LuaValue::Integer),
        Value::String(s) => LuaValue::String(lua.create_string(s)?),
        Value::Array(a) => {
            let t = lua.create_table()?;
            for (i, v) in a.iter().enumerate() {
                t.raw_set(i + 1, to_lua(lua, v)?)?;
            }
            LuaValue::Table(t)
        }
        Value::Object(o) => {
            let t = lua.create_table()?;
            for (k, v) in o {
                t.raw_set(k.as_str(), to_lua(lua, v)?)?;
            }
            LuaValue::Table(t)
        }
    })
}

/// What went wrong, in one line, without Lua's list of calls.
fn why(e: &mlua::Error) -> String {
    let text = match e {
        mlua::Error::CallbackError { cause, .. } => return why(cause),
        mlua::Error::RuntimeError(s) => s.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::MemoryError(_) => format!("it needs more than {} MB of memory", MEMORY / 1024 / 1024),
        e => e.to_string(),
    };
    text.lines().next().unwrap_or_default().chars().take(300).collect()
}

fn wrong(text: impl Into<String>) -> mlua::Error {
    mlua::Error::RuntimeError(text.into())
}

/// How much of a call is used.
#[derive(Default)]
struct Used {
    steps: AtomicU64,
    over: AtomicBool,
    since: Mutex<Option<Instant>>,
}

impl Used {
    fn begin(&self) {
        self.steps.store(0, Ordering::Relaxed);
        self.over.store(false, Ordering::Relaxed);
        *self.since.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    }

    fn add(&self, n: u64) -> mlua::Result<()> {
        let steps = self.steps.fetch_add(n, Ordering::Relaxed) + n;
        let late = || self.since.lock().unwrap_or_else(|p| p.into_inner()).is_some_and(|s| s.elapsed() > TIME);
        if steps > STEPS || late() {
            self.over.store(true, Ordering::Relaxed);
            return Err(wrong("it did not come to an end"));
        }
        Ok(())
    }
}

/// `ovdj`, where each function is `host.call(name, …)`: that is there only while the engine calls the script.
const PRELUDE: &str = r#"
local host, error = ...
local ovdj = {}
for _, name in ipairs({"on", "after", "log", "send", "state", "play", "stop", "fade", "pause", "resume", "handover", "transition", "arm", "announce", "alert"}) do
  ovdj[name] = function(...)
    local call = host.call
    if not call then error("ovdj." .. name .. " can be used in run, and in what it starts", 2) end
    return call(name, ...)
  end
end
return ovdj
"#;

/// A Lua with nothing in it that reaches out, or that can run long unseen.
struct Vm {
    lua: Lua,
    host: Table,
    used: Arc<Used>,
}

impl Vm {
    fn new() -> mlua::Result<Vm> {
        let lua = Lua::new_with(StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8, LuaOptions::default())?;
        lua.set_memory_limit(MEMORY)?;
        let used = Arc::new(Used::default());
        let u = used.clone();
        lua.set_hook(HookTriggers::new().every_nth_instruction(EVERY), move |_, _| u.add(EVERY.into()).map(|_| VmState::Continue))?;
        let g = lua.globals();
        let host = lua.create_table()?;
        let ovdj: Table = lua.load(PRELUDE).set_name("=ovdj").call((host.clone(), g.get::<Function>("error")?))?;
        let keep = |t: &Table, names: &[&str]| -> mlua::Result<()> {
            let all: Vec<LuaValue> = t.pairs::<LuaValue, LuaValue>().map(|p| p.map(|(k, _)| k)).collect::<mlua::Result<_>>()?;
            for k in all {
                if !k.as_string().is_some_and(|s| names.iter().any(|n| s.as_bytes() == n.as_bytes())) {
                    t.raw_set(k, LuaValue::Nil)?;
                }
            }
            Ok(())
        };
        let own = ["assert", "error", "ipairs", "next", "pairs", "select", "tonumber", "tostring", "type", "string", "table", "math", "utf8"];
        keep(&g, &own)?;
        keep(&g.get("string")?, &["byte", "char", "format", "len", "lower", "reverse", "sub", "upper"])?;
        keep(&g.get("table")?, &["concat", "insert", "remove", "sort", "unpack"])?;
        // Lua's own goes round n times also for an empty text
        let rep = lua.create_function(|lua, (s, n): (LuaString, i64)| {
            let n = n.max(0) as usize;
            if s.as_bytes().len().max(1).saturating_mul(n) > 100_000 {
                return Err(wrong("string.rep: at most 100000 characters"));
            }
            lua.create_string(s.as_bytes().repeat(n))
        })?;
        g.get::<Table>("string")?.raw_set("rep", rep)?;
        g.raw_set("ovdj", ovdj)?;
        Ok(Vm { lua, host, used })
    }

    /// The table that the script's text gives.
    fn table(&self, id: &str, text: &str) -> Result<Table, String> {
        self.used.begin();
        // only text: Lua's own compiled form can break out
        let chunk = self.lua.load(text).set_name(format!("={id}.lua")).set_mode(mlua::chunk::ChunkMode::Text);
        match chunk.eval::<LuaValue>().map_err(|e| why(&e))? {
            LuaValue::Table(t) => Ok(t),
            _ => Err("it does not return a table".into()),
        }
    }
}

/// An instance that is on.
struct Running {
    vm: Vm,
    handlers: Vec<(String, Function)>,
    /// When, what, and what led to it. In the order they were asked for.
    timers: Vec<(u64, Function, Led)>,
    /// When its last commands were sent.
    sent: VecDeque<u64>,
    /// What it tells the operator now (`ovdj.alert`), and how many it has told.
    alerts: Vec<Alert>,
    alerted: u64,
}

/// What a script tells the person at the desk, or the announcer (#414).
struct Alert {
    /// The script's own name for it: said again, it is the same alert.
    key: Option<String>,
    n: u64,
    born: u64,
    text: Value,
    /// The hub's time when it goes away.
    ends: u64,
    /// The screens count down to that.
    counts: bool,
    deck: bool,
    chime: bool,
}

/// Why a call went wrong, and the instances that answered each other, when that is why.
struct Failed {
    why: Message,
    round: Vec<u32>,
}

impl From<Message> for Failed {
    fn from(why: Message) -> Failed {
        Failed { why, round: Vec::new() }
    }
}

/// What a script did, for the log.
#[derive(Clone, Debug, PartialEq)]
enum Did {
    Sent(String),
    /// What is done when the song of this lane ends.
    Armed(Addr, String),
    Refused(String, String),
    Said(String),
    /// What it told, in one text or by language.
    Alerted(Value),
}

/// How a script is called.
#[derive(Clone, Default)]
struct Told {
    /// In `run`: nothing has happened yet, so nothing is sent.
    starting: bool,
    /// The lane whose song is about to end, while that is told.
    ending: Option<Addr>,
    led: Led,
}

/// One call into a script: what `ovdj.…` does meanwhile.
struct Calls<'a> {
    host: &'a mut dyn Host,
    used: &'a Used,
    handlers: Vec<(String, Function)>,
    timers: Vec<(u64, Function, Led)>,
    sent: &'a mut VecDeque<u64>,
    alerts: &'a mut Vec<Alert>,
    alerted: &'a mut u64,
    did: Vec<Did>,
    now: u64,
    id: u32,
    how: Told,
    many: bool,
    /// The instances that answer each other, this one too.
    round: Vec<u32>,
}

/// A number, whole or not.
fn number(v: &LuaValue) -> Option<f64> {
    v.as_number().or(v.as_integer().map(|n| n as f64))
}

/// Seconds, at most an hour, as ms.
fn ms(v: &LuaValue, what: &str) -> mlua::Result<u64> {
    let n = number(v).filter(|n| (0.0..=3600.0).contains(n));
    n.map(|n| (n * 1000.0).round() as u64).ok_or(wrong(format!("{what} is a number of seconds, 0 or more")))
}

fn lane(v: Option<&LuaValue>, what: &str) -> mlua::Result<Addr> {
    let a = v.and_then(LuaValue::as_string).and_then(|s| parse_addr(&s.to_string_lossy()));
    a.filter(|a| a.channel != PFL && a.layer.is_some()).ok_or(wrong(format!("{what} is a lane, such as \"1-20\"")))
}

/// A transition as the scripts have it: its length in seconds.
pub fn in_seconds(mut t: Value) -> Value {
    if let Some(ms) = t.get("length").and_then(Value::as_f64) {
        t["length"] = json!(ms / 1000.0);
    }
    t
}

/// `"cut"`, `"crossfade"`, `"beat"`, or `{kind = "crossfade", length = 4}`, `{kind = "beat", beats = 8, length = 4}`: as OVCP says it.
fn transition(v: &LuaValue, what: &str) -> mlua::Result<String> {
    let bad = || wrong(format!("{what} is \"cut\", \"crossfade\" or \"beat\", or a table such as {{kind = \"crossfade\", length = 4}}"));
    let (kind, t) = match v {
        LuaValue::Table(t) => (t.raw_get::<LuaValue>("kind")?, Some(t)),
        v => (v.clone(), None),
    };
    let get = |k: &str| t.map_or(Ok(LuaValue::Nil), |t| t.raw_get::<LuaValue>(k)).map(|v| Some(v).filter(|v| !v.is_nil()));
    let length = get("length")?.map(|s| ms(&s, &format!("{what}: length"))).transpose()?;
    let beats = get("beats")?.map(|n| number(&n).filter(|n| (1.0..=crate::line::MAX_BEATS as f64).contains(n)).ok_or_else(bad)).transpose()?;
    match kind.as_string().map(|s| s.to_string_lossy()).as_deref() {
        Some("cut") => Ok("CUT".into()),
        Some("crossfade") => Ok(format!("CROSSFADE {}", length.unwrap_or(crate::line::CROSSFADE))),
        Some("beat") => {
            Ok(format!("BEAT {} MIX {}", beats.map_or(crate::line::BEATS, |n| n.round() as u64), length.unwrap_or(crate::line::CROSSFADE)))
        }
        _ => Err(bad()),
    }
}

impl Calls<'_> {
    fn call(&mut self, lua: &Lua, name: &str, args: &[LuaValue]) -> mlua::Result<MultiValue> {
        self.used.add(CALL)?;
        let text = |i: usize, what: &str| {
            args.get(i).and_then(LuaValue::as_string).map(|s| s.to_string_lossy()).ok_or(wrong(format!("ovdj.{name}: {what} is a text")))
        };
        let function = |i: usize| match args.get(i) {
            Some(LuaValue::Function(f)) => Ok(f.clone()),
            _ => Err(wrong(format!("ovdj.{name}: a function is needed"))),
        };
        let option = |i: usize, key: &str| match args.get(i) {
            Some(LuaValue::Table(t)) => t.raw_get::<LuaValue>(key).ok().filter(|v| !v.is_nil()),
            _ => None,
        };
        let line = match name {
            "on" => {
                let event = text(0, "the event")?;
                if !EVENTS.contains(&event.as_str()) {
                    return Err(wrong(format!("ovdj.on: there is no event {event}; there are {}", EVENTS.join(", "))));
                }
                if self.handlers.len() >= MAX_HANDLERS {
                    return Err(wrong(format!("ovdj.on: at most {MAX_HANDLERS}")));
                }
                self.handlers.push((event, function(1)?));
                return Ok(MultiValue::new());
            }
            "after" => {
                let wait = args.first().and_then(number).filter(|n| (0.0..=LONGEST).contains(n));
                let wait = wait.ok_or(wrong("ovdj.after: a number of ms, 0 or more"))?;
                if self.timers.len() >= MAX_TIMERS {
                    return Err(wrong(format!("ovdj.after: at most {MAX_TIMERS} at a time")));
                }
                self.timers.push((self.now + wait as u64, function(1)?, self.how.led.clone()));
                return Ok(MultiValue::new());
            }
            "log" => {
                let words: Vec<String> = args.iter().map(|v| v.to_string()).collect::<mlua::Result<_>>()?;
                self.did.push(Did::Said(words.join(" ").chars().take(500).collect()));
                return Ok(MultiValue::new());
            }
            "state" => {
                self.used.add(CALL * 4)?;
                return Ok(MultiValue::from_iter([to_lua(lua, &self.host.state())?]));
            }
            // the operator and the announcer are told; the same `id` again is the same alert, and without a text it is gone
            "alert" => {
                let bad = |what: &str| wrong(format!("ovdj.alert: {what}"));
                let t = args.first().map(|t| from_lua(t, 0)).filter(Value::is_object).ok_or(bad("a table is needed, such as {text = \"…\"}"))?;
                if let Some(k) = t.as_object().and_then(|o| o.keys().find(|k| !["id", "text", "ends", "deck", "chime"].contains(&k.as_str()))) {
                    return Err(bad(&format!("there is no {k}")));
                }
                let key = match t.get("id") {
                    None => None,
                    Some(k) => Some(k.as_str().filter(|k| !k.is_empty() && k.len() <= 40).ok_or(bad("id is a text of 1 to 40 letters"))?.to_string()),
                };
                let there = self.alerts.iter().position(|a| key.is_some() && a.key == key);
                if t.get("text").is_none() && key.is_some() {
                    there.map(|i| self.alerts.remove(i));
                    return Ok(MultiValue::new());
                }
                let text = words(t.get("text"), 120).ok_or(bad("text is 1 to 120 characters, or {en = …, sv = …}"))?;
                let left = match t.get("ends") {
                    None => None,
                    Some(Value::String(at)) => {
                        let is = |r: std::ops::Range<usize>| at.get(r).and_then(|p| p.parse::<f64>().ok());
                        let time = Some(at).filter(|t| time_of_day(t)).and_then(|_| Some(is(0..2)? * 3600.0 + is(3..5)? * 60.0));
                        let wall = self.host.state()["wall"].as_f64().unwrap_or(0.0);
                        let mut left = time.ok_or(bad("ends is a time such as \"18:45\", or a number of seconds"))? - wall;
                        if left < -43_200.0 {
                            left += 86_400.0; // over midnight
                        }
                        Some(left)
                    }
                    Some(n) => Some(n.as_f64().ok_or(bad("ends is a time such as \"18:45\", or a number of seconds"))?),
                };
                let on = |k: &str| match t.get(k) {
                    None => Ok(false),
                    Some(v) => v.as_bool().ok_or(bad(&format!("{k} is true or false"))),
                };
                let (deck, chime) = (on("deck")?, on("chime")?);
                let left = left.map(|s| s * 1000.0);
                if left.is_some_and(|ms| ms > LONGEST) {
                    return Err(bad("ends is at most a day away"));
                }
                // its time is past: nothing to tell any more
                if left.is_some_and(|ms| ms <= 0.0) {
                    there.map(|i| self.alerts.remove(i));
                    return Ok(MultiValue::new());
                }
                let ends = self.now + left.map_or(ALERT_MS, |ms| ms.round() as u64);
                self.alerts.retain(|a| a.ends > self.now || key.is_some() && a.key == key);
                if let Some(a) = self.alerts.iter_mut().find(|a| key.is_some() && a.key == key) {
                    if a.ends > self.now {
                        (a.text, a.ends, a.counts, a.deck, a.chime) = (text, ends, left.is_some(), deck, chime);
                        return Ok(MultiValue::new());
                    }
                }
                self.alerts.retain(|a| a.ends > self.now);
                if self.alerts.len() >= MAX_ALERTS {
                    return Err(bad(&format!("at most {MAX_ALERTS} at a time")));
                }
                *self.alerted += 1;
                self.did.push(Did::Alerted(text.clone()));
                self.alerts.push(Alert { key, n: *self.alerted, born: self.now, text, ends, counts: left.is_some(), deck, chime });
                return Ok(MultiValue::new());
            }
            "send" => text(0, "the command")?,
            "play" => {
                let mut l = format!("PLAY {}", lane(args.first(), "ovdj.play: the first")?);
                if let Some(c) = option(1, "clip") {
                    let c = c.as_string().map(|s| s.to_string_lossy()).ok_or(wrong("ovdj.play: clip is a song's name"))?;
                    l = format!("{l} {}", quote(&c));
                }
                if option(1, "once").is_some_and(|v| v.as_boolean() != Some(false)) {
                    l += " ONCE";
                }
                for (key, word) in [("from", "SEEK"), ("mix", "MIX")] {
                    if let Some(s) = option(1, key) {
                        l = format!("{l} {word} {}", ms(&s, &format!("ovdj.play: {key}"))?);
                    }
                }
                if let Some(t) = option(1, "transition") {
                    let armed = t.as_string().is_some_and(|s| s.to_string_lossy() == "armed");
                    l = format!("{l} TRANSITION {}", if armed { "ARMED".into() } else { transition(&t, "ovdj.play: transition")? });
                }
                l
            }
            // how the next press goes over, with its length in seconds, as ovdj.arm takes it
            "transition" => {
                let t = self.host.state()["transition"].take();
                return Ok(MultiValue::from_iter([to_lua(lua, &t)?]));
            }
            "arm" => format!("TRANSITION ARM {}", transition(args.first().unwrap_or(&LuaValue::Nil), "ovdj.arm")?),
            "stop" => format!("STOP {}", lane(args.first(), "ovdj.stop: the first")?),
            "fade" => {
                let over = ms(args.get(1).unwrap_or(&LuaValue::Nil), "ovdj.fade: the second")?;
                format!("STOP {} MIX {over}", lane(args.first(), "ovdj.fade: the first")?)
            }
            "pause" | "resume" => format!("{} {}", name.to_uppercase(), lane(args.first(), &format!("ovdj.{name}: the first"))?),
            "handover" => {
                let (from, to) = (lane(args.first(), "ovdj.handover: the first")?, lane(args.get(1), "ovdj.handover: the second")?);
                let length = args.get(3).filter(|v| !v.is_nil());
                let how = args.get(2).filter(|v| !v.is_nil()).map(|v| v.to_string()).transpose()?;
                let how = match how.as_deref() {
                    None | Some("crossfade") => How::Mix(length.map_or(Ok(0), |l| ms(l, "ovdj.handover: the length"))?),
                    Some("beat") => {
                        let n = length.map_or(Some(crate::line::BEATS as f64), number);
                        let n = n.filter(|n| (1.0..=crate::line::MAX_BEATS as f64).contains(n));
                        How::Beat(n.ok_or(wrong(format!("ovdj.handover: 1 to {} beats", crate::line::MAX_BEATS)))?.round() as u64)
                    }
                    Some(_) => return Err(wrong("ovdj.handover: \"crossfade\" or \"beat\"")),
                };
                let line = match how {
                    How::Mix(ms) => format!("PLAY {from} THEN {to} MIX {ms}"),
                    How::Beat(n) => format!("PLAY {from} THEN {to} BEAT {n}"),
                };
                match (self.how.ending.filter(|a| *a == from), Then::new(to, how)) {
                    (Some(from), Some(then)) => return self.arm(lua, from, then, line),
                    _ => line,
                }
            }
            // as the Announce button does it
            "announce" => {
                let on = !matches!(args.first(), Some(LuaValue::Nil | LuaValue::Boolean(false)) | None);
                let mut last = MultiValue::new();
                for bus in self.host.buses() {
                    last = self.send(lua, &format!("MIXER {bus} DUCK {}", if on { "0.2 300" } else { "1.0 800" }))?;
                }
                return Ok(last);
            }
            _ => return Err(wrong(format!("there is no ovdj.{name}"))),
        };
        self.send(lua, &line)
    }

    /// The hand-over of the song that is about to end: it is done when it ends.
    fn arm(&mut self, lua: &Lua, from: Addr, then: Then, line: String) -> mlua::Result<MultiValue> {
        let (ok, said) = match self.host.arm(from, then) {
            Ok(true) => {
                self.did.push(Did::Armed(from, line));
                (true, String::new())
            }
            Ok(false) => (false, "another automation hands this lane over".to_string()),
            Err(said) => {
                self.did.push(Did::Refused(line, said.clone()));
                (false, said)
            }
        };
        Ok(MultiValue::from_iter([LuaValue::Boolean(ok), LuaValue::String(lua.create_string(said)?)]))
    }

    /// Sends a command; gives whether it was taken, and what was answered.
    fn send(&mut self, lua: &Lua, line: &str) -> mlua::Result<MultiValue> {
        if self.how.starting {
            return Err(wrong("nothing can be sent in run: wait for something with ovdj.on"));
        }
        while self.sent.front().is_some_and(|t| t + WHILE <= self.now) {
            self.sent.pop_front();
        }
        if self.sent.len() >= COMMANDS {
            self.many = true;
            return Err(wrong("too many commands"));
        }
        // its own commands led to this one, again and again
        let mut led: Led = self.how.led.iter().filter(|(_, t)| t + ROUNDS > self.now).copied().collect();
        if led.iter().filter(|(id, _)| *id == self.id).count() >= ANSWERS {
            let last = led.iter().rposition(|(id, _)| *id == self.id).unwrap_or(0);
            self.round = led[last..].iter().map(|(id, _)| *id).collect();
            return Err(wrong("answered again and again"));
        }
        led.push((self.id, self.now));
        self.sent.push_back(self.now);
        // one command, whatever is in it
        let line: String = line.chars().take(4000).map(|c| if c.is_control() { ' ' } else { c }).collect();
        let (ok, said) = match self.host.send(&line, &led) {
            Ok(said) => {
                self.did.push(Did::Sent(line));
                (true, said)
            }
            Err(said) => {
                self.did.push(Did::Refused(line, said.clone()));
                (false, said)
            }
        };
        Ok(MultiValue::from_iter([LuaValue::Boolean(ok), LuaValue::String(lua.create_string(said)?)]))
    }
}

impl Running {
    /// A new Lua for `script`, its `run` called with the parameters.
    fn new(script: &Script, params: &Map<String, Value>, host: &mut dyn Host, now: u64) -> (Result<Running, Message>, Vec<Did>) {
        let a = match (script.check(params), &script.about) {
            (Err(e), _) => return (Err(e), Vec::new()),
            (_, Err(why)) => return (Err(why.clone().into()), Vec::new()),
            (_, Ok(a)) => a,
        };
        let mut p: Map<String, Value> = a.params.iter().filter_map(|p| Some((p.key.clone(), p.default.clone()?))).collect();
        p.extend(params.clone());
        let made = || -> Result<(Running, Function, LuaValue), String> {
            let vm = Vm::new().map_err(|e| why(&e))?;
            let t = vm.table(&script.id, &script.text)?;
            let run = t.raw_get::<Function>("run").map_err(|_| "it has no function run".to_string())?;
            let p = to_lua(&vm.lua, &p.into()).map_err(|e| why(&e))?;
            Ok((Running { vm, handlers: Vec::new(), timers: Vec::new(), sent: VecDeque::new(), alerts: Vec::new(), alerted: 0 }, run, p))
        };
        match made() {
            Err(why) => (Err(msg!("automation.failed", why = why)), Vec::new()),
            Ok((mut r, run, p)) => {
                let (done, did) = r.call(0, &run, p, host, now, Told { starting: true, ..Told::default() });
                (done.map(|_| r).map_err(|f| f.why), did)
            }
        }
    }

    /// Calls `f` for the instance `id`.
    fn call(&mut self, id: u32, f: &Function, arg: LuaValue, host: &mut dyn Host, now: u64, how: Told) -> (Result<(), Failed>, Vec<Did>) {
        self.vm.used.begin();
        let calls = RefCell::new(Calls {
            host,
            used: &self.vm.used,
            handlers: std::mem::take(&mut self.handlers),
            timers: std::mem::take(&mut self.timers),
            sent: &mut self.sent,
            alerts: &mut self.alerts,
            alerted: &mut self.alerted,
            did: Vec::new(),
            now,
            id,
            how,
            many: false,
            round: Vec::new(),
        });
        let r = self.vm.lua.scope(|s| {
            let call = s.create_function(|lua, args: MultiValue| {
                let args: Vec<LuaValue> = args.into_iter().collect();
                let name = args.first().and_then(LuaValue::as_string).map(|s| s.to_string_lossy()).unwrap_or_default();
                calls.borrow_mut().call(lua, &name, args.get(1..).unwrap_or_default())
            })?;
            self.vm.host.raw_set("call", call)?;
            f.call::<()>(arg)
        });
        let gone = self.vm.host.raw_set("call", LuaValue::Nil);
        let c = calls.into_inner();
        (self.handlers, self.timers) = (c.handlers, c.timers);
        let r = r.and(gone).map_err(|e| {
            let why = if self.vm.used.over.load(Ordering::Relaxed) {
                msg!("automation.endless")
            } else if c.many {
                msg!("automation.too_many_commands")
            } else {
                msg!("automation.failed", why = why(&e))
            };
            Failed { why, round: c.round }
        });
        (r, c.did)
    }
}

/// An instance, and how it is.
struct Instance {
    id: u32,
    is: Saved,
    /// Why it does not run, though it is on.
    error: Option<Message>,
    /// The error is that a lane is gone: it goes on when the lane is back.
    lane_gone: bool,
    /// When it last sent a command, as the clock on the wall has it.
    fired: Option<String>,
    run: Option<Running>,
}

impl Instance {
    /// A shortcut can run it: it is on, and its script says what that does.
    fn runs(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.handlers.iter().any(|(e, _)| e == RUN))
    }

    fn json(&self) -> Value {
        let mut v = json!({
            "id": self.id, "script": self.is.script, "name": self.is.name, "on": self.is.on && self.error.is_none(),
            "params": self.is.params, "fired": self.fired, "error": null,
        });
        if let Some(e) = &self.error {
            e.put("error", v.as_object_mut().expect("an object"));
        }
        if self.runs() {
            v["runs"] = true.into();
        }
        v
    }
}

/// A refusal: the code, and why.
pub type Refused = (u16, Message);

/// What the hub tells the screens: a line of the log.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry(pub Map<String, Value>);

#[derive(Default)]
pub struct Automation {
    scripts: BTreeMap<String, Script>,
    list: Vec<Instance>,
    log: VecDeque<Entry>,
    /// The lines of the log not told yet.
    news: Vec<Entry>,
    count: u64,
    /// What is done when a lane's song ends: by which instance, and the command.
    armed: BTreeMap<Addr, (u32, String)>,
    /// Instances started or went since [`Automation::changed`].
    changed: bool,
}

impl Automation {
    pub fn new() -> Automation {
        let scripts = SHIPPED.iter().map(|(id, text)| (id.to_string(), Script::read(id, text, true))).collect();
        Automation { scripts, ..Automation::default() }
    }

    /// Nothing is there that anything could happen to.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn scripts(&self) -> impl Iterator<Item = &Script> {
        self.scripts.values()
    }

    pub fn script(&self, id: &str) -> Option<&Script> {
        self.scripts.get(id)
    }

    /// The venue's own scripts as its folder has them now: ID and text. A shipped one's ID stays the shipped one's. Those
    /// instances whose script changed start again. False: nothing is new.
    pub fn own(&mut self, texts: &[(String, String)], host: &mut dyn Host, now: u64, at: &str) -> bool {
        let good = |id: &str| good_id(id) && !self.scripts.get(id).is_some_and(|s| s.shipped);
        let new: BTreeMap<&str, &str> = texts.iter().filter(|(id, _)| good(id)).take(MAX_SCRIPTS).map(|(id, t)| (id.as_str(), t.as_str())).collect();
        let mut changed: BTreeSet<String> = BTreeSet::new();
        self.scripts.retain(|id, s| {
            let stays = s.shipped || new.contains_key(id.as_str());
            if !stays {
                changed.insert(id.clone());
            }
            stays
        });
        for (id, text) in new {
            if self.scripts.get(id).is_none_or(|s| s.text != text) {
                self.scripts.insert(id.into(), Script::read(id, text, false));
                changed.insert(id.into());
            }
        }
        for i in 0..self.list.len() {
            if changed.contains(&self.list[i].is.script) {
                self.start(i, host, now, at);
            }
        }
        !changed.is_empty()
    }

    /// The instances as they are saved. Not the plain hand-overs: the lanes say those (`then`), as before #335.
    pub fn saved(&self) -> Vec<Saved> {
        let hands = self.handing();
        let plain = |i: usize, it: &Instance| it.is.script == HAND_OVER && it.is.name.is_none() && hands.values().any(|h| h.0 == i);
        self.list.iter().enumerate().filter(|(i, it)| !plain(*i, it)).map(|(_, i)| Saved { id: Some(i.id), ..i.is.clone() }).collect()
    }

    pub fn count(&self) -> usize {
        self.list.len()
    }

    /// Each lane's hand-over: the first instance that does it, and what it is.
    fn handing(&self) -> BTreeMap<Addr, (usize, Then)> {
        let mut out = BTreeMap::new();
        for (i, it) in self.list.iter().enumerate().filter(|(_, it)| it.run.is_some()) {
            if let Some((from, then)) = self.scripts.get(&it.is.script).and_then(|s| s.then(&it.is.params)) {
                out.entry(from).or_insert((i, then));
            }
        }
        out
    }

    /// The hand-overs of the lanes.
    pub fn hand_overs(&self) -> BTreeMap<Addr, Then> {
        self.handing().into_iter().map(|(a, (_, t))| (a, t)).collect()
    }

    /// The lane `from` is to hand over so (`LANE SET … THEN`, a file from before #335): its instance is changed, made or taken
    /// away. One of another script is only switched off.
    pub fn hand_over(&mut self, from: Addr, then: Option<Then>, host: &mut dyn Host, now: u64, at: &str) {
        if self.handing().get(&from).map(|h| h.1) == then {
            return;
        }
        let of = |a: &Automation, it: &Instance| {
            let s = a.scripts.get(&it.is.script);
            s.and_then(|s| s.value(&it.is.params, &s.hands()?.from)?.as_str().and_then(parse_addr)) == Some(from)
        };
        let all: Vec<usize> = (0..self.list.len()).filter(|i| of(self, &self.list[*i])).collect();
        let own: Vec<usize> = all.iter().copied().filter(|i| self.list[*i].is.script == HAND_OVER).collect();
        let on = own.iter().copied().find(|i| self.list[*i].is.on);
        let mut keep = then.and(on.or(own.first().copied()));
        for i in all.into_iter().rev() {
            if keep == Some(i) || !self.list[i].is.on {
                continue;
            }
            if self.list[i].is.script == HAND_OVER && self.list[i].is.name.is_none() {
                self.list.remove(i);
                keep = keep.map(|k| if k > i { k - 1 } else { k });
            } else {
                self.list[i].is.on = false;
                self.start(i, host, now, at);
            }
        }
        self.changed = true;
        let Some(then) = then else { return };
        let i = keep.unwrap_or_else(|| {
            let id = self.list.iter().map(|i| i.id).max().unwrap_or(0) + 1;
            let is = Saved { id: None, script: HAND_OVER.into(), name: None, on: true, params: Map::new() };
            self.list.push(Instance { id, is, error: None, lane_gone: false, fired: None, run: None });
            self.list.len() - 1
        });
        let is = &mut self.list[i].is;
        is.on = true;
        let (how, key, n) = match then.how {
            How::Mix(ms) => ("crossfade", "length", tidy(ms as f64 / 1000.0)),
            How::Beat(n) => ("beat", "beats", n.into()),
        };
        for (k, v) in [("from", from.to_string().into()), ("to", then.lane.to_string().into()), ("how", how.into()), (key, n)] {
            is.params.insert(k.into(), v);
        }
        self.start(i, host, now, at);
    }

    /// Lane `gone` was taken away: the plain hand-overs from and to it go too. Other instances wait for it to come back.
    pub fn lane_removed(&mut self, gone: Addr) {
        let lane = gone.to_string();
        let was = self.list.len();
        let names = |it: &Instance| ["from", "to"].iter().any(|k| it.is.params.get(*k).and_then(Value::as_str) == Some(&lane));
        self.list.retain(|it| it.is.script != HAND_OVER || it.is.name.is_some() || !names(it));
        self.changed |= was != self.list.len();
    }

    /// Whether instances started or went since the last time.
    pub fn changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The song of `lane` is about to end: what the scripts say now is done then.
    pub fn ending(&mut self, lane: Addr, body: &Value, host: &mut dyn Host, now: u64, at: &str) {
        self.armed.remove(&lane);
        for i in 0..self.list.len() {
            self.fire_one(i, ENDING, body, &Told { ending: Some(lane), ..Told::default() }, host, now, at);
        }
    }

    /// The song of `lane` ended and handed over, as an instance said.
    pub fn handed(&mut self, lane: Addr, at: &str) {
        let Some((id, line)) = self.armed.remove(&lane) else { return };
        if let Some(i) = self.list.iter().position(|i| i.id == id) {
            self.did(i, (Ok(()), vec![Did::Sent(line)]), at);
        }
    }

    /// Another show's instances in place of these.
    pub fn replace(&mut self, list: &[Saved], host: &mut dyn Host, now: u64, at: &str) {
        self.list = Vec::new();
        self.changed = true;
        let list = &list[..list.len().min(MAX_INSTANCES)];
        for (n, is) in list.iter().enumerate() {
            // the number it had, as long as it is its own; the others get one that nobody has
            let had = is.id.filter(|id| *id > 0 && *id <= MAX_ID && !self.list.iter().any(|i| i.id == *id));
            let free = || (1..).find(|id| !self.list.iter().any(|i| i.id == *id) && !list.iter().any(|s| s.id == Some(*id))).expect("a number");
            let id = had.unwrap_or_else(free);
            self.list.push(Instance { id, is: Saved { id: None, ..is.clone() }, error: None, lane_gone: false, fired: None, run: None });
            self.start(n, host, now, at);
        }
    }

    /// Files have other names now: the instances with their songs have them too.
    pub fn renamed(&mut self, renames: &[(String, String)], host: &mut dyn Host, now: u64, at: &str) {
        for i in 0..self.list.len() {
            if self.list[i].is.follow(|c| renames.iter().find(|(old, _)| old == c).map(|(_, new)| new)) {
                self.start(i, host, now, at);
            }
        }
    }

    /// Every instance, as the screens get them.
    pub fn json(&self) -> Value {
        let mut all: Vec<Value> = self.list.iter().map(Instance::json).collect();
        for (lane, (i, _)) in self.handing() {
            all[i]["handover"] = lane.to_string().into();
        }
        all.into()
    }

    /// The last `n` lines of the log, the oldest first.
    pub fn log(&self, n: usize) -> impl Iterator<Item = &Entry> {
        self.log.iter().skip(self.log.len().saturating_sub(n))
    }

    pub fn news(&mut self) -> Vec<Entry> {
        std::mem::take(&mut self.news)
    }

    fn write(&mut self, i: usize, kind: &str, line: Option<String>, text: Option<Message>, at: &str) {
        let it = &self.list[i];
        self.count += 1;
        let mut m = Map::new();
        for (k, v) in [("n", self.count.into()), ("at", at.into()), ("instance", it.id.into()), ("script", it.is.script.clone().into())] {
            m.insert(k.into(), v);
        }
        m.insert("name".into(), it.is.name.clone().into());
        m.insert("kind".into(), kind.into());
        if let Some(l) = line {
            m.insert("line".into(), l.into());
        }
        if let Some(t) = text {
            t.put("text", &mut m);
        }
        self.log.push_back(Entry(m.clone()));
        if self.log.len() > LOG {
            self.log.pop_front();
        }
        self.news.push(Entry(m));
    }

    /// After a call of instance `i`: what it did goes to the log, and it is off when it failed.
    fn did(&mut self, i: usize, (done, did): (Result<(), Failed>, Vec<Did>), at: &str) {
        for d in did {
            match d {
                Did::Sent(l) => {
                    self.list[i].fired = Some(at.into());
                    self.write(i, "sent", Some(l), None, at);
                }
                Did::Armed(lane, l) => {
                    self.armed.insert(lane, (self.list[i].id, l));
                }
                Did::Refused(l, said) => self.write(i, "refused", Some(l), Some(said.into()), at),
                Did::Said(t) => self.write(i, "said", None, Some(t.into()), at),
                Did::Alerted(t) => {
                    self.list[i].fired = Some(at.into());
                    let plain = t.as_str().or(t["en"].as_str()).unwrap_or_default().to_string();
                    self.write(i, "alert", None, Some(plain.into()), at);
                    // in each language, for the screens
                    if let Some(e) = self.news.last_mut().filter(|_| t.is_object()) {
                        e.0.insert("words".into(), t.clone());
                        if let Some(l) = self.log.back_mut() {
                            l.0.insert("words".into(), t);
                        }
                    }
                }
            }
        }
        let Err(failed) = done else { return };
        if failed.round.is_empty() {
            return self.off(i, failed.why, at);
        }
        // all that answered each other are off, and each says which the others are
        let round: Vec<usize> = (0..self.list.len()).filter(|i| failed.round.contains(&self.list[*i].id)).collect();
        let names: Vec<String> = round.iter().map(|i| self.name(*i)).collect();
        for (n, i) in round.iter().enumerate() {
            let others: Vec<&str> = names.iter().enumerate().filter(|(m, _)| *m != n).map(|(_, s)| s.as_str()).collect();
            let why = match others.is_empty() {
                true => msg!("automation.answers_itself"),
                false => msg!("automation.answers_others", others = others.join(", ")),
            };
            self.off(*i, why, at);
        }
    }

    /// Instance `i` runs no more, though it is on.
    fn off(&mut self, i: usize, why: Message, at: &str) {
        eprintln!("automation: {} ({}) is off: {why}", self.list[i].is.script, self.list[i].id);
        self.list[i].run = None;
        self.list[i].error = Some(why.clone());
        self.write(i, "error", None, Some(why), at);
    }

    /// What instance `i` is called: its own name, its script's when that is the same in every language, or the script's file.
    fn name(&self, i: usize) -> String {
        let is = &self.list[i].is;
        let named = || self.scripts.get(&is.script)?.json()["name"].as_str().map(String::from);
        is.name.clone().or_else(named).unwrap_or_else(|| is.script.clone())
    }

    /// Instance `i` from the beginning, when it is on.
    fn start(&mut self, i: usize, host: &mut dyn Host, now: u64, at: &str) {
        self.changed = true;
        let it = &mut self.list[i];
        (it.run, it.error, it.lane_gone) = (None, None, false);
        if !it.is.on {
            return;
        }
        let Some(script) = self.scripts.get(&it.is.script) else {
            let e = msg!("automation.script_gone", script = it.is.script.clone());
            return self.did(i, (Err(e.into()), Vec::new()), at);
        };
        let state = host.state();
        let gone = script.lanes().iter().filter_map(|k| it.is.params.get(k)?.as_str()).find(|a| state["lanes"].get(*a).is_none()).map(String::from);
        if let Some(lane) = gone {
            it.lane_gone = true;
            return self.did(i, (Err(msg!("automation.lane_gone", lane = lane).into()), Vec::new()), at);
        }
        let (r, did) = Running::new(script, &it.is.params, host, now);
        let done = r.map(|r| self.list[i].run = Some(r));
        self.did(i, (done.map_err(Failed::from), did), at);
    }

    fn at(&self, id: u32) -> Result<usize, Refused> {
        self.list.iter().position(|i| i.id == id).ok_or_else(|| (404, msg!("automation.no_instance", id = id)))
    }

    /// A new instance; gives its JSON.
    pub fn add(&mut self, is: Saved, host: &mut dyn Host, now: u64, at: &str) -> Result<Value, Refused> {
        if self.list.len() >= MAX_INSTANCES {
            return Err((403, msg!("automation.full", most = MAX_INSTANCES)));
        }
        self.good(&is, host)?;
        let id = self.list.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        self.list.push(Instance { id, is, error: None, lane_gone: false, fired: None, run: None });
        self.start(self.list.len() - 1, host, now, at);
        Ok(self.list.last().expect("just added").json())
    }

    /// Its script is there and takes these parameters, and the lanes are there.
    fn good(&self, is: &Saved, host: &mut dyn Host) -> Result<(), Refused> {
        let s = self.scripts.get(&is.script).ok_or_else(|| (404, msg!("automation.script_gone", script = is.script.clone())))?;
        s.check(&is.params).map_err(|e| (403, e))?;
        let state = host.state();
        match s.lanes().iter().filter_map(|k| is.params.get(k)?.as_str()).find(|a| state["lanes"].get(*a).is_none()) {
            Some(lane) => Err((401, msg!("automation.lane_gone", lane = lane))),
            None => Ok(()),
        }
    }

    /// Changes what is given: the parameters named (null: as the script has it), its name (`""`: none), on or off. One that was
    /// on starts again; ON also starts one that failed.
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        id: u32,
        name: Option<&str>,
        on: Option<bool>,
        params: Option<Map<String, Value>>,
        host: &mut dyn Host,
        now: u64,
        at: &str,
    ) -> Result<(), Refused> {
        let i = self.at(id)?;
        let mut is = self.list[i].is.clone();
        if let Some(n) = name {
            is.name = Some(n.to_string()).filter(|n| !n.is_empty());
        }
        is.on = on.unwrap_or(is.on);
        for (k, v) in params.clone().unwrap_or_default() {
            if v.is_null() {
                is.params.remove(&k)
            } else {
                is.params.insert(k, v)
            };
        }
        if params.is_some() {
            self.good(&is, host)?;
        }
        self.list[i].is = is;
        if params.is_some() || on.is_some() {
            self.start(i, host, now, at);
        }
        Ok(())
    }

    /// A shortcut runs it: what it does then is for its script to say, with `ovdj.on("run", …)`.
    pub fn run(&mut self, id: u32, host: &mut dyn Host, now: u64, at: &str) -> Result<(), Refused> {
        let i = self.at(id)?;
        let it = &self.list[i];
        if it.run.is_none() {
            return Err((403, it.error.clone().unwrap_or_else(|| msg!("automation.off", id = id))));
        }
        if !it.runs() {
            return Err((403, msg!("automation.no_run", id = id)));
        }
        self.fire_one(i, RUN, &json!({}), &Told::default(), host, now, at);
        self.list[i].error.clone().map_or(Ok(()), |e| Err((403, e)))
    }

    pub fn remove(&mut self, id: u32) -> Result<(), Refused> {
        let i = self.at(id)?;
        self.list.remove(i);
        self.changed = true;
        Ok(())
    }

    /// The lanes are others: an instance whose lane is gone is off until it is back.
    pub fn lanes_changed(&mut self, host: &mut dyn Host, now: u64, at: &str) {
        let state = host.state();
        for i in 0..self.list.len() {
            let it = &self.list[i];
            let keys = self.scripts.get(&it.is.script).map(Script::lanes).unwrap_or_default();
            let whole = keys.iter().filter_map(|k| it.is.params.get(k)?.as_str()).all(|a| state["lanes"].get(a).is_some());
            if it.is.on && (it.run.is_some() && !whole || it.lane_gone && whole) {
                self.start(i, host, now, at);
            }
        }
    }

    /// Lane `from` is at `to` now: the instances follow it.
    pub fn lane_moved(&mut self, from: Addr, to: Addr, host: &mut dyn Host, now: u64, at: &str) {
        for i in 0..self.list.len() {
            let keys = self.scripts.get(&self.list[i].is.script).map(Script::lanes).unwrap_or_default();
            if self.list[i].is.moved(&keys, from, to) {
                self.start(i, host, now, at);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fire_one(&mut self, i: usize, event: &str, body: &Value, how: &Told, host: &mut dyn Host, now: u64, at: &str) {
        let of = |r: &Running| r.handlers.iter().filter(|(e, _)| e == event).map(|(_, f)| f.clone()).collect::<Vec<_>>();
        for f in self.list[i].run.as_ref().map(of).unwrap_or_default() {
            // one before it may have failed
            let id = self.list[i].id;
            let Some(r) = self.list[i].run.as_mut() else { return };
            let done = match to_lua(&r.vm.lua, body) {
                Ok(arg) => r.call(id, &f, arg, host, now, how.clone()),
                Err(e) => (Err(msg!("automation.failed", why = why(&e)).into()), Vec::new()),
            };
            self.did(i, done, at);
        }
    }

    /// Something happened, by the commands `led`: every instance that listens to it hears it, in their order.
    pub fn fire(&mut self, event: &str, body: &Value, led: Led, host: &mut dyn Host, now: u64, at: &str) {
        let how = Told { led, ..Told::default() };
        for i in 0..self.list.len() {
            self.fire_one(i, event, body, &how, host, now, at);
        }
    }

    /// The alerts there are now, the soonest over first: each by its ID, with when it goes (the hub's time) and whether that is
    /// counted down to. An ID is never used again.
    pub fn alerts(&self, now: u64) -> Vec<(String, u64, bool, Value)> {
        let mut out = Vec::new();
        for i in &self.list {
            for a in i.run.iter().flat_map(|r| &r.alerts).filter(|a| a.ends > now) {
                let id = format!("{}-{}-{}", i.id, a.born, a.n);
                let body = json!({"id": id, "by": i.id, "text": a.text, "deck": a.deck, "chime": a.chime});
                out.push((id, a.ends, a.counts, body));
            }
        }
        out.sort_by_key(|a| a.1);
        out
    }

    /// Whether an `ovdj.after` is over.
    pub fn due(&self, now: u64) -> bool {
        self.list.iter().filter_map(|i| i.run.as_ref()).any(|r| r.timers.iter().any(|t| t.0 <= now))
    }

    /// Calls what `ovdj.after` was given and is due, the earliest first. What those ask for waits for the next time.
    pub fn timers(&mut self, now: u64, host: &mut dyn Host, at: &str) {
        for i in 0..self.list.len() {
            let Some(r) = self.list[i].run.as_mut() else { continue };
            let (mut due, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut r.timers).into_iter().partition(|t| t.0 <= now);
            r.timers = wait;
            due.sort_by_key(|t| t.0);
            let id = self.list[i].id;
            for (_, f, led) in due {
                let Some(r) = self.list[i].run.as_mut() else { break };
                let done = r.call(id, &f, LuaValue::Nil, host, now, Told { led, ..Told::default() });
                self.did(i, done, at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An engine of two lanes that takes every command but `STOP 1-99`.
    #[derive(Default)]
    struct Fake(Vec<String>);

    impl Host for Fake {
        fn send(&mut self, line: &str, _: &Led) -> Result<String, String> {
            self.0.push(line.into());
            if line == "STOP 1-99" { Err("401 STOP ERROR".into()) } else { Ok("yes".into()) }
        }
        fn arm(&mut self, from: Addr, then: Then) -> Result<bool, String> {
            self.0.push(format!("arm {from} {}", then.json()));
            Ok(true)
        }
        fn state(&mut self) -> Value {
            json!({"lanes": {"1-20": {"state": "playing", "left": 2.5}, "1-60": {}}, "score": {"home": 1, "away": 0}})
        }
        fn buses(&self) -> Vec<u32> {
            vec![1, 2]
        }
    }

    fn script(params: &str, run: &str) -> String {
        format!("return {{ name = \"Test\", params = {{{params}}}, run = function(p) {run} end }}")
    }

    /// One instance of a script with this in `run`.
    fn with(run: &str) -> (Automation, Fake) {
        let (mut a, mut f) = (Automation::new(), Fake::default());
        a.own(&[("t".into(), script("", run))], &mut f, 0, "at");
        a.add(Saved { id: None, script: "t".into(), name: None, on: true, params: Map::new() }, &mut f, 0, "at").unwrap();
        (a, f)
    }

    fn pressed(a: &mut Automation, f: &mut Fake, now: u64) {
        a.fire("pressed", &json!({"lane": "1-60"}), Led::new(), f, now, "at");
    }

    fn error(a: &Automation) -> String {
        a.json()[0]["error"].as_str().unwrap_or("").to_string()
    }

    /// Requirements: RP-159.
    #[test]
    fn each_helper_is_one_command() {
        let (mut a, mut f) = with(
            r#"ovdj.on("pressed", function(e)
                ovdj.play(e.lane)
                ovdj.play("1-60", {clip = "goals/a", once = true})
                ovdj.play("1-20", {clip = "pause/a song", from = 1.5, mix = 2})
                ovdj.stop("1-20")
                ovdj.fade("1-20", 3)
                ovdj.pause("1-20")
                ovdj.resume("1-20")
                ovdj.handover("1-60", "1-20", "crossfade", 4)
                ovdj.handover("1-60", "1-20", "beat", 16)
                ovdj.handover("1-60", "1-20", "beat")
                ovdj.handover("1-60", "1-20")
                ovdj.announce(true)
                ovdj.announce(false)
                local ok, why = ovdj.send("STOP 1-99")
                ovdj.log(ok, why, ovdj.state().lanes["1-20"].left)
            end)"#,
        );
        pressed(&mut a, &mut f, 0);
        assert_eq!(error(&a), "");
        assert_eq!(
            f.0,
            [
                "PLAY 1-60",
                "PLAY 1-60 goals/a ONCE",
                "PLAY 1-20 \"pause/a song\" SEEK 1500 MIX 2000",
                "STOP 1-20",
                "STOP 1-20 MIX 3000",
                "PAUSE 1-20",
                "RESUME 1-20",
                "PLAY 1-60 THEN 1-20 MIX 4000",
                "PLAY 1-60 THEN 1-20 BEAT 16",
                "PLAY 1-60 THEN 1-20 BEAT 8",
                "PLAY 1-60 THEN 1-20 MIX 0",
                "MIXER 1 DUCK 0.2 300",
                "MIXER 2 DUCK 0.2 300",
                "MIXER 1 DUCK 1.0 800",
                "MIXER 2 DUCK 1.0 800",
                "STOP 1-99",
            ]
        );
        let last: Vec<Value> = a.log(2).map(|e| json!([e.0["kind"], e.0["text"]])).collect();
        assert_eq!(last, [json!(["refused", "401 STOP ERROR"]), json!(["said", "false 401 STOP ERROR 2.5"])]);
    }

    /// Requirements: RP-174, RP-50.
    #[test]
    fn a_list_of_players_has_numbers_and_songs_and_no_names() {
        let ok = |v: Value| Saved::read(&json!({"script": "goal-song", "params": {"home_players": v}})).is_some();
        assert!(ok(json!([])));
        assert!(ok(json!([{"number": 17, "clip": "goals/a"}, {"number": 0, "clip": "goals/a"}])));
        for bad in [
            json!([{"number": 17, "clip": "goals/a", "name": "Anna"}]),
            json!([{"number": 17, "clip": "goals/a"}, {"number": 17, "clip": "goals/b"}]),
            json!([{"number": 100, "clip": "goals/a"}]),
            json!([{"number": 17, "clip": ""}]),
            json!([{"number": 17}]),
            json!([17]),
            json!({"number": 17, "clip": "goals/a"}),
        ] {
            assert!(!ok(bad.clone()), "{bad}");
        }
        let side = |s: &str| param("p", &json!({"type": "players", "side": s})).is_ok();
        assert!(side("home") && side("away") && !side("both"));
    }

    /// Requirements: RP-160.
    #[test]
    fn a_script_reaches_nothing_but_ovdj() {
        for name in [
            "io",
            "os",
            "require",
            "load",
            "loadstring",
            "loadfile",
            "dofile",
            "debug",
            "package",
            "coroutine",
            "pcall",
            "xpcall",
            "setmetatable",
            "getmetatable",
            "rawset",
            "collectgarbage",
            "_G",
            "print",
            "string.dump",
            "string.find",
            "string.gsub",
            "table.move",
            "(\"\").gmatch",
        ] {
            let (a, _) = with(&format!("if {name} ~= nil then error(\"there\") end"));
            assert_eq!(error(&a), "", "{name}");
        }
        // Lua's compiled form is not read
        assert!(Script::read("x", "\u{1b}Lua", false).json()["error"].is_string());
    }

    /// Requirements: RP-161.
    #[test]
    fn one_that_never_ends_or_fails_is_off_and_the_others_go_on() {
        for (run, why) in [
            ("while true do end", "it did not come to an end, so it was stopped"),
            ("for i = 1, 1e9 do ovdj.state() end", "it did not come to an end, so it was stopped"),
            ("local t = {} for i = 1, 1e9 do t[i] = (\"x\"):rep(100000) .. i end", "it needs more than 4 MB of memory"),
            ("(\"\"):rep(1e15 // 1 | 0)", "string.rep: at most 100000 characters"),
            ("error(\"no such thing\")", "t.lua:1: no such thing"),
            ("nothing.at = 1", "t.lua:1: attempt to index a nil value (global 'nothing')"),
            ("ovdj.play(\"goal\")", "ovdj.play: the first is a lane, such as \"1-20\""),
            ("ovdj.fade(\"1-20\")", "ovdj.fade: the second is a number of seconds, 0 or more"),
        ] {
            let (mut a, mut f) = with(&format!("ovdj.on(\"pressed\", function() {run} end)"));
            a.own(
                &[
                    ("t".into(), a.script("t").unwrap().text.clone()),
                    ("good".into(), script("", "ovdj.on(\"pressed\", function() ovdj.stop(\"1-20\") end)")),
                ],
                &mut f,
                0,
                "at",
            );
            a.add(Saved { id: None, script: "good".into(), name: None, on: true, params: Map::new() }, &mut f, 0, "at").unwrap();
            pressed(&mut a, &mut f, 0);
            assert_eq!(error(&a), why, "{run}");
            assert_eq!((&a.json()[0]["on"], &a.json()[1]["on"]), (&json!(false), &json!(true)));
            assert_eq!(f.0, ["STOP 1-20"], "{run}");
            // it stays off, and is tried again when it is turned on
            pressed(&mut a, &mut f, 0);
            assert_eq!(a.log(100).filter(|e| e.0["kind"] == "error").count(), 1, "{run}");
            a.set(1, None, Some(true), None, &mut f, 0, "at").unwrap();
            assert_eq!(a.json()[0]["on"], true);
        }
    }

    /// Requirements: RP-181.
    #[test]
    fn an_alert_is_there_until_its_time_and_the_same_one_is_said_again() {
        let texts = |a: &Automation, now| a.alerts(now).into_iter().map(|(_, ends, counts, v)| (v["text"].clone(), ends, counts)).collect::<Vec<_>>();
        let (mut a, mut f) = with(
            "ovdj.alert{id = \"x\", text = {en = \"Soon\", sv = \"Snart\"}, ends = 90, deck = true, chime = true}
            ovdj.alert{text = \"Hello\"}
            local n = 0
            ovdj.on(\"pressed\", function()
                n = n + 1
                if n == 1 then ovdj.alert{id = \"x\", text = \"Sooner\", ends = 30} else ovdj.alert{id = \"x\"} end
            end)",
        );
        assert_eq!(texts(&a, 0), [(json!("Hello"), 20_000, false), (json!({"en": "Soon", "sv": "Snart"}), 90_000, true)]);
        let id = a.alerts(0)[1].0.clone();
        assert_eq!(a.alerts(0)[1].3, json!({"id": id, "by": 1, "text": {"en": "Soon", "sv": "Snart"}, "deck": true, "chime": true}));
        pressed(&mut a, &mut f, 25_000);
        assert_eq!(texts(&a, 25_000), [(json!("Sooner"), 55_000, true)]);
        assert_eq!(a.alerts(25_000)[0].0, id, "it is the same one");
        pressed(&mut a, &mut f, 26_000);
        assert!(a.alerts(26_000).is_empty());
        // each is in the log once
        let log: Vec<Value> = a.log(10).filter(|e| e.0["kind"] == "alert").map(|e| json!([e.0["text"], e.0.get("words")])).collect();
        assert_eq!(log, [json!(["Soon", {"en": "Soon", "sv": "Snart"}]), json!(["Hello", null])]);
        // off, it tells nothing
        let (mut a, mut f) = with("ovdj.alert{text = \"Hello\"}");
        a.set(1, None, Some(false), None, &mut f, 0, "at").unwrap();
        assert!(a.alerts(0).is_empty());
        for bad in [
            "1",
            "{}",
            "{text = 1}",
            "{text = \"\"}",
            "{text = \"x\", ends = \"25:00\"}",
            "{text = \"x\", ends = true}",
            "{text = \"x\", deck = 1}",
            "{text = \"x\", colour = \"red\"}",
            "{text = \"x\", ends = 100000}",
            "{id = 5, text = \"x\"}",
        ] {
            assert!(error(&with(&format!("ovdj.alert({bad})")).0).contains("ovdj.alert"), "{bad}");
        }
        let many = with("for i = 1, 6 do ovdj.alert{text = \"x\"} end").0;
        assert!(error(&many).contains("at most 5"));
    }

    /// Requirements: RP-161.
    #[test]
    fn commands_without_end_are_stopped() {
        let (mut a, mut f) = with("ovdj.on(\"pressed\", function() ovdj.stop(\"1-20\") end)");
        for n in 0..COMMANDS as u64 {
            pressed(&mut a, &mut f, n);
        }
        assert_eq!(error(&a), "");
        pressed(&mut a, &mut f, 300);
        assert_eq!(error(&a), "it sent too many commands in a short time, so it was stopped");
        // as many, but over a longer time
        let (mut a, mut f) = with("ovdj.on(\"pressed\", function() ovdj.stop(\"1-20\") end)");
        for n in 0..2 * COMMANDS as u64 {
            pressed(&mut a, &mut f, n * 100);
        }
        assert_eq!(error(&a), "");
    }

    /// Requirements: RP-159.
    #[test]
    fn a_delay_is_called_when_it_is_over() {
        let (mut a, mut f) = with("ovdj.on(\"pressed\", function(e) ovdj.after(500, function() ovdj.stop(e.lane) end) end)");
        pressed(&mut a, &mut f, 1000);
        assert!(!a.due(1499));
        a.timers(1499, &mut f, "at");
        assert!(f.0.is_empty() && a.due(1500));
        a.timers(1500, &mut f, "at");
        assert_eq!(f.0, ["STOP 1-60"]);
        assert!(!a.due(9999), "once");
        // nothing is sent before anything has happened
        assert_eq!(error(&with("ovdj.stop(\"1-20\")").0), "nothing can be sent in run: wait for something with ovdj.on");
        assert!(error(&with("ovdj.on(\"gaol\", function() end)").0).starts_with("ovdj.on: there is no event gaol"));
    }

    /// Requirements: RP-162.
    #[test]
    fn a_script_names_its_parameters() {
        let s = Script::read(
            "x",
            r#"return {
                name = {en = "Hand over", sv = "Lämna över"},
                line = "{from}, {how}",
                params = {
                    from = {type = "lane", order = 1, label = "From"},
                    how = {type = "choice", of = {"crossfade", "beat"}, labels = {beat = "On the beat"}, default = "beat", order = 2},
                    length = {type = "seconds", default = 4, max = 30, when = {how = "crossfade"}, order = 3},
                    at = {type = "time", optional = true},
                },
                run = function(p) end,
            }"#,
            false,
        );
        assert_eq!(
            s.json(),
            json!({
                "id": "x", "shipped": false, "name": {"en": "Hand over", "sv": "Lämna över"}, "line": "{from}, {how}",
                "params": [
                    {"key": "from", "type": "lane", "label": "From"},
                    {"key": "how", "type": "choice", "label": "how", "of": [{"value": "crossfade", "label": "crossfade"}, {"value": "beat", "label": "On the beat"}], "default": "beat"},
                    {"key": "length", "type": "seconds", "label": "length", "min": 0, "max": 30, "when": {"how": "crossfade"}, "default": 4},
                    {"key": "at", "type": "time", "label": "at", "optional": true},
                ],
            })
        );
        let check = |v: Value| s.check(v.as_object().unwrap()).map_err(|e| e.to_string());
        assert_eq!(check(json!({"from": "1-20"})), Ok(()));
        assert_eq!(check(json!({"from": "1-20", "how": "crossfade", "length": 2.5, "at": "18:45"})), Ok(()));
        assert_eq!(check(json!({})), Err("from is not filled in".into()));
        for (k, v) in
            [("from", json!("PFL")), ("from", json!("1")), ("how", json!("cut")), ("length", json!(31)), ("at", json!("24:00")), ("at", json!(5))]
        {
            let mut p = json!({"from": "1-20"});
            p[k] = v;
            assert_eq!(check(p), Err(format!("{k} cannot have that value")));
        }
        assert_eq!(check(json!({"from": "1-20", "to": "1-60"})), Err("the script has no parameter to".into()));
        for (text, why) in [
            ("return 5", "it does not return a table"),
            ("return {name = \"x\"}", "it has no function run"),
            ("return {run = function() end}", "it has no name (1 to 60 characters)"),
            (
                "return {name = \"x\", run = function() end, params = {a = {type = \"colour\"}}}",
                "params.a: type is lane, choice, seconds, number, text, toggle, time or players",
            ),
            (
                "return {name = \"x\", run = function() end, params = {a = {type = \"seconds\", default = \"4\"}}}",
                "params.a: the default is not a value it takes",
            ),
            ("return {name = ", "x.lua:1: unexpected symbol near <eof>"),
            ("while true do end", "it did not come to an end"),
        ] {
            assert!(
                Script::read("x", text, false).json()["error"].as_str().unwrap().ends_with(why),
                "{text}: {}",
                Script::read("x", text, false).json()
            );
        }
    }

    /// Requirements: RP-162.
    #[test]
    fn a_changed_script_starts_again_and_a_script_that_is_gone_is_told() {
        let (mut a, mut f) = with("ovdj.on(\"pressed\", function() ovdj.stop(\"1-20\") end)");
        let new = [("t".to_string(), script("", "ovdj.on(\"pressed\", function() ovdj.pause(\"1-20\") end)"))];
        assert!(a.own(&new, &mut f, 0, "at"));
        assert!(!a.own(&new, &mut f, 0, "at"), "nothing new");
        pressed(&mut a, &mut f, 0);
        assert_eq!(f.0, ["PAUSE 1-20"]);
        a.own(&[], &mut f, 0, "at");
        assert_eq!(error(&a), "the script t is not there");
        a.own(&new, &mut f, 0, "at");
        assert_eq!(error(&a), "");
    }

    #[test]
    fn what_a_file_says_of_an_instance_is_looked_at() {
        let ok = json!({"script": "hand-over", "params": {"from": "1-60", "length": 4}});
        assert_eq!(serde_json::to_value(Saved::read(&ok).unwrap()).unwrap(), ok);
        for bad in [
            json!({"params": {}}),
            json!({"script": "../x", "params": {}}),
            json!({"script": "x", "params": {"a": {"b": 1}}}),
            json!({"script": "x", "more": 1}),
            json!({"script": "x", "name": "\n"}),
        ] {
            assert_eq!(Saved::read(&bad), None, "{bad}");
        }
    }
}
