//! MCP (#318): a language model as one more client, for setting up and planning. Off unless `[mcp]` in `default.toml` says
//! `enabled = true`.
//!
//! It is served over HTTP (MCP's Streamable HTTP) on an address and port of its own, at `/mcp`. A program on the server's own
//! machine is let in as any screen there is. One on another computer shows the token of a paired screen
//! (`Authorization: Bearer …`), also on a kit's open network: a model is not to come in because it is near.
//!
//! The tools have no rules of their own about lanes and songs: each sends the lines a screen would send ([`Visit`]), has the
//! same refusals, and every screen sees what changed. All lines of a tool go in one turn of the hub, so a lane that was
//! still when it was looked at is still when it is changed. What may be sent is listed in [`planning`]: nothing
//! that plays, stops, is heard, or loads another show. A lane that plays is not changed at all.
//!
//! No Spotify data is given to a model: a Spotify song on a lane is only said to be one.
//!
//! A panic would stop the music (`panic = "abort"`), so nothing here unwraps or indexes what came from outside.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode, header, request::Parts};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ServerHandler, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;

use crate::hub::{Hub, Id, Out};
use crate::line::{self, Addr, Command, GameTypeOp, LaneOp, quote};
use crate::server::{Shared, host_ok, origin_ok};
use crate::words::{ICONS, color, streams};

/// The most songs one call adds, and the most one answer lists.
const MOST: usize = 200;
/// A game type file larger than this is not one.
const FILE_MAX: u64 = 4 * 1024 * 1024;
/// What a Spotify song is called to a model.
const SPOTIFY: &str = "(a Spotify song)";

const INSTRUCTIONS: &str = "OV DJ plays the music at hockey games. These tools are for setting up and planning a show, not for running one: \
nothing here plays, stops or is heard, and a lane that plays cannot be changed. \
A bus is a sound group (such as the arena's music, or effects). A lane is a list of songs on a bus, started with one press; \
its address is bus-layer, such as 1-20. Lanes on the same bus take turns, the one with the higher layer over the lower; buses sound together. \
A game type is a file with the lanes of a game and their songs, which the operator loads in OV DJ. \
Songs are named by their path in the music folder: take the names from find_music, never make them up. \
Changes to lanes are seen at once on every screen and have no undo here.";

// ---------- letting in ----------

/// Who asks: a program on the server's own machine, or one with a paired screen's token.
#[derive(Clone)]
enum Who {
    Here,
    Paired(String),
}

/// Serve MCP on `at` until the process ends. `files` is the folder of the game types.
pub async fn serve(s: Shared, at: TcpListener, files: PathBuf) -> std::io::Result<()> {
    let files = Arc::new(files);
    let tools = s.clone();
    // Each request stands alone, for clients of the older versions of MCP too. The host is checked in `let_in`.
    let config = StreamableHttpServerConfig::default().with_legacy_session_mode(false).with_json_response(true).disable_allowed_hosts();
    let service =
        StreamableHttpService::new(move || Ok(Tools { s: tools.clone(), files: files.clone() }), Arc::new(LocalSessionManager::default()), config);
    let app = Router::new().route_service("/mcp", service).layer(axum::middleware::from_fn_with_state(s, let_in));
    axum::serve(at, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await
}

/// Whether a request is for this computer and not from a strange web page (one open here must not reach it, whatever name it has for
/// this computer), and the token it shows.
fn asked(headers: &HeaderMap, s: &Shared) -> (bool, Option<String>) {
    let field = |h| headers.get(h).and_then(|v| v.to_str().ok());
    let host = field(header::HOST);
    let ours = origin_ok(field(header::ORIGIN), host, s.origins(), s.names()) && host_ok(host, s.names());
    let token = field(header::AUTHORIZATION).and_then(|a| a.split_once(' ')).filter(|(k, _)| k.eq_ignore_ascii_case("bearer"));
    (ours, token.map(|(_, t)| t.trim().to_string()))
}

async fn let_in(State(s): State<Shared>, ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>, mut req: Request, next: Next) -> Response {
    let (ours, token) = asked(req.headers(), &s);
    if !ours {
        eprintln!("mcp: {peer} refused: a web page, or a name this computer does not have");
        return (StatusCode::FORBIDDEN, "Not from this page or under this name. Use the computer's address.\n").into_response();
    }
    let who = match token {
        _ if s.trusts(peer.ip()) => Who::Here,
        Some(t) if s.paired(&t).await => Who::Paired(t),
        _ => {
            let why = "Not paired: send the token of a paired screen as Authorization: Bearer (see MCP in the engine's README).\n";
            return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], why).into_response();
        }
    };
    req.extensions_mut().insert(who);
    next.run(req).await
}

// ---------- the lines ----------

/// What a model may send. Anything else is refused here, whatever a tool was written to do.
fn planning(cmd: &Command) -> bool {
    match cmd {
        Command::Info(_) | Command::MediaList | Command::MediaBeats(_) | Command::Cinf(_) | Command::PlanLoad { .. } | Command::PlanClear { .. } => {
            true
        }
        Command::Lane(op) => matches!(op, LaneOp::Add { .. } | LaneOp::Set { .. }),
        Command::GameType(op) => matches!(op, GameTypeOp::Check(_) | GameTypeOp::Get(_)),
        _ => false,
    }
}

/// One turn on the hub as a screen: what is sent here is answered at once, and nothing else comes between.
struct Visit<'a> {
    hub: &'a mut Hub,
    id: Id,
    now: u64,
    out: Out,
}

