//! Why a command was refused, in words for people (#372).
//!
//! The core answers with a code. A refused command has changed nothing, so its reason can be read afterwards from the command and the
//! state: here, in one place. Nothing is found for a few that no person meets, and then the code stands alone, as before.

use ovdj_names::{Message, msg};

use crate::core::{Core, streams};
use crate::line::{Addr, Command, GAIN_MAX, GAIN_MIN, LaneOp, MatchOp, OutputOp, PFL, SessionOp, StreamingOp, VenueOp, name_ok};
use crate::words::MAX_MIX;

/// The lanes a command names.
fn lanes(cmd: &Command) -> Vec<Addr> {
    match cmd {
        Command::LoadBg { addr, .. }
        | Command::PlanLoad { addr, .. }
        | Command::Play { addr, .. }
        | Command::Try { addr, .. }
        | Command::Start { addr, .. }
        | Command::EndPoint { addr, .. }
        | Command::Shuffle(addr)
        | Command::Cue { addr, .. }
        | Command::PlanClear { addr, .. }
        | Command::Pause(addr)
        | Command::Resume(addr)
        | Command::Seek { addr, .. }
        | Command::Stop { addr, .. }
        | Command::Clear(addr, _)
        | Command::Mixer { addr, .. }
        | Command::Pfl { addr, .. }
        | Command::Info(Some(addr)) => vec![*addr],
        Command::Move { addr, into, .. } | Command::PlanMove { addr, into, .. } => [Some(*addr), *into].into_iter().flatten().collect(),
        Command::HandOver(addr, then) => [Some(*addr), then.map(|t| t.lane)].into_iter().flatten().collect(),
        Command::Listen { lane, .. } => lane.iter().copied().collect(),
        Command::Output { channel, .. }
        | Command::Loudness { channel, .. }
        | Command::Curve { channel, .. }
        | Command::MuteChannel { channel, .. }
        | Command::Lane(LaneOp::List(Some(channel))) => vec![Addr { channel: *channel, layer: None }],
        Command::Lane(LaneOp::Remove(a)) => vec![*a],
        // the place it goes to has no lane, and is to have a channel
        Command::Lane(LaneOp::Move(from, to)) => vec![*from, Addr { layer: None, ..*to }],
        Command::Lane(LaneOp::Add { addr, look, .. }) => {
            let more = look.then.flatten().map(|t| t.lane).into_iter().chain(look.with.iter().flatten().copied());
            std::iter::once(Addr { layer: None, ..*addr }).chain(more).collect()
        }
        Command::Lane(LaneOp::Set { addr, look, .. }) => {
            let more = look.then.flatten().map(|t| t.lane).into_iter().chain(look.with.iter().flatten().copied());
            std::iter::once(*addr).chain(more).collect()
        }
        _ => Vec::new(),
    }
}

/// The song a command names.
fn song(cmd: &Command) -> Option<&String> {
    match cmd {
        Command::LoadBg { clip, .. }
        | Command::PlanLoad { clip, .. }
        | Command::Play { clip: Some(clip), .. }
        | Command::Listen { clip, .. }
        | Command::Start { clip, .. }
        | Command::EndPoint { clip, .. }
        | Command::Points { clip, .. }
        | Command::Checked(clip)
        | Command::Gain { clip, .. }
        | Command::Sponsor { clip, .. }
        | Command::Levels { clip, .. }
        | Command::Cinf(clip)
        | Command::MediaBeats(clip)
        | Command::Waveform(clip, _)
        | Command::Thumbnail(clip)
        | Command::Streaming(StreamingOp::Find(clip) | StreamingOp::Match(clip, _)) => Some(clip),
        _ => None,
    }
}

