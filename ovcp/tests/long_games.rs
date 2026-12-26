//! Whole games of made-up commands from two desks (#160). No replies are listed: after every line the session runner checks
//! that what a screen shows and what is heard are what the server says ([`ovcp::watch`]), and that a restart keeps the lanes.
//!
//! The games are the same every time. To play others: `GAMES=500 SEED=7 cargo test -p ovdj-engine --test long_games`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const LANES: [&str; 8] = ["1-10", "1-20", "1-30", "1-40", "1-50", "1-60", "2-10", "1-35"];
const SONGS: [(&str, u64); 8] = [
    ("break/a", 9_000),
    ("break/b", 14_000),
    ("break/c", 31_000),
    ("goals/a", 12_000),
    ("goals/b", 45_000),
    ("sfx/horn", 1_500),
    ("spotify:track:1uLU6hMCjMI75M1A2tKUQC", 181_000),
    ("spotify:track:2uLU6hMCjMI75M1A2tKUQC", 182_000),
];

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len() as u64) as usize]
    }
    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

/// How an entry of a mix plays: its part, and how it starts and ends.
fn piece(d: &mut Dice) -> String {
    let mut s = String::new();
    if d.one_in(2) {
        s += &format!(" SEEK {}", d.below(8_000));
    }
    if d.one_in(3) {
        s += &format!(" LENGTH {}", 500 + d.below(8_000));
    }
    if d.one_in(3) {
        s += d.of(&[" AUTO", " AUTO MIX 1000", " AUTO DELAY 2000", " AUTO DELAY 700"]);
    }
    if d.one_in(5) {
        s += &format!(" FADE {}", d.below(3_000));
    }
    s
}

/// What the operator listens to meanwhile (#215).
fn headphones(d: &mut Dice) -> String {
    let lane = d.of(&LANES);
    let (song, length) = d.of(&SONGS);
    match d.below(12) {
        0..3 => format!(">> MIXER {lane} PFL {}", d.of(&["ON", "ON", "OFF"])),
        3 => format!(">> MIXER {} PFL {}", d.of(&["1", "2"]), d.of(&["ON", "ON", "OFF"])),
        4 | 5 => format!(">> PLAY PFL {song} LANE {lane}"),
        6 => format!(">> PLAY PFL {song} SEEK {} LENGTH {}", d.below(length), 1 + d.below(5_000)),
        7 => format!(">> LOADBG PFL {song}{}", piece(d)),
        8 => ">> PLAY PFL".into(),
        9 => d.of(&[">> CLEAR PFL", ">> STOP PFL", ">> PAUSE PFL", ">> RESUME PFL"]).into(),
        10 => format!(">> MIXER PFL {}", d.of(&["BLEND 0.3", "MASTERVOLUME 0.7", "OUTPUT 1 MUTE ON", "OUTPUT 1 MUTE OFF", "OUTPUT 1 MUTE OFF"])),
        _ => d.of(&["sound PFL 1 lost", "sound PFL 1 off", "sound PFL 1 ok", "sound PFL 1 ok"]).into(),
    }
}

/// What came with #341, #402, #403 and #414: played once, a crossfade over a cut, sponsors, the clock by hand and the scripts.
fn newer(d: &mut Dice) -> String {
    let (lane, other) = (d.of(&LANES), d.of(&LANES));
    let (song, length) = d.of(&SONGS);
    match d.below(20) {
        0..5 => format!(">> PLAY {lane} {song} ONCE{}", d.of(&["", " MIX 800", " MIX 3000"])),
        5 => format!(">> PLAY {lane} {song} ONCE SEEK {}", d.below(length)),
        6..9 => format!(">> LOADBG {lane} {song} SEEK {} AUTO MIX 1000 PAST {} {}", d.below(4_000), d.below(700), d.below(700)),
        9 => format!(">> SPONSOR {song} {}", d.of(&["Bakery", "NONE", "\"The Ice Rink\""])),
        10 => format!(">> POINTS {song} IN {} OUT {}", d.below(length / 2), length / 2 + 1 + d.below(length / 2)),
        11 => format!(">> MATCH SET PERIOD {} CLOCK {} RUN ON", 1 + d.below(3), d.of(&["19:55", "18:58", "39:50", "59:58"])),
        12 => d.of(&[">> MATCH SET RUN ON", ">> MATCH SET RUN OFF", ">> MATCH SET PERIOD 2"]).into(),
        13 => format!(">> AUTOMATION ADD period-end PARAMS {{\"to\":\"{lane}\",\"last\":true,\"length\":{}}}", d.below(5)),
        14 => format!(">> AUTOMATION ADD hand-over PARAMS {{\"from\":\"{lane}\",\"to\":\"{other}\",\"how\":\"crossfade\",\"length\":2}}"),
        15 => format!(
            ">> AUTOMATION ADD countdown PARAMS {{\"start\":\"00:{:02}\",\"warmup\":\"{lane}\",\"home\":\"{other}\",\"away\":\"{}\",\"before\":60,\"ahead\":20,\"gap\":10}}",
            2 + d.below(9),
            d.of(&LANES)
        ),
        16 => d.of(&[">> AUTOMATION ADD one-minute PARAMS {}", ">> AUTOMATION ADD intermission-ends PARAMS {\"length\":60,\"before\":30}"]).into(),
        17 | 18 => format!(">> AUTOMATION RUN {}", 1 + d.below(3)),
        _ => format!(">> AUTOMATION REMOVE {}", 1 + d.below(3)),
    }
}