impl Visit<'_> {
    /// Send a line; the answer's lines after its first, or the refusal in words.
    fn send(&mut self, text: &str) -> Result<Vec<String>, String> {
        match line::parse(text).cmd {
            Ok(cmd) if !planning(&cmd) => return Err("this is not for planning, and is not done over MCP".into()),
            _ => {}
        }
        let mut out = self.hub.line(self.id, text, self.now);
        let mine: Vec<String> = out.lines.extract_if(.., |(id, _)| *id == self.id).map(|(_, l)| l).collect();
        self.out.lines.append(&mut out.lines);
        self.out.audio.append(&mut out.audio);
        self.out.close.append(&mut out.close);
        self.out.jobs.append(&mut out.jobs);
        let mut mine = mine.into_iter();
        let head = mine.next().unwrap_or_default();
        if head.starts_with('2') { Ok(mine.filter(|l| !l.is_empty()).collect()) } else { Err(refusal(&head)) }
    }

    fn json(&mut self, text: &str) -> Result<Value, String> {
        let l = self.send(text)?;
        l.first().and_then(|l| serde_json::from_str(l).ok()).ok_or_else(|| "the engine's answer could not be read".into())
    }

    fn lane(&mut self, addr: Addr) -> Result<Value, String> {
        self.json(&format!("INFO {addr}")).map_err(|e| format!("lane {addr}: {e}"))
    }

    /// The lane, when it may be changed: one that plays, is paused or covered, or is between two songs may not.
    fn still(&mut self, addr: Addr) -> Result<Value, String> {
        let lane = self.lane(addr)?;
        if self.hub.core.playing().contains(&addr) {
            return Err(format!("lane {addr} plays now, and a lane that plays is not changed. Nothing was done: try again when it has stopped"));
        }
        Ok(lane)
    }

    /// Every song named is a file here.
    fn known(&mut self, songs: &[String]) -> Result<(), String> {
        let mut missing = Vec::new();
        for s in songs {
            if streams(s) {
                return Err("Spotify songs are added in OV DJ, not over MCP. Nothing was done".into());
            }
            if self.send(&format!("CINF {}", quote(s))).is_err() {
                missing.push(s.as_str());
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        Err(format!("not in the music folder: {}. Nothing was done: take the names from find_music", missing.join(", ")))
    }
}

/// `403 LANE ERROR why` in words.
fn refusal(head: &str) -> String {
    let mut w = head.splitn(4, ' ');
    let (code, name, _, why) = (w.next().unwrap_or(""), w.next().unwrap_or(""), w.next(), w.next().unwrap_or(""));
    match (code, why) {
        (_, w) if !w.is_empty() => w.to_string(),
        ("401", _) => "there is no such lane or bus".into(),
        ("404", _) => "there is no such song".into(),
        ("503", _) => "this program may only read: it is paired as read only".into(),
        _ => format!("the engine refused it ({code} {name})"),
    }
}

impl Shared {
    /// Run `f` as a screen, in one turn of the hub.
    async fn visit<R>(&self, who: &Who, f: impl FnOnce(&mut Visit) -> Result<R, String>) -> Result<R, String> {
        let mut done = Err("this program is no longer paired with OV DJ".to_string());
        self.act(|hub, now| {
            let id = match who {
                Who::Here => hub.connect(),
                Who::Paired(token) => match hub.connect_paired(token) {
                    Some(id) => id,
                    None => return Out::default(),
                },
            };
            let mut v = Visit { hub, id, now, out: Out::default() };
            done = f(&mut v);
            let Visit { hub, out, .. } = v;
            hub.disconnect(id);
            out
        })
        .await;
        done
    }
}

// ---------- what a show looks like to a model ----------

fn lane_addr(s: &str) -> Result<Addr, String> {
    line::parse_addr(s.trim()).filter(|a| a.layer.is_some()).ok_or_else(|| format!("{s:?} is not a lane: it is bus-layer, such as 1-20"))
}

/// A name for a lane or a file: one line, 1 to 60 characters.
fn named(s: &str) -> Result<&str, String> {
    let s = s.trim();
    if s.is_empty() || s.chars().count() > 60 || s.chars().any(char::is_control) {
        return Err("a name is one line of 1 to 60 characters".into());
    }
    Ok(s)
}

/// The lane's songs in the order of its plan, as `PLAN n` counts them.
fn plan(lane: &Value) -> Vec<Value> {
    let list = |k: &str| lane.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut all: Vec<Value> = list("played").into_iter().rev().collect();
    all.extend(
        ["foreground", "suspended"]
            .iter()
            .filter_map(|k| lane.get(*k))
            .filter(|v| v.is_object() && v.get("preview").is_none() && v.get("once").is_none())
            .cloned(),
    );
    all.extend(lane.get("background").filter(|v| v.is_object()).cloned());
    all.extend(list("waiting"));
    if all.iter().any(|e| e.get("place").is_some()) {
        all.sort_by_key(|e| e.get("place").and_then(Value::as_u64).unwrap_or(u64::MAX));
    }
    all
}

fn clip_of(entry: &Value) -> &str {
    entry.as_str().or_else(|| entry.get("clip").and_then(Value::as_str)).unwrap_or("")
}

fn shown(clip: &str) -> &str {
    if streams(clip) { SPOTIFY } else { clip }
}

fn seconds(v: Option<&Value>) -> Value {
    v.and_then(Value::as_u64).map_or(Value::Null, |ms| json!(ms as f64 / 1000.0))
}

/// The flags of a lane under the names the tools use, those that are on.
fn flags(lane: &Value) -> Vec<&'static str> {
    [("auto", "plays_on"), ("loop", "loops"), ("shuffle", "shuffles"), ("hold", "stop_pauses"), ("resume", "comes_back")]
        .into_iter()
        .filter(|(k, _)| lane.get(*k).and_then(Value::as_bool) == Some(true))
        .map(|(_, n)| n)
        .collect()
}

// ---------- the game types' files ----------

