//! The songs of the venues a DJ plans for (#178): the lists that `MEDIA EXPORT` made there, read on the DJ's own computer.
//!
//! A venue's song is a clip of its own here, `venue:MARK`, after the mark of the venue's file: it is that file a plan points
//! at, wherever the plan is opened. Its file is not on this computer, so it is heard through the Spotify track the DJ confirmed for it
//! (`STREAMING MATCH`), and behaves as one: one at a time, never measured. Without one it can be planned with, not heard.
//! Only what the lists say is kept; nothing of Spotify's goes into them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use crate::words::{PREFIX, mark_of};

use crate::words::ClipInfo;

/// The most songs of a list that are read.
const MOST: usize = 50_000;

/// A venue's list, as `MEDIA EXPORT` writes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct List {
    pub format: String,
    pub version: u32,
    pub venue: String,
    /// Unix seconds.
    pub made: u64,
    pub songs: Vec<Song>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Song {
    /// Its name in the venue's music folder.
    pub clip: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    pub length: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isrc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
}

/// Every list read, one a venue, and the one planned for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Venues {
    pub version: u32,
    #[serde(default)]
    pub using: Option<String>,
    pub lists: Vec<List>,
}

/// Read a list. It comes from a file on a stick, so nothing in it is trusted: a song without a mark that can be a name is left
/// out, as nothing could point at it.
pub fn parse(json: &str) -> Result<List, String> {
    let mut l: List = serde_json::from_str(json).map_err(|e| format!("not a venue's songs: {e}"))?;
    if l.format != "ovdj-songs" {
        return Err("not a venue's songs".into());
    }
    if l.version != 1 {
        return Err(format!("made by a newer {}", ovdj_names::PRODUCT));
    }
    let clean = |s: &str, most: usize| s.chars().filter(|c| !c.is_control()).take(most).collect::<String>().trim().to_string();
    l.venue = clean(&l.venue, 60);
    if l.venue.is_empty() || l.venue.eq_ignore_ascii_case("NONE") {
        return Err("the venue has no name".into());
    }
    if l.songs.len() > MOST {
        return Err(format!("more than {MOST} songs"));
    }
    let name = |m: &str| (1..=64).contains(&m.len()) && m.chars().all(|c| c.is_ascii_alphanumeric() || "-_/".contains(c));
    l.songs.retain(|s| s.mark.as_deref().is_some_and(name));
    for s in &mut l.songs {
        s.title = clean(&s.title, 300);
        s.artist = s.artist.as_deref().map(|a| clean(a, 300)).filter(|a| !a.is_empty());
        s.isrc = s.isrc.take().filter(|i| i.len() == 12 && i.chars().all(|c| c.is_ascii_alphanumeric()));
    }
    Ok(l)
}

impl Venues {
    fn at(&self, venue: &str) -> Option<usize> {
        self.lists.iter().position(|l| l.venue.to_lowercase() == venue.to_lowercase())
    }

    /// A list read takes the place of the venue's older one, and is the one planned for.
    pub fn put(&mut self, list: List) {
        self.using = Some(list.venue.clone());
        match self.at(&list.venue) {
            Some(i) => self.lists[i] = list,
            None => self.lists.push(list),
        }
    }

    /// Plan for this venue, or for none; false: there is no such one.
    pub fn plan_for(&mut self, venue: Option<&str>) -> bool {
        let found = venue.map(|v| self.at(v));
        match found {
            None => self.using = None,
            Some(None) => return false,
            Some(Some(i)) => self.using = Some(self.lists[i].venue.clone()),
        }
        true
    }

    pub fn remove(&mut self, venue: &str) -> bool {
        let Some(i) = self.at(venue) else { return false };
        let gone = self.lists.remove(i);
        if self.using.as_ref() == Some(&gone.venue) {
            self.using = None;
        }
        true
    }