fn command(d: &mut Dice) -> String {
    let (lane, other) = (d.of(&LANES), d.of(&LANES));
    let (song, length) = d.of(&SONGS);
    let mix = d.of(&["", "", " MIX 800", " MIX 3000"]);
    let how = if d.one_in(3) { d.of(&[" TRANSITION BEAT", " TRANSITION CROSSFADE 2000", " TRANSITION ARMED"]) } else { mix };
    let switch = |d: &mut Dice| d.of(&["ON", "OFF"]);
    if d.one_in(10) {
        return headphones(d);
    }
    if d.one_in(8) {
        return newer(d);
    }
    match d.below(100) {
        0..12 => format!(">> PLAY {lane}{how}"),
        12..22 => format!(">> PLAY {lane} {song}{how}"),
        22 => format!(">> PLAY {lane} THEN"),
        23 => format!(">> PLAY {lane} {song} PREVIEW"),
        24..26 => format!(
            ">> PLAY {lane} PREVIEW PLAN {}{}",
            1 + d.below(4),
            if d.one_in(3) { format!(" SEEK {}", d.below(length)) } else { String::new() }
        ),
        26 if d.one_in(2) => format!(">> TRANSITION ARM {}", d.of(&["CUT", "CROSSFADE", "BEAT", "BEAT 16 MIX 1000"])),
        26 => format!(">> PLAY {lane}"),
        27 => format!(">> LANE MOVE {lane} {other}"),
        28..40 => format!(">> LOADBG {lane} {song}{}", piece(d)),
        40..43 => format!(">> LOADBG {lane} {song} AT {}", d.below(4)),
        43..46 => format!(">> LOADBG {lane} {song} PLAN {}", d.below(5)),
        46..53 => format!(">> STOP {lane}{mix}"),
        53..58 => format!(">> PAUSE {lane}"),
        58..63 => format!(">> RESUME {lane}"),
        63..65 => format!(">> CLEAR {lane}"),
        65..67 => format!(">> CLEAR {lane} {}", d.below(4)),
        67..71 => format!(">> CALL {lane} SEEK {}", d.below(length + 500)),
        71..74 => format!(">> MOVE {lane} {} {}", d.below(5), d.below(5)),
        74..76 => format!(">> MOVE {lane} {} {} COUNT 2 TO {other}", d.below(3), d.below(3)),
        76..78 => format!(">> SHUFFLE {lane}"),
        78..86 => {
            let what = d.of(&["AUTO", "LOOP", "SHUFFLE", "HOLD", "RESUME"]);
            format!(">> LANE SET {lane} {what} {}", switch(d))
        }
        86 => format!(">> LANE SET {lane} THEN {other} MIX {}", d.of(&[0, 1000, 4000])),
        87 if d.one_in(2) => format!(">> LANE SET {lane} THEN {other} BEAT"),
        87 => format!(">> LANE SET {lane} WITH {other} {}", d.of(&LANES)),
        88 => format!(">> START {lane} {song} {}", d.below(length)),
        89 => format!(">> ENDPOINT {lane} {song} {}", if d.one_in(3) { "NONE".into() } else { d.below(length).to_string() }),
        90 if d.one_in(3) => format!(">> LEVELS {song} {}", d.of(&["NONE", "0 0 5000 -9.5", "2000 3 2500 -20 9000 1"])),
        90..92 => format!(">> MIXER {lane} VOLUME 0.{} 300", 1 + d.below(9)),
        92 => format!(">> MIXER 1 DUCK 0.{} 300", 1 + d.below(9)),
        93 => match d.below(3) {
            0 => format!(">> MIXER MASTER VOLUME 0.{}", d.below(10)),
            1 => format!(">> MIXER {} MUTE {}", 1 + d.below(2), switch(d)),
            _ => format!(">> MIXER 1 DUCK 0.{} 300", 1 + d.below(9)),
        },
        94 => format!("fail {lane}"),
        95 => format!(">> LANE REMOVE {lane}"),
        96 => format!(">> LANE ADD {lane} \"Lane {}\" AUTO {} LOOP {}", d.below(9), switch(d), switch(d)),
        97 => d.of(&["sound 1 1 lost", "sound 1 1 ok", "sound 1 1 ok"]).into(),
        98 if d.one_in(4) => d.of(&[">> SESSION PRIVATE ON", ">> SESSION PRIVATE OFF"]).into(),
        98 => d.of(&[">> SESSION SAVE Derby", ">> SESSION LOAD Derby", ">> SESSION NEW", ">> SESSION LOAD Derby"]).into(),
        _ => d.of(&["restart", ">> INFO", ">> INFO"]).into(),
    }
}

