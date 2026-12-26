//! The media folder (feature `media`), as in CasparCG: songs are files in one folder on the server, and this
//! scanner indexes it by itself. Clients don't import files.
//!
//! - A clip's name is its path in the folder without the extension: `goals/rock-the-rink.mp3` is
//!   `goals/rock-the-rink`. Subfolders group the songs.
//! - Title, artist and length come from the tags (lofty); a file without a title is named after the file.
//! - The index is cached as JSON in the data folder, keyed by path, size and modification time, so a restart
//!   reads only the files that changed.
//! - A file that is gone stays in the index, missing, with its hash. A file that turns up with the same content
//!   under another name, now or later, is the same clip renamed, and the lanes follow it.
//! - The content hash is SHA-256 over the size and the first and last 64 KiB: cheap on large files and on
//!   network shares, and enough to tell songs apart.
//! - [`watch`] scans again a moment after the folder changes, so a copied file shows in CLS within 2 s.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lofty::prelude::*;
use notify::Watcher as _;
use notify::event::{AccessKind, AccessMode, EventKind, MetadataKind, ModifyKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::grid::Grid;
use crate::sound::Loudness;
use crate::words::{ClipInfo, MediaChange};

/// The files that are songs, by extension (any case).
pub const EXTENSIONS: &[&str] = &["mp3", "flac", "ogg", "oga", "wav", "m4a", "aac", "opus"];
/// The cache's file name in the data folder.
pub const CACHE_FILE: &str = "media-index.json";
/// How long the folder must be quiet before it is scanned again.
pub const QUIET: Duration = Duration::from_millis(300);
/// The longest a scan waits for the folder to be quiet (a long copy still shows its finished files).
pub const MAX_WAIT: Duration = Duration::from_millis(1500);

/// How often the first look says how far it is.
const PROGRESS: Duration = Duration::from_millis(500);

const EDGE: u64 = 64 * 1024;
const CACHE_VERSION: u32 = 1;
/// What is read from a file's tags: an entry of the cache from before something new was, is read again.
const READS: u32 = 4;

/// One file in the index.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// The path in the media folder, with `/`.
    pub file: String,
    pub size: u64,
    /// Modification time, nanoseconds since 1970.
    pub mtime: u64,
    pub hash: String,
    /// Milliseconds.
    pub length: u64,
    pub title: Option<String>,
    pub artist: Option<String>,
    /// How loud it is, once measured ([`crate::loudness`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loudness: Option<Loudness>,
    /// The genre tag (#134).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// Beats a minute, from the tag or measured ([`crate::tempo`]); 0: measured, and none found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<u32>,
    /// Where its beats are, measured with the loudness (#220); none in it: it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beats: Option<Arc<Grid>>,
    /// The recording's code, from the tag (#176): 12 letters and digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isrc: Option<String>,
    /// Who wrote it, from the tag (#232).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composer: Option<String>,
    /// Who released it, from the tag (#232).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// When it was first seen, seconds since 1970; the file's own time for those there from the beginning.
    #[serde(default)]
    pub added: u64,
    /// [`READS`] when it was read.
    #[serde(default)]
    pub reads: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
}