/// The reason for `code` as the answer to `cmd`.
pub fn refused(core: &Core, cmd: &Command, code: u16) -> Option<Message> {
    let lane = |a: Addr| core.channels.get(&a.channel).and_then(|c| c.lanes.get(&a.layer?));
    let name = |a: Addr| lane(a).map_or(a.to_string(), |l| l.name.clone());
    let first = lanes(cmd).first().copied();
    let nothing = |a: Addr| lane(a).is_some_and(|l| l.fg.is_none());
    let length = |clip: &str| core.media.get(clip).or_else(|| core.remotes.get(clip)).map(|i| i.length);
    let past = |clip: &str| length(clip).map(|l| msg!("refused.past_end", length = clock(l)));
    match code {
        401 => lanes(cmd).into_iter().find_map(|a| {
            if a.channel == PFL {
                return None;
            }
            if !core.channels.contains_key(&a.channel) {
                return Some(msg!("channel.missing", channel = a.channel));
            }
            (a.layer.is_some() && lane(a).is_none()).then(|| msg!("refused.no_lane", lane = a.to_string()))
        }),
        402 => match cmd {
            Command::Session(SessionOp::Save { name: None, .. }) => Some(msg!("refused.session_unnamed")),
            _ => None,
        },
        404 => match cmd {
            Command::HandOver(a, then) => {
                let to = then.or_else(|| lane(*a)?.then)?.lane;
                Some(msg!("lane.nothing_to_go_to", lane = name(*a), to = name(to)))
            }
            Command::Play { addr, clip: None, .. } => {
                let empty = lane(*addr)?.bg.is_none();
                Some(if empty { msg!("refused.lane_empty", lane = name(*addr)) } else { msg!("refused.songs_gone", lane = name(*addr)) })
            }
            Command::Session(SessionOp::Load { name, .. } | SessionOp::Delete(name)) => Some(msg!("refused.no_session", name = short(name))),
            Command::Match(MatchOp::UseFormat(name) | MatchOp::RemoveFormat(name)) => Some(msg!("refused.no_format", name = short(name))),
            Command::Venue(VenueOp::Use(Some(name)) | VenueOp::Remove(name)) => Some(msg!("refused.no_venue", name = short(name))),
            Command::Unpair(name) | Command::Admin(name, _) => Some(msg!("refused.no_screen", name = short(name))),
            Command::Streaming(StreamingOp::Service(s, _)) => Some(msg!("refused.no_service", name = short(s))),
            cmd => song(cmd).map(|s| msg!("refused.no_song", song = short(s))),
        },
        403 => match cmd {
            Command::Pause(a) | Command::Resume(a) | Command::Seek { addr: a, .. } if nothing(*a) => {
                Some(msg!("refused.nothing_plays", lane = name(*a)))
            }
            Command::Seek { addr, .. } => past(&lane(*addr)?.fg.as_ref()?.clip),
            Command::HandOver(a, then) => Some(match then.or(lane(*a)?.then) {
                Some(_) => msg!("refused.nothing_plays", lane = name(*a)),
                None => msg!("refused.no_hand_over", lane = name(*a)),
            }),
            Command::Lane(LaneOp::Remove(a)) => core.playing().contains(a).then(|| msg!("refused.lane_busy", lane = name(*a))),
            Command::Lane(LaneOp::Move(from, to)) => Some(if core.playing().contains(from) {
                msg!("refused.lane_busy", lane = name(*from))
            } else if lane(*to).is_some() {
                msg!("refused.place_taken", place = to.to_string())
            } else {
                msg!("refused.place", place = to.to_string())
            }),
            Command::Lane(LaneOp::Add { addr, name, look, .. }) => {
                if name_ok(name).is_none() {
                    return Some(msg!("refused.name"));
                }
                if lane(*addr).is_some() {
                    return Some(msg!("refused.place_taken", place = addr.to_string()));
                }
                Some(if itself(*addr, look) { msg!("refused.itself") } else { msg!("refused.place", place = addr.to_string()) })
            }
            Command::Lane(LaneOp::Set { addr, name, look, .. }) => {
                if name.as_ref().is_some_and(|n| name_ok(n).is_none()) {
                    return Some(msg!("refused.name"));
                }
                itself(*addr, look).then(|| msg!("refused.itself"))
            }
            Command::Session(SessionOp::Load { .. } | SessionOp::Restart | SessionOp::New) => {
                let busy = core.playing();
                (!busy.is_empty()).then(|| msg!("gametype.stop_music", lanes = busy.iter().map(|a| name(*a)).collect::<Vec<_>>().join(", ")))
            }
            Command::Session(SessionOp::Save { name: Some(n), .. }) => Some(match crate::state::check_name(n) {
                Some(n) => msg!("refused.session_taken", name = n),
                None => msg!("refused.session_name"),
            }),
            Command::Clear(a, Some(n))
            | Command::Cue { addr: a, n }
            | Command::Try { addr: a, n, seek: None, .. }
            | Command::PlanClear { addr: a, n, .. } => Some(entry(core, *a, *n, matches!(cmd, Command::Clear(..)))),
            Command::Move { addr, from, .. } => Some(entry(core, *addr, *from, true)),
            Command::PlanMove { addr, from, .. } => Some(entry(core, *addr, *from, false)),
            Command::LoadBg { clip, addr, .. } | Command::PlanLoad { clip, addr, .. } if streams(clip) && addr.channel == PFL => {
                Some(msg!("refused.spotify_player"))
            }
            Command::LoadBg { seek: Some(ms), clip, .. } | Command::PlanLoad { seek: Some(ms), clip, .. }
                if length(clip).is_some_and(|l| *ms >= l) =>
            {
                past(clip)
            }
            Command::LoadBg { addr, at: Some(n), .. } => Some(entry(core, *addr, *n, true)),
            Command::PlanLoad { addr, n, .. } => Some(entry(core, *addr, *n, false)),
            Command::Play { clip: Some(clip), .. } | Command::Listen { clip, .. } => {
                if streams(clip) && lanes(cmd).iter().all(|a| a.channel == PFL) || streams(clip) && matches!(cmd, Command::Listen { .. }) {
                    return Some(msg!("refused.spotify_player"));
                }
                past(clip)
            }
            Command::Try { .. } => Some(msg!("refused.outside_part")),
            Command::Start { addr, clip, ms: Some(ms) } => {
                let end = lane(*addr)?.ends.get(clip).copied();
                if end.is_some_and(|e| *ms >= e) && length(clip).is_some_and(|l| *ms < l) { Some(msg!("refused.points")) } else { past(clip) }
            }
            Command::EndPoint { addr, clip, ms: Some(Some(ms)) } => {
                let start = lane(*addr)?.starts.get(clip).copied().unwrap_or(0);
                if *ms <= start { Some(msg!("refused.points")) } else { past(clip) }
            }
            Command::Points { clip, start, .. } => match (start.flatten(), length(clip)) {
                (Some(ms), Some(l)) if l > 0 && ms >= l => past(clip),
                _ => Some(msg!("refused.points")),
            },
            Command::Levels { clip, .. } => past(clip),
            Command::Output { op: OutputOp::Test, .. } if first.is_some() => Some(msg!("refused.test")),
            Command::Output { .. } => Some(msg!("refused.no_output")),
            Command::Streaming(StreamingOp::Link(_)) => Some(msg!("refused.link")),
            Command::Streaming(StreamingOp::Match(..)) => Some(msg!("refused.no_mark")),
            Command::Pair(Some(p)) => Some(if name_ok(&p.name).is_none() { msg!("refused.name") } else { msg!("refused.pin") }),
            Command::Hello { .. } => Some(msg!("refused.version", version = crate::PROTOCOL)),
            _ => None,
        },
        501 => match cmd {
            Command::NotBuilt => Some(msg!("refused.not_built")),
            Command::Network(_) => Some(msg!("refused.no_kit")),
            _ => None,
        },
        503 => match cmd {
            Command::Streaming(_) => Some(msg!("refused.no_spotify")),
            Command::MediaExport(_) => Some(msg!("gametype.still_reading")),
            _ => None,
        },
        _ => None,
    }
}

