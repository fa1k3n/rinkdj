//! The code keeps its layers (#456). `docs/architecture/layers.c4` puts each source file of OV DJ Engine and OV DJ Desktop in
//! a layer and says which layers it may use. Read from the code here: every use of one module by another. A use against the
//! layers fails, and so does a cycle, but for those in [`KNOWN`], each until its issue is fixed.
//!
//! `docs/architecture/uses.c4` is written from the code, for the pictures. After a change of who uses whom:
//! `OVDJ_WRITE_USES=1 cargo test -p ovdj-engine --test architecture`

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Today's breaks: who uses whom, what of it, and the issue that takes it away. Only ever shorter: one that is gone from the
/// code has to go from here too.
const KNOWN: &[(&str, &str, &str, u32)] = &[
    ("desktop/devices", "desktop/deckdevice", "finds the decks with", 465),
    ("desktop/devices", "desktop/mididevice", "finds the MIDI controllers with", 465),
    ("desktop/devices", "desktop/shuttledevice", "finds the jog wheels with", 465),
    ("desktop/devices", "desktop/deckkeys", "has a deck's name of", 465),
    ("desktop/deckdevice", "desktop/deckkeys", "has the models of", 465),
    ("desktop/deckdevice", "desktop/deckrender", "makes a key's JPEG with", 465),
    ("engine/line", "engine/automation", "has the rule for a name of", 460),
    ("engine/line", "engine/core", "has curves, shapes and anchors of", 460),
    ("engine/line", "engine/game", "has formats and adapters of", 460),
    ("engine/line", "engine/gametype", "has limits, colours and icons of", 460),
    ("engine/line", "engine/playlog", "has the forms of a report of", 460),
    ("engine/core", "engine/gametype", "has the longest crossfade of", 460),
    ("engine/venues", "engine/core", "has what is known of a song as", 460),
    ("engine/state", "engine/gametype", "checks colours and icons with", 460),
    ("engine/hub", "engine/sound", "has the loudness it heard as", 460),
    ("engine/media", "engine/core", "has what is known of a song as", 460),
    ("engine/server", "engine/core", "has the audio instructions of", 460),
    ("engine/sound", "engine/core", "has the audio instructions of", 460),
    ("engine/speakers", "engine/core", "has the shapes of a fade of", 460),
    ("engine/mcp", "engine/gametype", "has colours and icons of", 460),
    ("engine/server", "engine/ovr_fetch", "reads the day's games with", 461),
    ("engine/server", "engine/config", "has the open network of", 461),
    ("engine/notice", "engine/config", "has its settings of", 461),
    ("engine/desks", "engine/speakers", "has the traits of an output of", 461),
    ("engine/state", "engine/outside", "writes the state and the sessions to", 462),
    ("engine/playlog", "engine/outside", "writes the log to, on a thread of its own", 462),
    ("engine/playlog", "engine/hub", "answers a job of", 462),
    ("engine/server", "engine/playlog", "reads the log with, past the hub", 462),
    ("engine/ovr_fetch", "engine/game", "hands the list of games to, through the hub", 463),
    ("engine/server", "engine/pair", "asks for the PIN, through the hub", 463),
    ("engine/mcp", "engine/core", "asks what plays, through the hub", 463),
];

const MODEL: &str = "docs/architecture/layers.c4";
const USES: &str = "docs/architecture/uses.c4";

/// The word for what is outside the program: a layer without network, disk or sound that reaches it is a break too.
const OUTSIDE: &str = "engineCode.outside";
const PURE: [&str; 5] = ["hub", "rules", "scripts", "lines", "shared"];
const REACHES_OUT: [&str; 6] = ["std::fs", "std::net", "std::process", "std::thread", "SystemTime::now", "tokio::"];

/// The hub's own parts that are open to others, and the modules they are. A use through the hub is a use.
const THROUGH_THE_HUB: [(&str, &str); 3] = [("core", "core"), ("game", "game"), ("pairing", "pair")];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("the repository").to_path_buf()
}

#[derive(Clone, Debug, PartialEq)]
struct Module {
    /// `engineCode.rules.core`
    id: String,
    /// `engineCode.rules`
    layer: String,
    path: String,
}