/// The file of a game type of this name, as OV DJ Desktop names it.
fn file_name(name: &str) -> String {
    let safe: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect();
    let one = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = one.trim_matches(|c| c == '.' || c == ' ');
    format!("{}.json", if s.is_empty() { "My game type" } else { s })
}

fn read_game_type(path: &Path) -> Option<Map<String, Value>> {
    if std::fs::metadata(path).ok().filter(|m| m.is_file())?.len() > FILE_MAX {
        return None;
    }
    match serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()? {
        Value::Object(o) if o.get("format").and_then(Value::as_str) == Some("rinkdj-game-type") => Some(o),
        _ => None,
    }
}

/// Every game type in the folder, by file name.
fn game_types(dir: &Path) -> Vec<(PathBuf, Map<String, Value>)> {
    let Ok(files) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut paths: Vec<PathBuf> =
        files.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"))).collect();
    paths.sort();
    paths.into_iter().filter_map(|p| read_game_type(&p).map(|g| (p, g))).collect()
}

/// What is there under the name already: refused without `replace`, and always when it is no game type.
fn to_replace(path: &Path, replace: bool) -> Result<Option<Map<String, Value>>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let old = read_game_type(path).ok_or_else(|| format!("{} is there already and is not a game type: choose another name", path.display()))?;
    if !replace {
        return Err(
            "there is a game type of that name already. Nothing was saved: ask the user before you call again with replace, or choose another name"
                .into(),
        );
    }
    Ok(Some(old))
}

/// Write it. What OV DJ Desktop keeps in the file for itself (`client`) stays, and so does a description when none is given.
fn write_game_type(path: &Path, mut gt: Map<String, Value>, description: Option<&str>, old: Option<Map<String, Value>>) -> Result<(), String> {
    let mut old = old.unwrap_or_default();
    match description.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => drop(gt.insert("description".into(), d.into())),
        None => drop(old.remove("description").map(|d| gt.insert("description".into(), d))),
    }
    if let Some(c) = old.remove("client") {
        gt.insert("client".into(), c);
    }
    let text = serde_json::to_string_pretty(&Value::Object(gt)).map_err(|e| e.to_string())?;
    let dir = path.parent().ok_or("no folder for the game types")?;
    std::fs::create_dir_all(dir)
        .and_then(|_| ovdj_store::write_atomic(path, text.as_bytes(), true))
        .map_err(|e| format!("{} could not be written: {e}", path.display()))
}