    /// Every venue, by name: `{"venue","made","songs"}`, and `"using": true` for the one planned for.
    pub fn json(&self) -> Vec<Value> {
        let mut v: Vec<&List> = self.lists.iter().collect();
        v.sort_by_key(|l| l.venue.to_lowercase());
        v.iter()
            .map(|l| {
                let mut o = json!({"venue": l.venue, "made": l.made, "songs": l.songs.len()});
                if self.using.as_ref() == Some(&l.venue) {
                    o["using"] = true.into();
                }
                o
            })
            .collect()
    }

    /// The songs of every venue as clips. One that several have is one song; the newest list says what it is.
    pub fn songs(&self) -> BTreeMap<String, ClipInfo> {
        let mut lists: Vec<&List> = self.lists.iter().collect();
        lists.sort_by_key(|l| l.made);
        let songs = lists.iter().flat_map(|l| l.songs.iter().map(move |s| (l.made, s)));
        songs
            .filter_map(|(made, s)| {
                let mark = s.mark.clone()?;
                let info = ClipInfo {
                    length: s.length,
                    title: Some(s.title.clone()),
                    artist: s.artist.clone(),
                    isrc: s.isrc.clone(),
                    mark: Some(mark.clone()),
                    added: made,
                    ..Default::default()
                };
                Some((format!("{PREFIX}{mark}"), info))
            })
            .collect()
    }

    /// What the venue planned for has: its songs' marks, and their names there. None when no venue is planned for.
    pub fn there(&self) -> Option<There> {
        let l = &self.lists[self.at(self.using.as_deref()?)?];
        Some(There { marks: l.songs.iter().filter_map(|s| s.mark.clone()).collect(), clips: l.songs.iter().map(|s| s.clip.clone()).collect() })
    }
}

/// See [`Venues::there`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct There {
    pub marks: BTreeSet<String>,
    pub clips: BTreeSet<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(venue: &str, made: u64, marks: &[&str]) -> String {
        let songs: Vec<Value> = marks.iter().map(|m| json!({"clip": format!("goals/{m}"), "title": m, "length": 1000, "mark": m})).collect();
        json!({"format": "ovdj-songs", "version": 1, "venue": venue, "made": made, "songs": songs}).to_string()
    }

    /// Requirements: RP-119.
    #[test]
    fn a_list_is_read_with_care() {
        let l = parse(&list(" Rink\u{7} One ", 5, &["m1", "no good", "", "m2"])).unwrap();
        assert_eq!((l.venue.as_str(), l.songs.len()), ("Rink One", 2), "a mark that cannot be a name is left out");
        for bad in [
            "",
            "[]",
            "{}",
            r#"{"format":"rinkdj-game-type","version":1,"venue":"a","made":1,"songs":[]}"#,
            &list(" ", 1, &[]),
            &list("none", 1, &[]),
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse(&list("a", 1, &[]).replace("\"version\":1", "\"version\":2")).unwrap_err().contains("newer"));
    }

    /// Requirements: RP-119.
    #[test]
    fn one_list_a_venue_and_one_planned_for() {
        let mut v = Venues::default();
        v.put(parse(&list("Rink One", 5, &["m1", "m2"])).unwrap());
        v.put(parse(&list("Rink Two", 6, &["m2", "m3"])).unwrap());
        assert_eq!(v.songs().keys().collect::<Vec<_>>(), ["venue:m1", "venue:m2", "venue:m3"], "one both have is one song");
        assert_eq!(v.using.as_deref(), Some("Rink Two"), "the one read last");
        v.put(parse(&list("rink one", 9, &["m1"])).unwrap());
        assert_eq!(
            v.json(),
            [json!({"venue": "rink one", "made": 9, "songs": 1, "using": true}), json!({"venue": "Rink Two", "made": 6, "songs": 2})]
        );
        assert!(v.there().unwrap().marks.contains("m1") && !v.there().unwrap().marks.contains("m3"));
        assert!(!v.plan_for(Some("Rink Three")) && v.plan_for(Some("RINK TWO")));
        assert!(v.there().unwrap().clips.contains("goals/m3"));
        assert!(v.remove("Rink Two") && !v.remove("Rink Two"));
        assert_eq!((v.using.clone(), v.there()), (None, None));
    }
}