#[derive(Debug, Default, PartialEq)]
struct Layers {
    modules: Vec<Module>,
    /// Layer → those it may use.
    may: BTreeMap<String, Vec<String>>,
}

/// Reads layers.c4: `name = system|layer|module '…' {`, and in their metadata `may '…'` and `path '…'`.
fn layers(model: &str) -> Layers {
    let (mut out, mut open) = (Layers::default(), Vec::<Option<String>>::new());
    for line in model.lines().map(str::trim).filter(|l| !l.starts_with("//")) {
        let named: Vec<String> = open.iter().flatten().cloned().collect();
        let quoted = || line.split('\'').nth(1).unwrap_or_default().to_string();
        if line.starts_with("may ") {
            out.may.insert(named.join("."), quoted().split_whitespace().map(|l| format!("{}.{l}", named[0])).collect());
        } else if line.starts_with("path ") {
            out.modules.push(Module { id: named.join("."), layer: named[..named.len() - 1].join("."), path: quoted() });
        }
        if line.ends_with('{') {
            open.push(line.split_once(" = ").map(|(name, _)| name.to_string()));
        } else if line == "}" {
            open.pop();
        }
    }
    out
}

/// Every source file under a folder of the repository, as the model writes them.
fn files(root: &Path, folder: &str, ends: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for e in fs::read_dir(root.join(folder)).unwrap_or_else(|e| panic!("{folder}: {e}")).flatten() {
        let name = format!("{}/{}", folder.trim_end_matches('/'), e.file_name().to_string_lossy());
        if e.path().is_dir() {
            out.extend(files(root, &name, ends));
        } else if ends.iter().any(|x| name.ends_with(x)) {
            out.push(name);
        }
    }
    out.sort();
    out
}

fn has(module: &Module, file: &str) -> bool {
    match module.path.strip_suffix('/') {
        Some(folder) => file.strip_prefix(folder).is_some_and(|f| f.starts_with('/')),
        None => file == module.path || file.rsplit_once('.').is_some_and(|(stem, _)| stem == module.path),
    }
}

/// Files in no module or in two, and modules without a file.
fn misplaced(l: &Layers, files: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for f in files {
        match l.modules.iter().filter(|m| has(m, f)).count() {
            0 => out.push(format!("{f} is in no layer: give it a place in {MODEL}")),
            1 => {}
            n => out.push(format!("{f} is in {n} modules of {MODEL}")),
        }
    }
    out.extend(l.modules.iter().filter(|m| !files.iter().any(|f| has(m, f))).map(|m| format!("{}: no file {}", m.id, m.path)));
    out
}

/// The code without comments and without its unit tests (`#[cfg(test)] mod …` to the brace that ends it).
fn code(text: &str) -> String {
    let (mut out, mut skip, mut test) = (String::new(), false, false);
    for line in text.lines() {
        if skip {
            skip = line != "}";
            continue;
        }
        if test && line.starts_with("mod ") {
            skip = !line.ends_with(['}', ';']);
            test = false;
            continue;
        }
        test = line == "#[cfg(test)]";
        let line = match line.trim_start() {
            l if l.starts_with("//") => "",
            _ => line.split(" // ").next().unwrap_or_default(),
        };
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// What follows each `prefix` in the code, where a word begins there.
fn after<'a>(code: &'a str, prefix: &str) -> Vec<&'a str> {
    code.match_indices(prefix).filter(|(at, _)| !code[..*at].ends_with(|c| word(c) || c == ':')).map(|(at, _)| &code[at + prefix.len()..]).collect()
}

fn first_word(s: &str) -> &str {
    s.trim_start().split(|c| !word(c)).next().unwrap_or_default()
}

/// The first names of a path: one, or those of a group in braces.
fn names(path: &str) -> Vec<&str> {
    let Some(group) = path.trim_start().strip_prefix('{') else { return vec![first_word(path)] };
    let (mut depth, mut from, mut out) = (0, 0, Vec::new());
    for (i, c) in group.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            ',' | '}' if depth == 0 => {
                out.push(first_word(&group[from..i]));
                from = i + 1;
                if c == '}' {
                    break;
                }
            }
            _ => {}
        }
    }
    out
}