fn game(seed: u64) -> String {
    let mut d = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut s = String::from("setup standard\npfl\noutput 1 \"hall\"\noutput PFL \"jack\"\nsound 1 1 ok\nsound PFL 1 ok\n");
    for (song, length) in SONGS.iter().filter(|(s, _)| !s.starts_with("spotify:")) {
        s += &format!("media {song} {length}\n");
        if let Some(step) = ["break/a 90 500", "break/b 20 480 4", "break/c 0 1010 2", "goals/a 300 470 4"].iter().find(|b| b.starts_with(song)) {
            s += &format!("beats {step}\n");
        }
    }
    for _ in 0..400 {
        if d.one_in(6) {
            s += d.of(&["[desk]\n", "[tablet]\n"]);
        }
        s += &command(&mut d);
        s.push('\n');
        // as the server's clock comes round, and now and then late
        match d.below(4) {
            0 => (0..d.below(40)).for_each(|_| s += "@ +250\n"),
            1 => s += &format!("@ +{}\n", 1 + d.below(3_000)),
            2 => s += &format!("@ +{}\n", 1 + d.below(200)),
            _ => {}
        }
    }
    s += "> PLAYLOG VERIFY\n< 201 PLAYLOG OK\n<~ {\"ok\":true}\n";
    s
}

/// The kind of a failure: what differed, without its line and its numbers.
fn kind(e: &str) -> String {
    let why = e.lines().nth(1).unwrap_or(e);
    why.chars().filter(|c| !c.is_ascii_digit()).take(40).collect()
}

/// The fewest lines of `text` that still fail as `e` does.
fn shortest(text: &str, e: &str) -> String {
    let end: usize = e.strip_prefix("line ").and_then(|e| e.split(':').next()).and_then(|n| n.parse().ok()).unwrap_or(usize::MAX);
    let mut lines: Vec<&str> = text.lines().take(end).collect();
    let fails = |l: &[&str]| ovcp::script::run(&l.join("\n")).is_err_and(|x| kind(&x) == kind(e));
    let mut size = lines.len() / 2;
    while size > 0 {
        let mut at = 0;
        while at < lines.len() {
            let mut fewer = lines.clone();
            fewer.drain(at..(at + size).min(lines.len()));
            if fails(&fewer) { lines = fewer } else { at += size }
        }
        size /= 2;
    }
    lines.join("\n")
}

/// Requirements: RP-112.
#[test]
fn whole_games_of_made_up_commands_keep_the_screens_the_sound_and_the_state_together() {
    let number = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let (first, games) = (number("SEED", 1), number("GAMES", 12));
    let next = AtomicU64::new(first);
    let failed = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get().min(6)) {
            s.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= first + games {
                        break;
                    }
                    let text = game(seed);
                    if let Err(e) = ovcp::script::run(&text) {
                        eprintln!("game {seed}: {}", e.lines().take(4).collect::<Vec<_>>().join(" | "));
                        failed.lock().unwrap().push((seed, text, e));
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    let n = failed.len();
    let told: Vec<String> = failed.iter().take(6).map(|(seed, text, e)| format!("game {seed}, {e}\n    is\n{}", shortest(text, e))).collect();
    assert!(n == 0, "{n} of {games} games:\n\n{}\n", told.join("\n\n"));
}