// ---------- the tools ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct LaneArg {
    /// The lane's address, bus-layer, such as "1-20" (from show_info).
    lane: String,
}

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Sort {
    Name,
    Length,
    Tempo,
    /// When the file came to the music folder.
    Added,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct FindArg {
    /// Words that must all be in the song's name, title or artist. Leave out for every song.
    #[serde(default)]
    text: Option<String>,
    /// Only songs whose style has this in it, such as "rock".
    #[serde(default)]
    style: Option<String>,
    /// Only songs in this folder of the music folder, such as "goals".
    #[serde(default)]
    folder: Option<String>,
    /// The order; by name when left out. Songs without the value come last.
    #[serde(default)]
    sort: Option<Sort>,
    /// The longest, fastest or newest first (or names from Z to A).
    #[serde(default)]
    descending: bool,
    /// How many to give, at most 200; 50 when left out.
    #[serde(default)]
    limit: Option<usize>,
    /// How many to skip, to read on after an earlier answer.
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddSongsArg {
    /// The lane's address, bus-layer, such as "1-20" (from show_info).
    lane: String,
    /// Song names as find_music gives them, in the order they are to play. At most 200.
    songs: Vec<String>,
    /// The number in the lane the first one gets (1 is first). Left out: after the last song.
    #[serde(default)]
    number: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct RemoveSongArg {
    /// The lane's address, bus-layer, such as "1-20" (from show_info).
    lane: String,
    /// The song's number in the lane, from lane_songs.
    number: usize,
    /// The song's name there, from lane_songs: nothing is removed if another song has that number now.
    song: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct RenameArg {
    /// The lane's address, bus-layer, such as "1-20" (from show_info).
    lane: String,
    /// The new name, 1 to 60 characters.
    name: String,
}

/// How a new lane is.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct NewLane {
    /// The number of the bus it is on (from show_info).
    bus: u32,
    /// Its name, 1 to 60 characters.
    name: String,
    /// The next song starts by itself when one ends. Off: one press, one song.
    #[serde(default)]
    plays_on: bool,
    /// It starts over after its last song.
    #[serde(default)]
    loops: bool,
    /// It plays its songs in a random order.
    #[serde(default)]
    shuffles: bool,
    /// A stop pauses the song, and the next press goes on from there.
    #[serde(default)]
    stop_pauses: bool,
    /// Its song comes back after a lane that covered it. Common for break music.
    #[serde(default)]
    comes_back: bool,
    /// The crossfade between its songs in milliseconds, 0 to 60000. Left out: 2000 when it plays on, else 0.
    #[serde(default)]
    crossfade_ms: Option<u64>,
    /// Its colour, as "#4ad07a".
    #[serde(default)]
    color: Option<String>,
    /// Its icon: music, crowd, mic, puck, net, pause, whistle, bolt, burst, horn, drum, bell, loop, trophy, swap, flag, star or clock.
    #[serde(default)]
    icon: Option<String>,
}

impl NewLane {
    fn look(&self) -> Result<(), String> {
        if let Some(i) = self.icon.as_deref().filter(|i| !ICONS.contains(i)) {
            return Err(format!("there is no icon {i:?}: choose one of {}", ICONS.join(", ")));
        }
        if let Some(c) = self.color.as_deref().filter(|c| color(c).is_none()) {
            return Err(format!("{c:?} is not a colour like #4ad07a"));
        }
        Ok(())
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct GameTypeArg {
    /// The game type's name, from list_game_types.
    name: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct SaveArg {
    /// The game type's name, 1 to 60 characters. The file is named after it.
    name: String,
    /// What it is for, in a sentence or two.
    #[serde(default)]
    description: Option<String>,
    /// Write over a game type of the same name. Only when the user has agreed to it.
    #[serde(default)]
    replace: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct PlannedLane {
    #[serde(flatten)]
    lane: NewLane,
    /// Its songs in the order they play, by their names from find_music.
    #[serde(default)]
    songs: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct MakeArg {
    /// The game type's name, 1 to 60 characters. The file is named after it.
    name: String,
    /// What it is for, in a sentence or two.
    #[serde(default)]
    description: Option<String>,
    /// Every lane of it. On a bus a later lane covers an earlier one, so give break music first and goal songs last.
    lanes: Vec<PlannedLane>,
    /// Write over a game type of the same name. Only when the user has agreed to it.
    #[serde(default)]
    replace: bool,
}

#[derive(Clone)]
struct Tools {
    s: Shared,
    files: Arc<PathBuf>,
}

fn who(p: &Parts) -> Result<Who, String> {
    p.extensions.get::<Who>().cloned().ok_or_else(|| "not let in".into())
}

/// What a tool found, or why it did nothing: both for the model to read.
fn answer(r: Result<Value, String>) -> CallToolResult {
    match r {
        Ok(v) => CallToolResult::structured(v),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(e)]),
    }
}

#[tool_router]
impl Tools {
    #[tool(
        description = "The show as it is now: each bus with its lanes, how each lane plays, how many songs it has and whether it plays; and the alerts the scripts show now, if any. Start here: the other tools take the lane addresses and bus numbers it gives.",
        annotations(title = "Show the buses and lanes", read_only_hint = true, open_world_hint = false)
    )]
    async fn show_info(&self, Extension(p): Extension<Parts>) -> CallToolResult {
        answer(self.info(&p).await)
    }

    #[tool(
        description = "The songs of one lane in order, each with its number, its name in the music folder, its title, which part of it plays, and whether it follows the one before by itself (as part of a mix). Spotify songs are listed without saying which they are.",
        annotations(title = "List a lane's songs", read_only_hint = true, open_world_hint = false)
    )]
    async fn lane_songs(&self, Extension(p): Extension<Parts>, Parameters(a): Parameters<LaneArg>) -> CallToolResult {
        answer(self.songs(&p, a).await)
    }

    #[tool(
        description = "Find songs in the music folder by words, style or folder, with length, style and tempo (beats a minute) where they are known. How loud a song is, is not known here. The song names it gives are what add_songs and make_game_type take.",
        annotations(title = "Search the music folder", read_only_hint = true, open_world_hint = false)
    )]
    async fn find_music(&self, Extension(p): Extension<Parts>, Parameters(a): Parameters<FindArg>) -> CallToolResult {
        answer(self.find(&p, a).await)
    }

    #[tool(
        description = "Add songs from the music folder to a lane that does not play. All of them or, when one is not found, none.",
        annotations(
            title = "Add songs to a lane",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn add_songs(&self, Extension(p): Extension<Parts>, Parameters(a): Parameters<AddSongsArg>) -> CallToolResult {
        answer(self.add(&p, a).await)
    }

    #[tool(
        description = "Take one song out of a lane that does not play. The file stays in the music folder. Numbers after it move down by one: call lane_songs again before removing another.",
        annotations(
            title = "Remove a song from a lane",
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn remove_song(&self, Extension(p): Extension<Parts>, Parameters(a): Parameters<RemoveSongArg>) -> CallToolResult {
        answer(self.remove(&p, a).await)
    }

    #[tool(
        description = "Make a new, empty lane in the show, on top of the others of its bus: it covers them when it plays. Gives its address, for add_songs.",
        annotations(title = "Make a lane", read_only_hint = false, destructive_hint = false, idempotent_hint = false, open_world_hint = false)
    )]
    async fn add_lane(&self, Extension(p): Extension<Parts>, Parameters(a): Parameters<NewLane>) -> CallToolResult {
        answer(self.new_lane(&p, a).await)
    }

    #[tool(
        description = "Give a lane that does not play another name.",
        annotations(title = "Rename a lane", read_only_hint = false, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    async fn rename_lane(&self, Extension(p): Extension<Parts>, Parameters(a): Parameters<RenameArg>) -> CallToolResult {
        answer(self.rename(&p, a).await)
    }

    #[tool(
        description = "The game types saved on the engine's computer, with their descriptions and how many lanes and songs they have.",
        annotations(title = "List the game types", read_only_hint = true, open_world_hint = false)
    )]
    async fn list_game_types(&self) -> CallToolResult {
        let all: Vec<Value> = game_types(&self.files)
            .iter()
            .map(|(_, g)| {
                let lanes = g.get("lanes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
                let songs: usize = lanes.iter().filter_map(|l| l.get("clips")?.as_array().map(Vec::len)).sum();
                json!({"name": g.get("name"), "description": g.get("description"), "lanes": lanes.len(), "songs": songs})
            })
            .collect();
        answer(Ok(json!({"game_types": all, "folder": self.files.display().to_string()})))
    }

    #[tool(
        description = "What a saved game type holds: its lanes, how they play, and their songs.",
        annotations(title = "Read a game type", read_only_hint = true, open_world_hint = false)
    )]
    async fn read_game_type(&self, Parameters(a): Parameters<GameTypeArg>) -> CallToolResult {
        answer(self.game_type(&a.name))
    }

    #[tool(
        description = "Save the lanes and songs of the show as it is now as a game type, to load for another game. It changes nothing in the show. How the desk is laid out is not in it, unless it replaces one that has it.",
        annotations(
            title = "Save the show as a game type",
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn save_game_type(&self, Extension(p): Extension<Parts>, Parameters(a): Parameters<SaveArg>) -> CallToolResult {
        answer(self.save(&p, a).await)
    }

    #[tool(
        description = "Make a new game type from a list of lanes and their songs, and save it. The show stays as it is: the operator loads the game type in OV DJ when it is wanted. To save the present show, use save_game_type.",
        annotations(title = "Make a game type", read_only_hint = false, destructive_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    async fn make_game_type(&self, Extension(p): Extension<Parts>, Parameters(a): Parameters<MakeArg>) -> CallToolResult {
        answer(self.make(&p, a).await)
    }
}

#[tool_handler]
impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        let me = Implementation::new("ovdj", env!("CARGO_PKG_VERSION"));
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(me).with_instructions(INSTRUCTIONS)
    }
}