impl Entry {
    fn info(&self) -> ClipInfo {
        ClipInfo {
            length: self.length,
            title: self.title.clone(),
            artist: self.artist.clone(),
            art: None,
            style: self.style.clone(),
            tempo: self.tempo.filter(|t| *t > 0),
            beats: self.beats.clone().filter(|b| !b.beats.is_empty()),
            isrc: self.isrc.clone(),
            composer: self.composer.clone(),
            label: self.label.clone(),
            mark: Some(self.hash.clone()),
            added: self.added,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Cache {
    version: u32,
    clips: BTreeMap<String, Entry>,
}

/// The index of the media folder: clip name → file and what its tags say.
pub struct MediaIndex {
    root: PathBuf,
    cache: Option<PathBuf>,
    clips: BTreeMap<String, Entry>,
    /// The cache is not as the index is: it is written only then (#449).
    unsaved: bool,
    /// How many files the last scan read; the rest came from the cache.
    pub reads: usize,
}

impl MediaIndex {
    /// The index of `root`, from the cache in `data` when there is one. [`MediaIndex::scan`] looks at the files.
    pub fn open(root: &Path, data: Option<&Path>) -> MediaIndex {
        let cache = data.map(|d| d.join(CACHE_FILE));
        let clips = cache
            .as_ref()
            .and_then(|c| fs::read(c).ok())
            .and_then(|b| serde_json::from_slice::<Cache>(&b).ok())
            .filter(|c| c.version == CACHE_VERSION)
            .map(|c| c.clips);
        MediaIndex { root: root.into(), cache, unsaved: clips.is_none(), clips: clips.unwrap_or_default(), reads: 0 }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The clips there are, for `Core.media`.
    pub fn clips(&self) -> BTreeMap<String, ClipInfo> {
        self.clips.iter().filter(|(_, e)| !e.missing).map(|(c, e)| (c.clone(), e.info())).collect()
    }

    /// The clips whose file is gone, for `Core.missing`.
    pub fn missing(&self) -> impl Iterator<Item = &str> {
        self.clips.iter().filter(|(_, e)| e.missing).map(|(c, _)| c.as_str())
    }

    pub fn entry(&self, clip: &str) -> Option<&Entry> {
        self.clips.get(clip)
    }

    /// The file a clip plays from, for the sound edge. None for a missing clip.
    pub fn path(&self, clip: &str) -> Option<PathBuf> {
        self.clips.get(clip).filter(|e| !e.missing).map(|e| self.root.join(&e.file))
    }

    /// A file not measured yet and not among `bad` (clip, file, when it was changed, its tempo if known), how many are measured,
    /// and of how many that can be.
    #[allow(clippy::type_complexity)]
    pub fn unmeasured(&self, bad: &HashSet<(String, u64)>) -> (Option<(String, PathBuf, u64, Option<u32>)>, usize, usize) {
        let ok = || self.clips.iter().filter(|(c, e)| !e.missing && (bad.is_empty() || !bad.contains(&((*c).clone(), e.mtime))));
        // the loudness first: it changes what is heard
        let next = ok()
            .find(|(_, e)| e.loudness.is_none())
            .or_else(|| ok().find(|(_, e)| e.tempo.is_none() || e.beats.is_none()))
            .map(|(c, e)| (c.clone(), self.root.join(&e.file), e.mtime, e.tempo));
        (next, ok().filter(|(_, e)| e.loudness.is_some()).count(), ok().count())
    }

    /// How loud a clip is, how fast, and where its beats are, unless its file changed while it was measured. The tag's tempo
    /// stays. True when the tempo is news.
    pub fn measured(&mut self, clip: &str, mtime: u64, l: Loudness, tempo: Option<u32>, beats: Option<Arc<Grid>>) -> bool {
        let Some(e) = self.clips.get_mut(clip).filter(|e| e.mtime == mtime) else { return false };
        e.loudness = Some(l);
        e.beats = Some(beats.unwrap_or_default());
        self.unsaved = true;
        let news = e.tempo.is_none();
        if news {
            e.tempo = Some(tempo.unwrap_or(0));
        }
        news && tempo.is_some()
    }

    /// Save the cache, when something is new.
    pub fn keep(&mut self) {
        if !self.unsaved {
            return;
        }
        match self.save() {
            Ok(()) => self.unsaved = false,
            Err(e) => eprintln!("media: the cache was not saved: {e}"),
        }
    }

    /// Look at the folder again, save the cache, and say what changed since the last look.
    pub fn scan(&mut self) -> MediaChange {
        let (now, reads) = look(&self.root, &self.clips, &mut |_, _| {});
        self.take_in(now, reads)
    }

    /// What [`look`] saw is the index now: what changed. What was measured while it looked is kept.
    fn take_in(&mut self, mut now: BTreeMap<String, Entry>, reads: usize) -> MediaChange {
        let old = std::mem::take(&mut self.clips);
        for (clip, e) in &mut now {
            if let Some(o) = old.get(clip).filter(|o| o.file == e.file && o.size == e.size && o.mtime == e.mtime) {
                e.loudness = o.loudness.or(e.loudness);
                e.tempo = e.tempo.or(o.tempo);
                e.beats = o.beats.clone().or(e.beats.take());
            }
        }
        self.reads = reads;
        // Clips that are gone now, then those gone before: a new file with the same content is one of them.
        let mut lost: Vec<(&String, &Entry)> = old.iter().filter(|(c, e)| !e.missing && !now.contains_key(*c)).collect();
        let gone = lost.len();
        lost.extend(old.iter().filter(|(c, e)| e.missing && !now.contains_key(*c)));
        let mut found_again = vec![false; lost.len()];
        let mut change = MediaChange::default();
        // a renamed file is as old as it was
        let mut since: Vec<(String, u64)> = Vec::new();
        for (clip, e) in &now {
            match old.get(clip) {
                Some(o) if !o.missing && o == e => {}
                Some(o) if !o.missing => change.added.push((clip.clone(), e.info())),
                _ => {
                    let same = lost.iter().enumerate().position(|(i, (_, o))| !found_again[i] && o.hash == e.hash);
                    if let Some(i) = same {
                        found_again[i] = true;
                        since.push((clip.clone(), lost[i].1.added));
                        change.renamed.push((lost[i].0.clone(), clip.clone()));
                    }
                    change.added.push((clip.clone(), e.info()));
                }
            }
        }
        for (i, (clip, e)) in lost.iter().enumerate() {
            if !found_again[i] {
                if i < gone {
                    change.removed.push((*clip).clone());
                }
                now.insert((*clip).clone(), Entry { missing: true, ..(*e).clone() });
            }
        }
        for (clip, added) in since.into_iter().filter(|(_, a)| *a > 0) {
            if let Some(e) = now.get_mut(&clip) {
                e.added = added;
            }
            if let Some((_, i)) = change.added.iter_mut().find(|(c, _)| *c == clip) {
                i.added = added;
            }
        }
        self.unsaved |= now != old;
        self.clips = now;
        self.keep();
        change
    }

    fn save(&self) -> io::Result<()> {
        let Some(path) = &self.cache else { return Ok(()) };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let cache = Cache { version: CACHE_VERSION, clips: self.clips.clone() };
        // Written aside and renamed, so a crash never leaves half a cache.
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&cache)?)?;
        fs::rename(&tmp, path)
    }
}

/// The files in `root` now, by clip, and how many of them had to be read: the rest are in `old` as they are. It takes minutes
/// for a big folder on a slow disk, so it needs no index: songs start meanwhile. `progress` gets how many are read, and of how many.
fn look(root: &Path, old: &BTreeMap<String, Entry>, progress: &mut dyn FnMut(usize, usize)) -> (BTreeMap<String, Entry>, usize) {
    let mut found = Vec::new();
    walk(root, root, &mut found);
    found.sort();
    let today = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let by_file: HashMap<&str, &Entry> = old.values().map(|e| (e.file.as_str(), e)).collect();
    let known = |f: &Found| by_file.get(f.file.as_str()).filter(|e| e.size == f.size && e.mtime == f.mtime && e.reads == READS);
    let of = found.iter().filter(|f| known(f).is_none()).count();
    let mut now: BTreeMap<String, Entry> = BTreeMap::new();
    let (mut reads, mut tried) = (0, 0);
    for f in found {
        if let Some(e) = now.get(&f.clip) {
            eprintln!("media: {} and {} are both clip {}; {} is left out", e.file, f.file, f.clip, f.file);
            continue;
        }
        let e = match known(&f) {
            Some(e) => Entry { missing: false, ..(**e).clone() },
            None => {
                progress(tried, of);
                tried += 1;
                let before = by_file.get(f.file.as_str());
                match read(&root.join(&f.file), &f) {
                    Ok(mut e) => {
                        reads += 1;
                        // there from the beginning, or before this was kept: the file's own time
                        e.added = before.map(|b| b.added).filter(|a| *a > 0).unwrap_or(if old.is_empty() || before.is_some() {
                            e.mtime / 1_000_000_000
                        } else {
                            today
                        });
                        e
                    }
                    Err(err) => {
                        // Maybe still being copied: tried again at the next scan.
                        eprintln!("media: {} left out: {err}", f.file);
                        continue;
                    }
                }
            }
        };
        now.insert(f.clip, e);
    }
    (now, reads)
}

/// [`MediaIndex::scan`] of an index that others use: it is held only to take in what was seen, not while the files are read.
pub fn rescan(index: &Mutex<MediaIndex>, progress: &mut dyn FnMut(usize, usize)) -> MediaChange {
    let lock = || index.lock().unwrap_or_else(|p| p.into_inner());
    let (root, old) = {
        let ix = lock();
        (ix.root.clone(), ix.clips.clone())
    };
    let (now, reads) = look(&root, &old, progress);
    lock().take_in(now, reads)
}

/// The sound edge finds files through the index, shared with the watcher.
impl crate::sound::Locate for Arc<Mutex<MediaIndex>> {
    fn path(&self, clip: &str) -> Option<PathBuf> {
        self.lock().unwrap_or_else(|p| p.into_inner()).path(clip)
    }
    fn loudness(&self, clip: &str) -> Option<Loudness> {
        self.lock().unwrap_or_else(|p| p.into_inner()).entry(clip)?.loudness
    }
}

/// A song file seen in the folder.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Found {
    file: String,
    clip: String,
    size: u64,
    mtime: u64,
}

/// The song files under `dir`. Hidden files and folders (a leading `.`) are skipped: partial downloads and
/// the like. Links to files are followed, links to folders are not (no loops).
fn walk(root: &Path, dir: &Path, out: &mut Vec<Found>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for d in rd.flatten() {
        let name = d.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = d.path();
        let Ok(ft) = d.file_type() else { continue };
        if ft.is_dir() {
            walk(root, &path, out);
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else { continue };
        if !EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else { continue };
        if !meta.is_file() {
            continue;
        }
        let Some(file) = path.strip_prefix(root).ok().and_then(|r| r.to_str()).map(|r| r.replace(std::path::MAIN_SEPARATOR, "/")) else {
            eprintln!("media: {} left out: the name is not UTF-8", path.display());
            continue;
        };
        let clip = file[..file.len() - ext.len() - 1].to_string();
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
        out.push(Found { file, clip, size: meta.len(), mtime });
    }
}

/// A song's cover: the picture in the file (the front one, else the first), else one beside it with the same name
/// (`Song.mp3`, `Song.jpg`). None when there is none, or one over 4 MB: it goes to the screens in one line.
pub fn cover(path: &Path) -> Option<Vec<u8>> {
    const MOST: usize = 4 << 20;
    let tagged = lofty::read_from_path(path).ok();
    let mut all = tagged.iter().flat_map(|t| t.tags()).flat_map(|t| t.pictures());
    let first = all.clone().next();
    let front = all.find(|p| p.pic_type() == lofty::picture::PictureType::CoverFront).or(first);
    if let Some(p) = front.filter(|p| !p.data().is_empty() && p.data().len() <= MOST) {
        return Some(p.data().to_vec());
    }
    ["jpg", "jpeg", "png"].iter().map(|e| path.with_extension(e)).find_map(|p| {
        let size = p.metadata().ok()?.len();
        (size > 0 && size <= MOST as u64).then(|| std::fs::read(&p).ok())?
    })
}

/// Read a file's tags and properties, and hash it.
fn read(path: &Path, f: &Found) -> Result<Entry, String> {
    let tagged = lofty::read_from_path(path).map_err(|e| e.to_string())?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let text = |s: Option<std::borrow::Cow<'_, str>>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let title = text(tag.and_then(|t| t.title())).or_else(|| Some(f.clip.rsplit('/').next().unwrap_or(&f.clip).to_string()));
    let artist = text(tag.and_then(|t| t.artist()));
    // the first of several
    let style = text(tag.and_then(|t| t.genre())).and_then(|s| s.split([';', '\0']).map(str::trim).find(|s| !s.is_empty()).map(String::from));
    let bpm =
        |k| tag.and_then(|t| t.get_string(k)).and_then(|s| s.trim().replace(',', ".").parse::<f64>().ok()).filter(|b| (30.0..=300.0).contains(b));
    let tempo = bpm(ItemKey::Bpm).or_else(|| bpm(ItemKey::IntegerBpm)).map(|b| b.round() as u32);
    let isrc = tag.and_then(|t| t.get_string(ItemKey::Isrc)).and_then(isrc);
    let label = tag.and_then(|t| t.get_string(ItemKey::Label).or_else(|| t.get_string(ItemKey::Publisher)));
    let label = label.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let composer = composers(tag.into_iter().flat_map(|t| t.get_strings(ItemKey::Composer)));
    let length = tagged.properties().duration().as_millis() as u64;
    let hash = hash(path, f.size).map_err(|e| e.to_string())?;
    Ok(Entry {
        file: f.file.clone(),
        size: f.size,
        mtime: f.mtime,
        hash,
        length,
        title,
        artist,
        loudness: None,
        beats: None,
        style,
        tempo,
        isrc,
        composer,
        label,
        added: 0,
        reads: READS,
        missing: false,
    })
}

/// Every composer of the tag, `A. Writer, B. Writer`: a file may have them in one field or in several.
fn composers<'a>(tags: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut all: Vec<&str> = Vec::new();
    for c in tags.flat_map(|s| s.split([';', '\0'])).map(str::trim).filter(|s| !s.is_empty()) {
        if !all.contains(&c) {
            all.push(c);
        }
    }
    (!all.is_empty()).then(|| all.join(", "))
}

/// An ISRC as it is written on its own: two letters, three letters or digits, seven digits, in capitals. The first of several;
/// None when it is not one.
fn isrc(tag: &str) -> Option<String> {
    let one = tag.split([';', '/', ',', '\0']).map(str::trim).find(|s| !s.is_empty())?;
    let s: String = one.chars().filter(|c| !matches!(c, '-' | ' ' | '.')).collect::<String>().to_ascii_uppercase();
    let b = s.as_bytes();
    let ok = b.len() == 12
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..5].iter().all(u8::is_ascii_alphanumeric)
        && b[5..].iter().all(u8::is_ascii_digit);
    ok.then_some(s)
}