/// The names of the engine's modules and crates that a Rust file uses. `mods`: the names there are.
fn rust_uses(code: &str, mods: &BTreeSet<&str>, own_crate: bool) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if own_crate {
        for prefix in ["crate::", "ovcp::", "super::"] {
            for name in after(code, prefix).into_iter().flat_map(names) {
                if mods.contains(name) {
                    out.insert(name.to_string());
                } else if prefix != "super::" && name.starts_with(char::is_uppercase) {
                    out.insert("lib".into());
                }
            }
        }
        for (field, module) in THROUGH_THE_HUB {
            if ["hub.", "self.hub."].iter().any(|h| after(code, h).iter().any(|a| first_word(a) == field)) {
                out.insert(module.into());
            }
        }
    }
    for (krate, name) in
        [("ovdj_names", "names"), ("ovdj_store", "store"), ("ovdj_link", "link"), ("ovdj_stretch", "stretch"), ("spotify", "spotify")]
    {
        if !after(code, &format!("{krate}::")).is_empty() {
            out.insert(name.into());
        }
    }
    out
}

/// Module → those it uses, of OV DJ Engine.
fn engine_uses(root: &Path, l: &Layers) -> BTreeSet<(String, String)> {
    let all: Vec<&Module> = l.modules.iter().filter(|m| m.id.starts_with("engineCode.")).collect();
    let by_name: BTreeMap<&str, &Module> = all.iter().map(|m| (name(&m.id), *m)).collect();
    let mods: BTreeSet<&str> = all.iter().filter(|m| m.path.starts_with("ovcp/")).map(|m| name(&m.id)).collect();
    let mut out = BTreeSet::new();
    for m in &all {
        for f in files(root, m.path.rsplit_once('/').unwrap().0, &[".rs"]).iter().filter(|f| has(m, f)) {
            let code = code(&fs::read_to_string(root.join(f)).unwrap());
            for u in rust_uses(&code, &mods, m.path.starts_with("ovcp/")) {
                out.insert((m.id.clone(), by_name[u.as_str()].id.clone()));
            }
            if PURE.contains(&name(&m.layer)) && REACHES_OUT.iter().any(|x| code.contains(x)) {
                out.insert((m.id.clone(), OUTSIDE.into()));
            }
        }
    }
    out.retain(|(a, b)| a != b);
    out
}

/// What main.cpp gives to QML: the name there → the class.
fn given_to_qml(main: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in main.lines().map(str::trim) {
        let quoted = line.split('"').skip(1).step_by(2).last().unwrap_or_default().to_string();
        if let Some(rest) = line.strip_prefix("qmlRegisterSingletonInstance(") {
            let var = first_word(rest.rsplit_once('&').expect("an instance").1);
            let declares = |l: &str| {
                l.trim().split_once(' ').filter(|(_, v)| first_word(v) == var && v[var.len()..].starts_with(['(', ';'])).map(|(c, _)| c.to_string())
            };
            out.insert(format!("{quoted}."), main.lines().find_map(declares).unwrap_or_else(|| panic!("main.cpp: what is {var}?")));
        } else if let Some(rest) = line.strip_prefix("qmlRegisterType<") {
            out.insert(format!("{quoted} {{"), first_word(rest).to_string());
        } else if let Some(at) = line.find("addImageProvider(") {
            out.insert(format!("image://{quoted}/"), first_word(line[at..].split_once("new ").expect("a provider").1).to_string());
        }
    }
    out
}