impl Tools {
    async fn info(&self, p: &Parts) -> Result<Value, String> {
        let (show, playing) = self.s.visit(&who(p)?, |v| Ok((v.json("INFO")?, v.hub.core.playing()))).await?;
        let mut buses = Vec::new();
        for (n, ch) in show.get("channels").and_then(Value::as_object).into_iter().flatten() {
            let mut lanes = Vec::new();
            for (layer, l) in ch.get("layers").and_then(Value::as_object).into_iter().flatten() {
                let addr = format!("{n}-{layer}");
                let plays = playing.iter().any(|a| a.to_string() == addr);
                lanes.push(json!({"lane": addr, "name": l.get("name"), "songs": plan(l).len(), "plays_now": plays, "is_set_to": flags(l), "crossfade_ms": l.get("mix")}));
            }
            let name = ch.get("name").and_then(Value::as_str).map_or_else(|| format!("Bus {n}"), String::from);
            buses.push(json!({"bus": n.parse::<u32>().ok(), "name": name, "lanes": lanes}));
        }
        let mut out = json!({"buses": buses});
        if let Some(a) = show.get("alerts") {
            out["alerts"] = a.clone();
        }
        Ok(out)
    }

    async fn songs(&self, p: &Parts, a: LaneArg) -> Result<Value, String> {
        let addr = lane_addr(&a.lane)?;
        self.s
            .visit(&who(p)?, |v| {
                let lane = v.lane(addr)?;
                let mut songs = Vec::new();
                for (i, e) in plan(&lane).iter().enumerate() {
                    let clip = clip_of(e);
                    let mut s = json!({"number": i + 1, "song": shown(clip)});
                    if !streams(clip) {
                        match v.json(&format!("CINF {}", quote(clip))) {
                            Ok(c) => {
                                s["title"] = c.get("title").cloned().unwrap_or_default();
                                s["artist"] = c.get("artist").cloned().unwrap_or_default();
                                s["length_s"] = seconds(c.get("length"));
                            }
                            Err(_) => s["missing"] = "the file is not in the music folder".into(),
                        }
                    }
                    if e.get("end").is_some_and(|x| x.is_u64()) || e.get("seek").and_then(Value::as_u64).is_some_and(|x| x > 0) {
                        s["plays_from_s"] = seconds(e.get("seek"));
                        s["plays_to_s"] = seconds(e.get("end"));
                    }
                    if e.get("auto").and_then(Value::as_bool) == Some(true) {
                        s["follows_by_itself"] = true.into();
                    }
                    songs.push(s);
                }
                let plays = v.hub.core.playing().contains(&addr);
                Ok(json!({"lane": addr.to_string(), "name": lane.get("name"), "plays_now": plays, "songs": songs}))
            })
            .await
    }

    async fn find(&self, p: &Parts, a: FindArg) -> Result<Value, String> {
        let lines = self.s.visit(&who(p)?, |v| v.send("MEDIA LIST")).await?;
        let low = |s: &Option<String>| s.as_deref().unwrap_or("").trim().to_lowercase();
        let (text, style, folder) = (low(&a.text), low(&a.style), low(&a.folder));
        let folder = folder.trim_matches('/');
        let has = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_lowercase();
        let mut all: Vec<Value> = lines.iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect();
        all.retain(|c| {
            let clip = has(c, "clip");
            let words = format!("{clip} {} {}", has(c, "title"), has(c, "artist"));
            !clip.is_empty()
                && !streams(&clip)
                && c.get("away").is_none()
                && text.split_whitespace().all(|w| words.contains(w))
                && has(c, "style").contains(&style)
                && (folder.is_empty() || clip.strip_prefix(folder).is_some_and(|r| r.starts_with('/')))
        });
        let key = match a.sort {
            None | Some(Sort::Name) => None,
            Some(Sort::Length) => Some("length"),
            Some(Sort::Tempo) => Some("tempo"),
            Some(Sort::Added) => Some("added"),
        };
        match key {
            // The list comes by name.
            None if a.descending => all.reverse(),
            None => {}
            Some(k) => all.sort_by_key(|c| match c.get(k).and_then(Value::as_u64).filter(|n| *n > 0) {
                Some(n) if a.descending => (0, u64::MAX - n),
                Some(n) => (0, n),
                None => (1, 0),
            }),
        }
        let found = all.len();
        let songs: Vec<Value> = all
            .iter()
            .skip(a.offset)
            .take(a.limit.unwrap_or(50).clamp(1, MOST))
            .map(|c| {
                let mut s = json!({"song": c.get("clip"), "title": c.get("title"), "artist": c.get("artist"), "length_s": seconds(c.get("length"))});
                for k in ["style", "tempo"] {
                    if let Some(x) = c.get(k) {
                        s[k] = x.clone();
                    }
                }
                s
            })
            .collect();
        Ok(json!({"found": found, "offset": a.offset, "songs": songs}))
    }