/// SHA-256 over the size and the first and last 64 KiB (the whole file when it is smaller), 128 bits in hex.
pub fn hash(path: &Path, size: u64) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut h = Sha256::new();
    h.update(size.to_le_bytes());
    let mut buf = vec![0; EDGE.min(size) as usize];
    file.read_exact(&mut buf)?;
    h.update(&buf);
    if size > EDGE {
        let from = size.saturating_sub(EDGE).max(EDGE);
        let mut tail = vec![0; (size - from) as usize];
        file.seek(SeekFrom::Start(from))?;
        file.read_exact(&mut tail)?;
        h.update(&tail);
    }
    Ok(h.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect())
}

/// The data folder as the watcher names it, when it is the music folder or in it.
fn own_folder(root: &Path, data: &Path) -> Option<PathBuf> {
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.into());
    Some(root.join(real(data).strip_prefix(real(root)).ok()?))
}

/// What [`watch`] says of the folder.
#[derive(Debug, PartialEq)]
pub enum News {
    /// The first look: so many of the files that are new or changed are read, and of how many.
    Reading(usize, usize),
    /// The first look is over: what changed since the server last ran.
    Read(MediaChange),
    Changed(MediaChange),
}

/// Look at the folder, on a thread of its own, and then watch it: once it has been quiet for [`QUIET`] (at most [`MAX_WAIT`]
/// after the first change), the index scans again. The watch lasts as long as the returned watcher; with an error the
/// folder is looked at only this once.
pub fn watch(index: Arc<Mutex<MediaIndex>>, mut say: impl FnMut(News) + Send + 'static) -> notify::Result<notify::RecommendedWatcher> {
    let (tx, rx) = mpsc::channel::<()>();
    let (root, own) = {
        let ix = index.lock().expect("index");
        (ix.root.clone(), ix.cache.as_ref().and_then(|c| own_folder(&ix.root, c.parent()?)))
    };
    let w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        let Ok(e) = e else { return };
        // Reading files (the scan itself, or a player) changes nothing; a finished write does.
        let reading = match e.kind {
            EventKind::Access(AccessKind::Close(AccessMode::Write)) => false,
            EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime)) => true,
            _ => false,
        };
        let hidden = e.paths.iter().all(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')));
        // what the server writes in its data folder is no news, when that is in the music folder
        let song = |p: &Path| p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
        let moved = matches!(e.kind, EventKind::Modify(ModifyKind::Name(_)));
        let folder = |p: &Path| p.is_dir() || moved && p.extension().is_none();
        let ours = own.as_ref().is_some_and(|d| e.paths.iter().all(|p| p.starts_with(d) && !song(p) && !folder(p)));
        if !reading && !hidden && !ours {
            let _ = tx.send(());
        }
    })
    .and_then(|mut w| {
        w.watch(&root, notify::RecursiveMode::Recursive)?;
        Ok(w)
    });
    // Watched before it is looked at, so that nothing falls between the two.
    std::thread::spawn(move || {
        let mut told: Option<Instant> = None;
        let change = rescan(&index, &mut |n, of| {
            if told.is_none_or(|t| t.elapsed() >= PROGRESS) {
                told = Some(Instant::now());
                say(News::Reading(n, of));
            }
        });
        say(News::Read(change));
        while rx.recv().is_ok() {
            let first = Instant::now();
            while first.elapsed() < MAX_WAIT && rx.recv_timeout(QUIET).is_ok() {}
            let change = rescan(&index, &mut |_, _| {});
            if !change.is_empty() {
                say(News::Changed(change));
            }
        }
    });
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono 16-bit WAV of `ms` milliseconds at 8 kHz; `seed` makes its content its own.
    fn wav(path: &Path, ms: u32, seed: u8) {
        let rate = 8_000u32;
        let n = rate * ms / 1000;
        let mut b = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + n * 2).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes()); // PCM
        b.extend(1u16.to_le_bytes()); // mono
        b.extend(rate.to_le_bytes());
        b.extend((rate * 2).to_le_bytes());
        b.extend(2u16.to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend((n * 2).to_le_bytes());
        for i in 0..n {
            b.extend(((i as u16).wrapping_mul(seed as u16 + 1)).to_le_bytes());
        }
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b).unwrap();
    }

    fn names(v: &[(String, ClipInfo)]) -> Vec<&str> {
        v.iter().map(|(c, _)| c.as_str()).collect()
    }

    /// Requirements: RP-39, RP-41.
    #[test]
    fn add_remove_and_rename_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        wav(&root.join("goals/rock.wav"), 2_000, 1);
        wav(&root.join("pause/organ.wav"), 1_000, 2);
        fs::write(root.join("goals/notes.txt"), "not a song").unwrap();
        wav(&root.join("goals/.partial.wav"), 500, 3);
        let mut ix = MediaIndex::open(&root, None);
        let ch = ix.scan();
        assert_eq!(names(&ch.added), ["goals/rock", "pause/organ"]);
        let rock = &ch.added[0].1;
        assert_eq!((rock.length, rock.title.as_deref(), rock.artist.as_deref()), (2_000, Some("rock"), None));
        assert_eq!(ix.path("goals/rock"), Some(root.join("goals/rock.wav")));

        // Nothing changed: nothing to say.
        assert_eq!(ix.scan(), MediaChange::default());

        // Moved to another folder: the same clip under a new name.
        fs::create_dir_all(root.join("goals/2027")).unwrap();
        fs::rename(root.join("goals/rock.wav"), root.join("goals/2027/rock.wav")).unwrap();
        let ch = ix.scan();
        assert_eq!(ch.renamed, [("goals/rock".to_string(), "goals/2027/rock".to_string())]);
        assert_eq!(names(&ch.added), ["goals/2027/rock"]);
        assert!(ch.removed.is_empty());
        assert_eq!(ix.path("goals/rock"), None);

        // Removed: missing, and found again under a third name later.
        fs::remove_file(root.join("pause/organ.wav")).unwrap();
        let ch = ix.scan();
        assert_eq!(ch.removed, ["pause/organ"]);
        assert_eq!(ix.missing().collect::<Vec<_>>(), ["pause/organ"]);
        assert!(!ix.clips().contains_key("pause/organ"));
        wav(&root.join("pause/organ-loop.wav"), 1_000, 2);
        let ch = ix.scan();
        assert_eq!(ch.renamed, [("pause/organ".to_string(), "pause/organ-loop".to_string())]);
        assert_eq!(ix.missing().count(), 0);

        // A new file with other content is just new.
        wav(&root.join("pause/organ.wav"), 1_000, 9);
        let ch = ix.scan();
        assert!(ch.renamed.is_empty());
        assert_eq!(names(&ch.added), ["pause/organ"]);
    }

    /// Requirements: RP-92.
    #[test]
    fn a_cover_comes_from_the_file_or_beside_it() {
        use lofty::config::WriteOptions;
        use lofty::picture::{MimeType, Picture, PictureType};
        use lofty::tag::TagExt;
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("a.b song.wav");
        wav(&song, 500, 3);
        assert_eq!(cover(&song), None);
        std::fs::write(dir.path().join("a.b song.jpg"), b"beside").unwrap();
        assert_eq!(cover(&song).unwrap(), b"beside");
        let pic = |kind, data: &[u8]| Picture::unchecked(data.to_vec()).pic_type(kind).mime_type(MimeType::Jpeg).build();
        let mut tag = lofty::tag::Tag::new(lofty::tag::TagType::Id3v2);
        tag.push_picture(pic(PictureType::CoverBack, b"back"));
        tag.push_picture(pic(PictureType::CoverFront, b"front"));
        tag.save_to_path(&song, WriteOptions::default()).unwrap();
        assert_eq!(cover(&song).unwrap(), b"front");
    }

    /// Requirements: RP-39.
    #[test]
    fn tags_give_title_and_artist() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("goals/horn.wav");
        wav(&f, 1_500, 4);
        let mut tag = lofty::tag::Tag::new(lofty::tag::TagType::RiffInfo);
        tag.set_title("Goal Horn".into());
        tag.set_artist("The Rink".into());
        tag.save_to_path(&f, lofty::config::WriteOptions::default()).unwrap();
        let mut ix = MediaIndex::open(dir.path(), None);
        ix.scan();
        let added = ix.clips()["goals/horn"].added;
        assert_eq!(
            ix.clips()["goals/horn"],
            ClipInfo {
                length: 1_500,
                title: Some("Goal Horn".into()),
                artist: Some("The Rink".into()),
                mark: Some(ix.entry("goals/horn").unwrap().hash.clone()),
                added,
                ..Default::default()
            }
        );
    }

    /// Requirements: RP-143.
    #[test]
    fn a_tag_gives_the_writers_and_the_label() {
        let dir = tempfile::tempdir().unwrap();
        for (file, writers, label) in [("a.wav", "A. Writer; B. Writer;A. Writer", " Ice Records "), ("b.wav", " ", "")] {
            let f = dir.path().join(file);
            wav(&f, 1_000, file.as_bytes()[0]);
            let mut tag = lofty::tag::Tag::new(lofty::tag::TagType::Id3v2);
            tag.insert_text(ItemKey::Composer, writers.into());
            tag.insert_text(ItemKey::Label, label.into());
            tag.save_to_path(&f, lofty::config::WriteOptions::default()).unwrap();
        }
        let mut ix = MediaIndex::open(dir.path(), None);
        ix.scan();
        let a = ix.clips()["a"].json("a");
        assert_eq!((&a["composer"], &a["label"]), (&"A. Writer, B. Writer".into(), &"Ice Records".into()));
        let b = &ix.clips()["b"];
        assert_eq!((&b.composer, &b.label), (&None, &None));
    }

    /// Requirements: RP-117.
    #[test]
    fn a_tag_gives_the_isrc_when_it_is_one() {
        let dir = tempfile::tempdir().unwrap();
        for (file, code) in [("a.wav", "se-abc-12-34567"), ("b.wav", "SEABC1234567; USXYZ7654321"), ("c.wav", "unknown")] {
            let f = dir.path().join(file);
            wav(&f, 1_000, file.as_bytes()[0]);
            let mut tag = lofty::tag::Tag::new(lofty::tag::TagType::Id3v2);
            tag.insert_text(ItemKey::Isrc, code.into());
            tag.save_to_path(&f, lofty::config::WriteOptions::default()).unwrap();
        }
        let mut ix = MediaIndex::open(dir.path(), None);
        ix.scan();
        let of = |c: &str| ix.clips()[c].isrc.clone();
        assert_eq!((of("a").as_deref(), of("b").as_deref(), of("c")), (Some("SEABC1234567"), Some("SEABC1234567"), None));
        assert_eq!(ix.clips()["a"].json("a")["isrc"], "SEABC1234567");
    }

    /// Requirements: RP-111.
    #[test]
    fn tags_give_style_and_tempo_and_a_measured_tempo_never_takes_their_place() {
        use lofty::config::WriteOptions;
        use lofty::tag::{Tag, TagType};
        let dir = tempfile::tempdir().unwrap();
        let tagged = |file: &str, kind, style: &str, bpm: &str| {
            let f = dir.path().join(file);
            wav(&f, 1_000, file.len() as u8);
            let mut tag = Tag::new(kind);
            tag.set_genre(style.into());
            tag.insert_text(if kind == TagType::Id3v2 { ItemKey::IntegerBpm } else { ItemKey::Bpm }, bpm.into());
            tag.save_to_path(&f, WriteOptions::default()).unwrap();
        };
        tagged("rock.wav", TagType::Id3v2, "Punk; Rock", "142");
        tagged("none.wav", TagType::Id3v2, " ", "0");
        let mut ix = MediaIndex::open(dir.path(), None);
        ix.scan();
        let of = |ix: &MediaIndex, c: &str| (ix.clips()[c].style.clone(), ix.clips()[c].tempo);
        assert_eq!(of(&ix, "rock"), (Some("Punk".into()), Some(142)));
        assert_eq!(of(&ix, "none"), (None, None), "an empty style and 0 say nothing");
        let l = Loudness { lufs: -14.0, peak: -1.0 };
        let mtime = |ix: &MediaIndex, c: &str| ix.entry(c).unwrap().mtime;
        let (rock, none) = (mtime(&ix, "rock"), mtime(&ix, "none"));
        assert!(!ix.measured("rock", rock, l, Some(71), None), "the tag knows best");
        let beats = Arc::new(Grid { beats: vec![10, 622, 1235], every: 2, first: 1 });
        assert!(ix.measured("none", none, l, Some(98), Some(beats.clone())));
        assert_eq!((ix.clips()["none"].beats.clone(), ix.clips()["rock"].beats.clone()), (Some(beats), None));
        assert_eq!((of(&ix, "rock").1, of(&ix, "none").1), (Some(142), Some(98)));
        assert_eq!(ix.unmeasured(&HashSet::new()), (None, 2, 2));
    }

    /// Requirements: RP-111.
    #[test]
    fn an_index_from_before_is_read_again_and_keeps_what_was_measured() {
        let (dir, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        wav(&dir.path().join("a.wav"), 1_000, 1);
        let mut ix = MediaIndex::open(dir.path(), Some(data.path()));
        ix.scan();
        let mtime = ix.entry("a").unwrap().mtime;
        assert_eq!(ix.entry("a").unwrap().added, mtime / 1_000_000_000, "there from the beginning: the file's own time");
        ix.measured("a", mtime, Loudness { lufs: -14.0, peak: -1.0 }, None, None);
        ix.keep();
        // as a server from before #134 left it
        let path = data.path().join(CACHE_FILE);
        let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let e = old["clips"]["a"].as_object_mut().unwrap();
        for k in ["reads", "added", "tempo", "beats"] {
            e.remove(k);
        }
        fs::write(&path, old.to_string()).unwrap();
        let mut ix = MediaIndex::open(dir.path(), Some(data.path()));
        ix.scan();
        let e = ix.entry("a").unwrap();
        assert_eq!((ix.reads, e.loudness.is_some(), e.tempo, e.added), (1, true, None, mtime / 1_000_000_000));
        assert_eq!(ix.unmeasured(&HashSet::new()).0.map(|n| n.0), Some("a".into()), "its tempo is still to be measured");
        // a file that comes later came now, and one renamed is as old as it was
        let t = fs::File::options().write(true).open(dir.path().join("a.wav")).unwrap();
        t.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000)).unwrap();
        wav(&dir.path().join("b.wav"), 1_000, 2);
        fs::File::options().write(true).open(dir.path().join("b.wav")).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000)).unwrap();
        ix.scan();
        let b = ix.entry("b").unwrap().added;
        assert!(b > 1_700_000_000, "{b}");
        fs::rename(dir.path().join("a.wav"), dir.path().join("c.wav")).unwrap();
        let change = ix.scan();
        assert_eq!(change.renamed, [("a".to_string(), "c".to_string())]);
        assert_eq!((ix.entry("c").unwrap().added, change.added[0].1.added), (mtime / 1_000_000_000, mtime / 1_000_000_000));
    }

    /// Requirements: RP-40.
    #[test]
    fn the_cache_spares_reading_files_again() {
        let dir = tempfile::tempdir().unwrap();
        let (root, data) = (dir.path().join("media"), dir.path().join("data"));
        wav(&root.join("a.wav"), 1_000, 1);
        wav(&root.join("b.wav"), 1_000, 2);
        let mut ix = MediaIndex::open(&root, Some(&data));
        ix.scan();
        assert_eq!(ix.reads, 2);
        assert!(data.join(CACHE_FILE).exists());

        // A restart: the index comes from the cache, and only the changed file is read.
        wav(&root.join("b.wav"), 2_000, 2);
        let mut ix = MediaIndex::open(&root, Some(&data));
        assert_eq!(ix.clips().len(), 2, "known before the scan");
        let ch = ix.scan();
        assert_eq!(ix.reads, 1);
        assert_eq!(names(&ch.added), ["b"]);
        assert_eq!(ix.clips()["b"].length, 2_000);
    }

    /// Requirements: RP-40 (#449).
    #[test]
    fn the_cache_is_written_only_when_something_is_new() {
        let dir = tempfile::tempdir().unwrap();
        wav(&dir.path().join("a.wav"), 1_000, 1);
        let data = dir.path().join("data");
        let file = data.join(CACHE_FILE);
        let mut ix = MediaIndex::open(dir.path(), Some(&data));
        ix.scan();
        let written = |ix: &mut MediaIndex, what: &mut dyn FnMut(&mut MediaIndex)| {
            let _ = fs::remove_file(&file);
            what(ix);
            file.exists()
        };
        assert!(!written(&mut ix, &mut |ix| drop(ix.scan())));
        assert!(!written(&mut ix, &mut |ix| ix.keep()));
        wav(&dir.path().join("b.wav"), 1_000, 2);
        assert!(written(&mut ix, &mut |ix| drop(ix.scan())));
        let mtime = ix.entry("a").unwrap().mtime;
        assert!(written(&mut ix, &mut |ix| {
            ix.measured("a", mtime, Loudness { lufs: -20.0, peak: -3.0 }, Some(120), None);
            ix.keep();
        }));
        fs::remove_file(dir.path().join("b.wav")).unwrap();
        assert!(written(&mut ix, &mut |ix| drop(ix.scan())), "it is missing now");
        ix.unsaved = true;
        ix.keep();
        assert!(!written(&mut MediaIndex::open(dir.path(), Some(&data)), &mut |ix| drop(ix.scan())), "after a restart");
    }

    /// Requirements: RP-40 (#449).
    #[test]
    fn the_data_folder_can_be_in_the_music_folder() {
        for inside in ["data", ""] {
            let dir = tempfile::tempdir().unwrap();
            wav(&dir.path().join("a.wav"), 1_000, 1);
            let data = dir.path().join(inside);
            fs::create_dir_all(&data).unwrap();
            let (tx, rx) = mpsc::channel();
            let _w = watch(Arc::new(Mutex::new(MediaIndex::open(dir.path(), Some(&data)))), move |n| tx.send(n).unwrap()).unwrap();
            while !matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), News::Read(_)) {}
            // the folder is looked at again only when the index is written again, or a song comes
            let file = data.join(CACHE_FILE);
            fs::remove_file(&file).unwrap();
            fs::write(data.join("state.json"), "{}").unwrap();
            std::thread::sleep(MAX_WAIT);
            assert!(!file.exists() && rx.try_recv().is_err(), "{inside:?}");
            wav(&data.join("b.wav"), 500, 2);
            let Ok(News::Changed(ch)) = rx.recv_timeout(Duration::from_secs(5)) else { panic!("{inside:?}") };
            assert_eq!(ch.added.len(), 1);
            // a whole folder that comes, and goes
            let (aside, there) = (tempfile::tempdir_in(dir.path().parent().unwrap()).unwrap(), data.join("Vol. 1"));
            wav(&aside.path().join("x/c.wav"), 500, 3);
            fs::rename(aside.path().join("x"), &there).unwrap();
            let Ok(News::Changed(ch)) = rx.recv_timeout(Duration::from_secs(5)) else { panic!("{inside:?}") };
            assert_eq!(ch.added.len(), 1);
        }
    }

    /// Requirements: RP-41.
    #[test]
    fn a_big_file_hashes_its_edges() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.wav"), dir.path().join("b.wav"));
        wav(&a, 30_000, 5); // 480 KB
        fs::copy(&a, &b).unwrap();
        let size = fs::metadata(&a).unwrap().len();
        assert_eq!(hash(&a, size).unwrap(), hash(&b, size).unwrap());
        let mut bytes = fs::read(&b).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(&b, bytes).unwrap();
        assert_ne!(hash(&a, size).unwrap(), hash(&b, size).unwrap());
    }

    /// Requirements: RP-40.
    #[test]
    fn a_new_file_is_seen_within_two_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let mut ix = MediaIndex::open(dir.path(), None);
        ix.scan();
        let (tx, rx) = mpsc::channel();
        let _w = watch(Arc::new(Mutex::new(ix)), move |n| tx.send(n).unwrap()).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), News::Read(MediaChange::default()), "the first look");
        let changed = || match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(News::Changed(ch)) => ch,
            n => panic!("{n:?}"),
        };
        let t = Instant::now();
        wav(&dir.path().join("sfx/noise.wav"), 500, 6);
        let ch = changed();
        assert_eq!(names(&ch.added), ["sfx/noise"]);
        assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
        fs::remove_file(dir.path().join("sfx/noise.wav")).unwrap();
        let ch = changed();
        assert_eq!(ch.removed, ["sfx/noise"]);
    }

    /// Requirements: RP-113 (#160).
    #[test]
    fn the_index_is_free_while_the_folder_is_read() {
        let dir = tempfile::tempdir().unwrap();
        wav(&dir.path().join("a.wav"), 1_000, 1);
        let ix = Mutex::new(MediaIndex::open(dir.path(), None));
        ix.lock().unwrap().scan();
        for (i, f) in ["b.wav", "c.wav"].iter().enumerate() {
            wav(&dir.path().join(f), 500, i as u8 + 2);
        }
        let mtime = ix.lock().unwrap().entry("a").unwrap().mtime;
        let loud = Loudness { lufs: -20.0, peak: -3.0 };
        let mut seen = Vec::new();
        let change = rescan(&ix, &mut |n, of| {
            seen.push((n, of));
            // a song starts, and one is measured, while others are read
            let mut ix = ix.try_lock().expect("the index is held");
            assert!(ix.path("a").is_some());
            ix.measured("a", mtime, loud, Some(120), None);
        });
        assert_eq!(seen, [(0, 2), (1, 2)]);
        assert_eq!(names(&change.added), ["b", "c"], "a is no news");
        let ix = ix.lock().unwrap();
        assert_eq!((ix.entry("a").unwrap().loudness, ix.entry("a").unwrap().tempo), (Some(loud), Some(120)), "what was measured meanwhile is kept");
    }
}