/// Module → those it uses, of OV DJ Desktop: what its files include, and what the pages name of main.cpp's.
fn desktop_uses(root: &Path, l: &Layers) -> BTreeSet<(String, String)> {
    let all: Vec<&Module> = l.modules.iter().filter(|m| m.id.starts_with("desktopCode.")).collect();
    let by_file = |stem: &str| all.iter().find(|m| m.path == format!("clients/qt/src/{stem}"));
    let mut out = BTreeSet::new();
    let mut classes = BTreeMap::new();
    for f in files(root, "clients/qt/src", &[".h", ".cpp"]) {
        let text = fs::read_to_string(root.join(&f)).unwrap();
        let m = all.iter().find(|m| has(m, &f)).unwrap_or_else(|| panic!("{f} is in no layer"));
        for line in text.lines() {
            if let Some(name) = line.strip_prefix("#include \"").and_then(|r| r.strip_suffix(".h\"")) {
                let to = if name == "ovdj_desktop_sound" { all.iter().find(|m| m.id.ends_with(".desktopSound")) } else { by_file(name) };
                out.insert((m.id.clone(), to.unwrap_or_else(|| panic!("{f} includes {name}.h, of no module")).id.clone()));
            } else if let Some(rest) = line.strip_prefix("class ").filter(|r| !r.ends_with(';')) {
                classes.insert(first_word(rest).to_string(), m.id.clone());
            }
        }
    }
    let qml = all.iter().find(|m| m.path == "clients/qt/qml/").expect("the pages");
    let given = given_to_qml(&fs::read_to_string(root.join("clients/qt/src/main.cpp")).unwrap());
    for f in files(root, "clients/qt/qml", &[".qml", ".js"]) {
        let code = code(&fs::read_to_string(root.join(&f)).unwrap());
        for class in given.iter().filter(|(name, _)| !after(&code, name).is_empty()).map(|(_, c)| c) {
            out.insert((qml.id.clone(), classes[class].clone()));
        }
    }
    out.retain(|(a, b)| a != b);
    out
}

fn layer_of(id: &str) -> &str {
    id.rsplit_once('.').map_or(id, |(l, _)| l)
}

/// The module's own name. One that is a word of LikeC4's (`line`) has a `_` after it in the model.
fn name(id: &str) -> &str {
    id.rsplit('.').next().unwrap_or(id).trim_end_matches('_')
}

/// Its program and its name, for the messages and [`KNOWN`].
fn short(id: &str) -> String {
    format!("{}/{}", id.split("Code.").next().unwrap_or_default(), name(id))
}

/// A use that the layers do not allow.
fn against(l: &Layers, from: &str, to: &str) -> bool {
    let (a, b) = (layer_of(from), layer_of(to));
    to == OUTSIDE || a != b && !l.may.get(a).is_some_and(|m| m.iter().any(|x| x == b))
}

/// The cycles that are left: for each module that comes back to itself, the shortest way round, each once.
fn cycles(uses: &BTreeSet<(String, String)>) -> Vec<Vec<String>> {
    let mut next: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (a, b) in uses {
        next.entry(a).or_default().push(b);
    }
    let (mut out, mut seen) = (Vec::new(), BTreeSet::new());
    for start in next.keys() {
        let mut came: BTreeMap<&str, &str> = BTreeMap::new();
        let mut queue = std::collections::VecDeque::from([*start]);
        while let Some(at) = queue.pop_front() {
            for to in next.get(at).into_iter().flatten() {
                if !came.contains_key(to) {
                    came.insert(to, at);
                    queue.push_back(to);
                }
            }
        }
        if !came.contains_key(start) {
            continue;
        }
        let mut way = vec![start.to_string()];
        let mut at = came[start];
        while at != *start {
            way.push(at.to_string());
            at = came[at];
        }
        way.reverse();
        let mut members = way.clone();
        members.sort();
        if seen.insert(members) {
            out.push(way);
        }
    }
    out
}

/// What is wrong: uses against the layers and cycles that are not known, and known ones that are gone.
fn faults(l: &Layers, uses: &BTreeSet<(String, String)>, known: &[(&str, &str, &str, u32)]) -> Vec<String> {
    let is_known = |a: &str, b: &str| known.iter().any(|k| k.0 == short(a) && k.1 == short(b));
    let mut out = Vec::new();
    for (a, b) in uses.iter().filter(|(a, b)| against(l, a, b) && !is_known(a, b)) {
        let what = if b == OUTSIDE {
            "reaches the disk, the network, a thread or the time of day".into()
        } else {
            format!("uses {} ({})", short(b), layer_of(b))
        };
        out.push(format!("{} ({}) {what}: its layer may not", short(a), layer_of(a)));
    }
    let rest = uses.iter().filter(|(a, b)| !is_known(a, b) && !against(l, a, b)).cloned().collect();
    for way in cycles(&rest) {
        let names: Vec<String> = way.iter().chain(way.first()).map(|m| short(m)).collect();
        out.push(format!("goes round: {}", names.join(" → ")));
    }
    for k in known.iter().filter(|k| !uses.iter().any(|(a, b)| k.0 == short(a) && k.1 == short(b))) {
        out.push(format!("{} no longer uses {}: take it out of KNOWN (#{})", k.0, k.1, k.3));
    }
    out
}