    async fn add(&self, p: &Parts, a: AddSongsArg) -> Result<Value, String> {
        let addr = lane_addr(&a.lane)?;
        if a.songs.is_empty() || a.songs.len() > MOST {
            return Err(format!("give 1 to {MOST} songs at a time"));
        }
        self.s
            .visit(&who(p)?, |v| {
                let songs = plan(&v.still(addr)?);
                let there = songs.len();
                let first = a.number.unwrap_or(there + 1);
                if first < 1 || first > there + 1 {
                    return Err(format!("the lane has {there} songs: a number is 1 to {}. Nothing was done", there + 1));
                }
                v.known(&a.songs)?;
                // Into a crossfade over a cut: the two have their cut again, and the second fades in over what comes between (#341).
                if let Some((over, sooner)) = songs.get(first - 1).and_then(past).filter(|_| first > 1) {
                    v.send(&again(addr, &songs[first - 2], first - 1, true, (over, 0)))?;
                    v.send(&again(addr, &songs[first - 1], first, true, (0, sooner)))?;
                }
                for (i, s) in a.songs.iter().enumerate() {
                    v.send(&format!("LOADBG {addr} {} PLAN {}", quote(s), first + i))
                        .map_err(|e| format!("{i} of {} songs were added, then: {e}", a.songs.len()))?;
                }
                eprintln!("mcp: {} songs added to {addr}", a.songs.len());
                Ok(json!({"lane": addr.to_string(), "added": a.songs.len(), "first_number": first, "songs_now": there + a.songs.len()}))
            })
            .await
    }

    async fn remove(&self, p: &Parts, a: RemoveSongArg) -> Result<Value, String> {
        let addr = lane_addr(&a.lane)?;
        self.s
            .visit(&who(p)?, |v| {
                let songs = plan(&v.still(addr)?);
                let there =
                    a.number.checked_sub(1).and_then(|i| songs.get(i)).ok_or(format!("the lane has no song {}: it has {}", a.number, songs.len()))?;
                if shown(clip_of(there)) != a.song {
                    return Err(format!(
                        "song {} is {}, not {}. Nothing was removed: call lane_songs again",
                        a.number,
                        shown(clip_of(there)),
                        a.song
                    ));
                }
                // Crossfades over a cut, before and after it: the songs that stay have their cuts again (#341).
                let gone = past(there).map(|(over, _)| (a.number - 1, over));
                if let Some((n, over)) = gone.filter(|(n, over)| *n > 0 && *over > 0) {
                    v.send(&again(addr, &songs[n - 1], n, true, (over, 0)))?;
                }
                v.send(&format!("CLEAR {addr} PLAN {}", a.number))?;
                // The first of a mix is gone: the one after it waits for a press, or it would follow the mix before.
                let joined = |e: &Value| e.get("auto").and_then(Value::as_bool) == Some(true);
                if let Some(next) = songs.get(a.number).filter(|n| joined(n) && (!joined(there) || past(n).is_some())) {
                    v.send(&again(addr, next, a.number, joined(there), (0, past(next).map_or(0, |(_, sooner)| sooner))))?;
                }
                eprintln!("mcp: song {} removed from {addr}", a.number);
                Ok(json!({"lane": addr.to_string(), "removed": a.song, "songs_now": songs.len() - 1}))
            })
            .await
    }

    async fn new_lane(&self, p: &Parts, a: NewLane) -> Result<Value, String> {
        let name = named(&a.name)?;
        a.look()?;
        self.s
            .visit(&who(p)?, |v| {
                let show = v.json("INFO")?;
                let bus = show.get("channels").and_then(|c| c.get(a.bus.to_string())).ok_or(format!("there is no bus {}: see show_info", a.bus))?;
                // As the desk does: ten over the highest.
                let top = bus.get("layers").and_then(Value::as_object).into_iter().flatten().filter_map(|(n, _)| n.parse::<u32>().ok()).max();
                let addr = Addr { channel: a.bus, layer: Some(top.unwrap_or(0).checked_add(10).ok_or("the bus has no room for another lane")?) };
                let on = |b: bool| if b { "ON" } else { "OFF" };
                let mut c = format!("LANE ADD {addr} {} RESUME {} AUTO {}", quote(name), on(a.comes_back), on(a.plays_on));
                if let Some(ms) = a.crossfade_ms {
                    c += &format!(" MIX {ms}");
                }
                c += &format!(" LOOP {} SHUFFLE {} HOLD {}", on(a.loops), on(a.shuffles), on(a.stop_pauses));
                for (k, x) in [("COLOR", &a.color), ("ICON", &a.icon)] {
                    if let Some(x) = x {
                        c += &format!(" {k} {}", quote(x));
                    }
                }
                v.send(&c)?;
                eprintln!("mcp: lane {addr} made");
                Ok(json!({"lane": addr.to_string(), "name": name}))
            })
            .await
    }

    async fn rename(&self, p: &Parts, a: RenameArg) -> Result<Value, String> {
        let (addr, name) = (lane_addr(&a.lane)?, named(&a.name)?);
        self.s
            .visit(&who(p)?, |v| {
                let was = v.still(addr)?.get("name").cloned();
                v.send(&format!("LANE SET {addr} NAME {}", quote(name)))?;
                eprintln!("mcp: lane {addr} renamed");
                Ok(json!({"lane": addr.to_string(), "name": name, "was": was}))
            })
            .await
    }