/// Does the lane hand over to itself, or start with itself?
fn itself(a: Addr, look: &crate::line::LaneLook) -> bool {
    look.then.flatten().is_some_and(|t| t.lane == a) || look.with.iter().flatten().any(|w| *w == a)
}

/// Entry `n` of the lane's list (`list`: what waits) or plan is not one to do this with.
fn entry(core: &Core, a: Addr, n: usize, list: bool) -> Message {
    let l = core.channels.get(&a.channel).and_then(|c| c.lanes.get(&a.layer?));
    let count = l.map_or(0, |l| {
        l.entries() + if list { 0 } else { l.played.len() + usize::from(l.fg.as_ref().is_some_and(|f| !f.preview && f.cue.is_some())) }
    });
    let lane = l.map_or(a.to_string(), |l| l.name.clone());
    if n < 1 || n > count { msg!("refused.no_entry", lane = lane, n = n, count = count) } else { msg!("refused.entry_busy", lane = lane) }
}

/// The reason for a line whose words are known and whose values are not good: `words` are those after the command.
pub fn misread(command: &str, words: &[String]) -> Option<Message> {
    let after = |k: &str| words.iter().position(|w| w.eq_ignore_ascii_case(k)).and_then(|i| words.get(i + 1));
    let upper = |i: usize| words.get(i).map(|w| w.to_ascii_uppercase()).unwrap_or_default();
    let range = |what: &str, from: f64, to: f64| Some(msg!("refused.range", what = what, from = from.to_string(), to = to.to_string()));
    if matches!(command, "LOADBG" | "PLAY" | "STOP" | "LANE") {
        if after("MIX").is_some_and(|v| !v.parse().is_ok_and(|n: u64| n <= MAX_MIX)) {
            return range("MIX", 0.0, MAX_MIX as f64);
        }
    }
    match command {
        "LANE" => {
            if let Some(c) = after("COLOR").filter(|c| !c.eq_ignore_ascii_case("NONE") && crate::words::color(c).is_none()) {
                return Some(msg!("refused.color", value = short(c)));
            }
            // not said back: it may be markup
            after("ICON").filter(|c| !c.eq_ignore_ascii_case("NONE") && crate::words::icon(c).is_none())?;
            Some(msg!("refused.icon"))
        }
        "PLAY" if upper(1) == "THEN" && words.get(2) == words.first() => Some(msg!("refused.itself")),
        "GAIN" => range("GAIN", GAIN_MIN, GAIN_MAX),
        "LEVELS" => Some(msg!("refused.levels")),
        "MIXER" => match upper(1).as_str() {
            "VOLUME" if upper(0) == "MASTER" => range("VOLUME", 0.0, 1.0),
            k @ ("VOLUME" | "DUCK" | "MASTERVOLUME") if words.len() > 2 => range(k, 0.0, 2.0),
            "LOUDNESS" => range("LOUDNESS", -30.0, -8.0),
            _ => None,
        },
        "MATCH" if upper(0) == "SET" && after("CLOCK").is_some() => Some(msg!("refused.clock")),
        "MATCH" if upper(0) == "GAME" => Some(msg!("refused.game")),
        _ => None,
    }
}

/// Somebody's text in a message: not longer than anybody reads.
fn short(s: &str) -> String {
    let mut t: String = s.chars().take(60).collect();
    if t.len() < s.len() {
        t.push('…');
    }
    t
}

fn clock(ms: u64) -> String {
    format!("{}:{:02}.{}", ms / 60_000, ms / 1000 % 60, ms / 100 % 10)
}