/// uses.c4, from the code.
fn written(l: &Layers, uses: &BTreeSet<(String, String)>) -> String {
    let mut out = String::from(
        "// Who uses whom in the code (#456). Written from the code by ovcp/tests/architecture.rs, not by hand:\n\
         // OVDJ_WRITE_USES=1 cargo test -p ovdj-engine --test architecture\n\nmodel {\n",
    );
    for (a, b) in uses {
        let known = KNOWN.iter().find(|k| k.0 == short(a) && k.1 == short(b));
        let line = match known {
            Some(k) => format!("  {a} -[breaks]-> {b} '{} (#{})'\n", k.2.replace('\'', "\\'"), k.3),
            None if against(l, a, b) => format!("  {a} -[breaks]-> {b} 'new'\n"),
            None => format!("  {a} -[uses]-> {b}\n"),
        };
        out.push_str(&line);
    }
    out + "}\n"
}

fn read() -> (PathBuf, Layers, BTreeSet<(String, String)>) {
    let root = root();
    let l = layers(&fs::read_to_string(root.join(MODEL)).expect(MODEL));
    let mut all = Vec::new();
    for folder in ["ovcp/src", "names/src", "store/src", "link/src", "stretch/src", "spotify/src", "clients/qt/sound/src"] {
        all.extend(files(&root, folder, &[".rs"]));
    }
    all.extend(files(&root, "clients/qt/src", &[".h", ".cpp"]));
    all.extend(files(&root, "clients/qt/qml", &[".qml", ".js"]));
    let wrong = misplaced(&l, &all);
    assert!(wrong.is_empty(), "\n{}\n", wrong.join("\n"));
    let uses = &engine_uses(&root, &l) | &desktop_uses(&root, &l);
    (root, l, uses)
}

#[test]
fn no_module_goes_against_the_layers_or_round_but_for_the_known_ones() {
    let (_, l, uses) = read();
    let wrong = faults(&l, &uses, KNOWN);
    assert!(wrong.is_empty(), "\nThe layers are in {MODEL}:\n{}\n", wrong.join("\n"));
}

#[test]
fn the_pictures_show_the_uses_that_the_code_has() {
    let (root, l, uses) = read();
    let now = written(&l, &uses);
    if std::env::var_os("OVDJ_WRITE_USES").is_some() {
        fs::write(root.join(USES), &now).unwrap();
    }
    let there = fs::read_to_string(root.join(USES)).unwrap_or_default().replace("\r\n", "\n");
    let differs: Vec<String> = now
        .lines()
        .filter(|x| !there.lines().any(|y| x == &y))
        .map(|x| format!("+ {x}"))
        .chain(there.lines().filter(|x| !now.lines().any(|y| x == &y)).map(|x| format!("- {x}")))
        .collect();
    assert!(
        now == there,
        "\n{USES} is not as the code is; OVDJ_WRITE_USES=1 cargo test -p ovdj-engine --test architecture writes it again:\n{}\n",
        differs.join("\n")
    );
}

/// The pages press through a view (OvcpGame, OvcpViews …); only the hidden terminal sends lines as they are typed.
#[test]
fn only_the_terminal_sends_a_line_from_qml() {
    let root = root();
    let send = |f: &String| !after(&code(&fs::read_to_string(root.join(f)).unwrap()), "Ovcp.send(").is_empty();
    let who: Vec<String> = files(&root, "clients/qt/qml", &[".qml", ".js"]).into_iter().filter(send).collect();
    assert_eq!(who, ["clients/qt/qml/OvcpTerminal.qml"]);
}