    fn game_type(&self, name: &str) -> Result<Value, String> {
        let all = game_types(&self.files);
        let g = all.iter().map(|(_, g)| g).find(|g| g.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name.trim())));
        let g = g.ok_or_else(|| format!("there is no game type {name:?}: see list_game_types"))?;
        let lane = |l: &Value| {
            let songs: Vec<&str> = l.get("clips").and_then(Value::as_array).into_iter().flatten().map(|c| shown(clip_of(c))).collect();
            json!({"lane": l.get("lane"), "name": l.get("name"), "is_set_to": flags(l), "crossfade_ms": l.get("mix"), "songs": songs})
        };
        let lanes: Vec<Value> = g.get("lanes").and_then(Value::as_array).into_iter().flatten().map(lane).collect();
        Ok(json!({"name": g.get("name"), "description": g.get("description"), "lanes": lanes}))
    }

    async fn save(&self, p: &Parts, a: SaveArg) -> Result<Value, String> {
        let who = who(p)?;
        let name = named(&a.name)?;
        let path = self.files.join(file_name(name));
        let gt = self
            .s
            .visit(&who, |v| {
                v.may_change()?;
                v.json(&format!("GAMETYPE GET {}", quote(name)))
            })
            .await?;
        self.write(name, &path, gt, a.description.as_deref(), a.replace)
    }

    async fn make(&self, p: &Parts, a: MakeArg) -> Result<Value, String> {
        let who = who(p)?;
        let name = named(&a.name)?;
        if a.lanes.is_empty() {
            return Err("a game type needs at least one lane".into());
        }
        let mut lanes = Vec::new();
        let mut top = std::collections::HashMap::<u32, u32>::new();
        for l in &a.lanes {
            let n = &l.lane;
            let lane_name = named(&n.name)?;
            n.look().map_err(|e| format!("{lane_name}: {e}"))?;
            let layer = top.entry(n.bus).or_insert(0);
            *layer += 10;
            let mut o = json!({"lane": format!("{}-{layer}", n.bus), "name": lane_name, "resume": n.comes_back, "auto": n.plays_on, "loop": n.loops, "clips": l.songs});
            for (k, on) in [("shuffle", n.shuffles), ("hold", n.stop_pauses)] {
                if on {
                    o[k] = true.into();
                }
            }
            if let Some(ms) = n.crossfade_ms {
                o["mix"] = ms.into();
            }
            for (k, x) in [("color", &n.color), ("icon", &n.icon)] {
                if let Some(x) = x {
                    o[k] = x.as_str().into();
                }
            }
            lanes.push(o);
        }
        let gt = json!({"format": "rinkdj-game-type", "version": 1, "name": name, "lanes": lanes});
        let songs: Vec<String> = a.lanes.iter().flat_map(|l| l.songs.iter().cloned()).collect();
        self.s
            .visit(&who, |v| {
                v.may_change()?;
                v.known(&songs)?;
                // The engine's own word on whether it can be loaded.
                v.send(&format!("GAMETYPE CHECK {gt}")).map(|_| ())
            })
            .await?;
        self.write(name, &self.files.join(file_name(name)), gt, a.description.as_deref(), a.replace)
    }

    fn write(&self, name: &str, path: &Path, gt: Value, description: Option<&str>, replace: bool) -> Result<Value, String> {
        let old = to_replace(path, replace)?;
        let replaced = old.is_some();
        let Value::Object(gt) = gt else { return Err("the engine gave no game type".into()) };
        let lanes = gt.get("lanes").and_then(Value::as_array).map_or(0, Vec::len);
        write_game_type(path, gt, description, old)?;
        eprintln!("mcp: game type saved: {}", path.display());
        Ok(json!({"name": name, "lanes": lanes, "file": path.display().to_string(), "replaced": replaced}))
    }
}

impl Visit<'_> {
    /// Files are written by the tools themselves, so one that may only read is refused here.
    fn may_change(&self) -> Result<(), String> {
        if self.hub.allowed(self.id, "LANE ADD 1-10 x") { Ok(()) } else { Err(refusal("503 GAMETYPE FAILED")) }
    }
}

/// How far the crossfade into a song reaches past the cut it lies over (#341): in the song before, and in this one.
fn past(e: &Value) -> Option<(u64, u64)> {
    serde_json::from_value(e.get("past")?.clone()).ok()
}

/// The `n`-th song again as it is, with `less` of its end and `later` its start (a cut put back). `joined`: it follows the one
/// before as it did, else it is started by a press.
fn again(addr: Addr, e: &Value, n: usize, joined: bool, (less, later): (u64, u64)) -> String {
    let ms = |k: &str| e.get(k).and_then(Value::as_u64);
    let mut c = format!("LOADBG {addr} {}", quote(clip_of(e)));
    if let Some(end) = ms("end") {
        let seek = ms("seek").unwrap_or(0) + later;
        c += &format!(" SEEK {seek} LENGTH {}", end.saturating_sub(less).saturating_sub(seek).max(1));
    }
    if joined && e.get("auto").and_then(Value::as_bool) == Some(true) {
        c += " AUTO";
        if let Some(d) = ms("delay") {
            c += &format!(" DELAY {d}");
        } else if let Some(m) = ms("mix").filter(|m| *m > 0) {
            c += &format!(" MIX {m}");
            // One before this song is not touched by what is done to its end.
            if let Some((over, sooner)) = past(e).filter(|_| later == 0 && less > 0) {
                c += &format!(" PAST {over} {sooner}");
            }
        }
    }
    if let Some(f) = ms("fade") {
        c += &format!(" FADE {f}");
    }
    c + &format!(" PLAN {n} REPLACE")
}

// ---------- where the game types are ----------

/// The folder of the game types: the one set, else OV DJ Desktop's (`OV DJ` in the user's documents) when it is there, else one
/// in the engine's own data. Desktop's is not made here: Desktop makes it, with the game types it comes with.
pub fn folder(set: Option<&Path>, data: &Path) -> PathBuf {
    set.map(Path::to_path_buf).or_else(|| documents().map(|d| d.join("OV DJ")).filter(|d| d.is_dir())).unwrap_or_else(|| data.join("gametypes"))
}