// ---- the check itself ----

const SMALL: &str = "model {\n  engineCode = system 'E' {\n    top = layer 'T' {\n      metadata {\n        may 'low'\n      }\n      \
    a = module 'a' {\n        metadata {\n          path 'x/a.rs'\n        }\n      }\n      b = module 'b' {\n        metadata {\n          \
    path 'x/b.rs'\n        }\n      }\n    }\n    low = layer 'L' {\n      metadata {\n        may ''\n      }\n      c = module 'c' {\n        \
    metadata {\n          path 'x/c.rs'\n        }\n      }\n    }\n  }\n}\n";

fn pairs(all: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    all.iter().map(|(a, b)| (format!("engineCode.{a}"), format!("engineCode.{b}"))).collect()
}

#[test]
fn a_use_upward_and_a_cycle_are_found_and_a_known_one_that_is_gone() {
    let l = layers(SMALL);
    assert_eq!(l.modules.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["engineCode.top.a", "engineCode.top.b", "engineCode.low.c"]);
    assert_eq!(l.may["engineCode.top"], ["engineCode.low"]);
    let down = [("top.a", "low.c"), ("top.a", "top.b")];
    assert_eq!(faults(&l, &pairs(&down), &[]), Vec::<String>::new());
    let up = pairs(&[down[0], down[1], ("low.c", "top.b")]);
    assert_eq!(faults(&l, &up, &[]), ["engine/c (engineCode.low) uses engine/b (engineCode.top): its layer may not"]);
    assert_eq!(faults(&l, &up, &[("engine/c", "engine/b", "", 1)]), Vec::<String>::new());
    let round = pairs(&[("top.a", "top.b"), ("top.b", "top.a")]);
    assert_eq!(faults(&l, &round, &[]), ["goes round: engine/b → engine/a → engine/b"]);
    assert_eq!(faults(&l, &pairs(&down), &[("engine/b", "engine/a", "", 7)]), ["engine/b no longer uses engine/a: take it out of KNOWN (#7)"]);
}

#[test]
fn a_file_without_a_place_is_found() {
    let there = ["x/a.rs", "x/b.rs", "x/new.rs"].map(String::from);
    let wrong = misplaced(&layers(SMALL), &there);
    assert_eq!(wrong, [format!("x/new.rs is in no layer: give it a place in {MODEL}"), "engineCode.low.c: no file x/c.rs".into()]);
}

#[test]
fn uses_are_read_from_the_code_and_not_from_comments_or_unit_tests() {
    let text = "use crate::{core::{A, B}, line};\n//! [`crate::hub`]\nlet x = 1; // crate::media\nfn f() { crate::sound::go(); crate::PROTOCOL; hub.game.now() }\n\
        fn g() { mycrate::pair::x(); spotify::parse_link(l) }\n#[cfg(test)]\nmod tests {\n    use crate::server;\n}\nuse super::grid;\n";
    let mods = ["core", "line", "hub", "media", "sound", "game", "pair", "server", "grid"].into();
    let found: Vec<String> = rust_uses(&code(text), &mods, true).into_iter().collect();
    assert_eq!(found, ["core", "game", "grid", "lib", "line", "sound", "spotify"]);
}

#[test]
fn what_qml_is_given_is_read_from_main() {
    let main = "    Settings settings;\n    OvcpGame game(&ovcp);\n    qmlRegisterSingletonInstance(\"Ovdj.Core\", 1, 0, \"AppSettings\", &settings);\n    \
        qmlRegisterSingletonInstance(\"Ovdj.Core\", 1, 0, \"Game\", &game);\n    qmlRegisterType<LevelMeter>(\"Ovdj.Core\", 1, 0, \"LevelMeter\");\n    \
        qml.addImageProvider(\"art\", new ArtProvider);\n";
    let given: Vec<(String, String)> = given_to_qml(main).into_iter().collect();
    let is = [("AppSettings.", "Settings"), ("Game.", "OvcpGame"), ("LevelMeter {", "LevelMeter"), ("image://art/", "ArtProvider")];
    assert_eq!(given, is.map(|(a, b)| (a.to_string(), b.to_string())));
}