fn documents() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        return var("USERPROFILE").map(|h| h.join("Documents"));
    }
    let home = var("HOME")?;
    let dirs = std::fs::read_to_string(var("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("user-dirs.dirs")).unwrap_or_default();
    Some(documents_in(&dirs, &home).unwrap_or_else(|| home.join("Documents")))
}

/// `XDG_DOCUMENTS_DIR="$HOME/Dokument"`, from user-dirs.dirs.
fn documents_in(dirs: &str, home: &Path) -> Option<PathBuf> {
    let v = dirs.lines().find_map(|l| l.trim().strip_prefix("XDG_DOCUMENTS_DIR="))?.trim().trim_matches('"');
    match v.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
        None => v.starts_with('/').then(|| v.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn may(l: &str) -> bool {
        planning(&line::parse(l).cmd.unwrap_or_else(|_| panic!("{l} is a command")))
    }

    /// Requirements: RP-168.
    #[test]
    fn a_cut_is_put_back() {
        let at = line::parse_addr("1-60").unwrap();
        let (a, b) = (
            json!({"clip": "goals/a", "seek": 5000, "end": 31000, "auto": true, "mix": 2000, "past": [500, 1500]}),
            json!({"clip": "goals/a", "seek": 29000, "end": 60000, "auto": true, "mix": 2000, "past": [1000, 1000], "fade": 900}),
        );
        assert_eq!(past(&b), Some((1000, 1000)));
        assert_eq!(past(&json!({"clip": "goals/a", "auto": true, "mix": 2000})), None);
        // The first ends at the cut, and its own crossfade is as it was.
        assert_eq!(again(at, &a, 1, true, (1000, 0)), "LOADBG 1-60 goals/a SEEK 5000 LENGTH 25000 AUTO MIX 2000 PAST 500 1500 PLAN 1 REPLACE");
        // The second starts there, after a press or still faded in.
        assert_eq!(again(at, &b, 2, false, (0, 1000)), "LOADBG 1-60 goals/a SEEK 30000 LENGTH 30000 FADE 900 PLAN 2 REPLACE");
        assert_eq!(again(at, &b, 3, true, (0, 1000)), "LOADBG 1-60 goals/a SEEK 30000 LENGTH 30000 AUTO MIX 2000 FADE 900 PLAN 3 REPLACE");
    }

    /// Requirements: RP-157.
    #[test]
    fn only_planning_can_be_sent() {
        for l in [
            "INFO",
            "INFO 1-20",
            "MEDIA LIST",
            "CINF goals/a",
            "LANE ADD 1-20 x",
            "LANE SET 1-20 NAME x",
            "LOADBG 1-20 goals/a PLAN 1",
            "CLEAR 1-20 PLAN 1",
            "GAMETYPE GET",
            "GAMETYPE CHECK {}",
        ] {
            assert!(may(l), "{l}");
        }
        for l in [
            "PLAY 1-20",
            "PLAY 1-20 goals/a PREVIEW",
            "PLAY PFL goals/a",
            "PLAY 1-20 THEN",
            "STOP 1-20",
            "PAUSE 1-20",
            "RESUME 1-20",
            "CLEAR 1-20",
            "CLEAR 1-20 1",
            "LOADBG 1-20 goals/a",
            "LOADBG 1-20 goals/a REPLACE",
            "CUE 1-20 1",
            "CALL 1-20 SEEK 1",
            "LANE REMOVE 1-20",
            "LANE MOVE 1-20 1-30",
            "MIXER 1 MASTERVOLUME 0",
            "MIXER 1 DUCK 0",
            "GAMETYPE LOAD {}",
            "SESSION RESTART",
            "SESSION LOAD x",
            "SESSION PRIVATE ON",
            "MATCH SET HOME 1",
            "PLAYLOG",
            "PAIR",
            "UNPAIR x",
            "ADMIN x ON",
            "STREAMING TRACKS",
        ] {
            assert!(!may(l), "{l}");
        }
    }

    /// Requirements: RP-157.
    #[test]
    fn a_game_types_file_is_named_as_the_desk_names_it() {
        assert_eq!(file_name("F14 at home"), "F14 at home.json");
        assert_eq!(file_name("../../etc/passwd"), "etc passwd.json");
        assert_eq!(file_name(" a:b  \"c\". "), "a b c.json");
        assert_eq!(file_name("..."), "My game type.json");
    }

    /// Requirements: RP-157.
    #[test]
    fn the_documents_folder_has_its_name_in_the_users_language() {
        let home = Path::new("/home/op");
        assert_eq!(documents_in("# x\nXDG_DOCUMENTS_DIR=\"$HOME/Dokument\"\n", home), Some("/home/op/Dokument".into()));
        assert_eq!(documents_in("XDG_DOCUMENTS_DIR=\"/data/docs\"\n", home), Some("/data/docs".into()));
        assert_eq!(documents_in("XDG_MUSIC_DIR=\"$HOME/Musik\"\n", home), None);
    }

    /// Requirements: RP-157.
    #[test]
    fn a_shuffled_lanes_songs_are_in_the_order_of_its_plan() {
        let lane = json!({"played": [{"clip": "b", "place": 2}], "background": {"clip": "c", "place": 3}, "waiting": [{"clip": "a", "place": 1}]});
        assert_eq!(plan(&lane).iter().map(clip_of).collect::<Vec<_>>(), ["a", "b", "c"]);
        let lane = json!({"played": [{"clip": "b"}, {"clip": "a"}], "foreground": null, "background": {"clip": "c"}, "waiting": [{"clip": "d"}]});
        assert_eq!(plan(&lane).iter().map(clip_of).collect::<Vec<_>>(), ["a", "b", "c", "d"], "played is the newest first");
    }
}
