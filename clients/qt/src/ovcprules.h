#pragma once
// The operator rules of the OVCP In-game screen, apart from the screen so they can be tested: the same as the web
// screen's (clients/ovcp-web/app.js, requirements/05-rw-ovcp-web.md). `channels` is the state's channel map
// ({"1": {"duck": 1.0, "layers": {"60": lane}}}), a lane as SUBSCRIBE and INFO give it.

#include <functional>
#include <optional>
#include <QDateTime>
#include <QVariantList>
#include <QJsonObject>
#include <QList>
#include <QMap>
#include <QString>
#include <QStringList>

namespace OvcpRules {

/// Is any channel ducked?
bool anyDucked(const QJsonObject &channels);
/// Announce: duck every channel to `pct` %, or bring every channel back when one is ducked.
QStringList announceCommands(const QJsonObject &channels, int pct);
/// Duck every channel to `pct` % (`on`), or bring every channel back, whatever they are now.
QStringList duckCommands(const QJsonObject &channels, int pct, bool on);
/// The lanes that sound or are covered (also paused), as "ch-layer", the lowest layer first on each channel.
QStringList stoppableLanes(const QJsonObject &channels);
/// Stop music: each of them fades out, the lowest layer first (a covered lane goes before the one above it).
QStringList stopCommands(const QJsonObject &channels);
/// Stop now: each of them cut at once.
QStringList stopNowCommands(const QJsonObject &channels);
/// STOP commands once per lane, the lowest layer first on each channel.
QStringList stopOrder(const QStringList &commands);
/// A tap on a pad: a playing pad stops (as Stop music does); any other plays.
QString padCommand(const QString &state, const QString &addr);
/// Only read marks and output mutes (both idempotent) are sent again by themselves after a reconnect; music
/// commands wait for the operator.
bool resendsItself(const QString &command);

/// A channel as the screens show it (#264): a group of lanes. Those in the same group take turns, groups play together.
struct Group {
    int ch;
    QString name;
};
/// The channels by their numbers; one without a name of its own is "Channel n".
QList<Group> groups(const QJsonObject &channels);
/// Where a new lane of the channel goes ("ch-layer"): 10 above the highest there, so it covers the others and the music comes
/// back after it. Empty for no such channel.
QString newLane(const QJsonObject &channels, int ch);
/// Where a lane goes that is put between two of the channel's, `above` covering it and it covering `below` (empty: none);
/// without a free place between them as a new one.
QString laneBetween(const QJsonObject &channels, int ch, const QString &above, const QString &below);

/// The Game sheet's default height: 5 event rows, 4 on windows under 800 px tall.
int sheetDefaultHeight(int windowHeight);
/// "Lastname, First" (as OVR writes coaches and officials) → "First Lastname".
QString personName(const QString &name);

struct LineupRow {
    /// The read mark's key: "#19" (a number, never a name), "c0" for a coach.
    QString key;
    QString number; // empty for a coach
    QString name;
    QString pos;
};
struct LineupGroup {
    QString label;
    QList<LineupRow> rows;
};
/// A team's line-up in read-out order: goalies, line 1, 2, 3…, players without a line, coaches last; within a line
/// the forwards before the defence.
QList<LineupGroup> readoutOrder(const QJsonObject &team);
/// "ready" when OVR has the line-up; else "missing" from 10 min before the start (`start` ms, -1 unknown), "pending".
QString lineupState(const QJsonObject &team, qint64 start, qint64 now);
/// A game's start today from "HH:MM", in ms since the epoch; -1 when it is not a time.
qint64 startOf(const QString &hhmm, qint64 now);

/// A small stable hash of a string (as the web screen's, so a song gets the same picture there and here).
quint32 hash(const QString &s);

/// One song of what a press plays (#98): its part of the song, and when that starts, all ms.
struct MixPart {
    QString clip;
    qint64 from = 0, end = 0, at = 0;
    /// The crossfade it comes in with; 0 is a cut.
    qint64 fade = 0;
    bool operator==(const MixPart &) const = default;
};
/// The songs that follow each other by themselves around the one a lane plays: some in Played, some waiting.
struct Mix {
    QList<MixPart> parts;
    /// The part that plays.
    int now = 0;
    qint64 length = 0;
    /// The place in the mix, from the place in the song that plays.
    qint64 position(qint64 inSong) const;
};
/// Empty when the lane plays nothing. `length` gives a clip's length, 0 when not known.
Mix mixOf(const QJsonObject &lane, const std::function<qint64(const QString &)> &length);
/// When something came, short: "12 s ago", "5 min ago", then the time, with the day when it was not today.
QString since(const QDateTime &then, const QDateTime &now);
/// A clip's title from its name: "goals/rock-the-rink" → "Rock The Rink".
QString title(const QString &clip);
/// m:ss
QString mmss(qint64 ms);

/// What a slot pad shows: its state (playing, suspended, cued, empty), its song and the word for the state.
struct LaneView {
    QString st;
    QString clip;
    QString label;
    /// The file of its next song is gone (#217).
    bool gone = false;
};
LaneView laneView(const QJsonObject &lane);
/// One lane going over to another (#220): `LANE SET addr THEN to …`, as the lane at `addr` says it.
struct HandOver {
    /// Empty without a hand-over.
    QString addr, to;
    /// The other lane's name, icon and colour.
    QString name, icon, color;
    /// It is set to go over on the beat, and whether it will: two songs that do not fit cross over as any other.
    bool beat = false, onBeat = false;
    /// How long: beats, or ms.
    int n = 0;
    /// The other lane has a song: a press can do it, once the lane plays.
    bool can = false;
    /// How, and why not on the beat: "on the beat", "a crossfade: tempos too far apart".
    QString how;
    /// The button's line: "To Break music, on the beat", or why it is gray.
    QString says;
};
/// What lane `addr` is set to do, whatever it plays.
HandOver handOverOf(const QString &addr, const QJsonObject &channels);
/// What a press of Hand over does now: of the lanes that play, the one on top that can.
HandOver handsOver(const QJsonObject &channels);
/// What arms a transition (#419): "cut", "crossfade 4000", "beat 8"; "next" goes from the one armed `now` to Cut, a crossfade of 4 s and
/// 8 beats in turn.
QString armCommand(const QString &how, const QJsonObject &now);
/// Has the lane played this clip already (its cover is gray then)?
bool played(const QJsonObject &lane, const QString &clip);
/// The game clock within its period: `clock` is the total time ("27:00" is 7:00 into the 2nd period).
QString clockInPeriod(const QString &clock, const QJsonValue &period, const QJsonObject &format = {});
/// How the game is played (#289), as the server says it; 3 × 20 with a server that does not.
struct GameFormat {
    int periods = 3, length = 1200, intermission = 0;
    /// -1: there is one, of unknown length; 0: none; else its seconds.
    int overtime = -1;
    bool shootout = true;
};
GameFormat gameFormat(const QJsonObject &format);
/// "3 periods of 20 min, then overtime and a shootout. Intermission 15 min."
QString formatSays(const GameFormat &f);
/// The period after this one, and what it is called; 0 when there is none.
int nextPeriod(const QJsonValue &period, const GameFormat &f);
/// What feeds a section of the match (#191): `section` is "gametime" or "matchdata", `adapter` "ovr" or "off"
/// (none: the score is by hand, there is no match data); `state` is "ok", "waiting" (nothing read yet) or "stale" (no answer: what was read last stays). `ovr` is the
/// server's OVR connection, for a server that does not say.
struct Feed {
    QString adapter, state;
    bool ovr() const { return adapter == "ovr"; }
};
Feed feedOf(const QJsonObject &match, const QJsonObject &ovr, const QString &section);
/// As the screens say it: "By hand" (no adapter), "OVR", "Waiting for OVR", "No answer from OVR".
QString feedText(const Feed &f);
/// "mm:ss" → seconds; -1 when it is not one.
int seconds(const QString &mmss);

/// A pad's pictogram and its colour's name, by the lane's name.
QPair<QString, QString> slotIcon(const QString &name);
/// A lane's pictogram and colour: the lane's own (`icon`, `color`, #49), else picked by its name (a colour's name
/// then, such as "violet"; a lane's own colour is "#rrggbb"). An icon is a built-in name or SVG path data.
QPair<QString, QString> lookOf(const QJsonObject &lane);

/// AUTO plays the lane's next song when one ends; where a hand-over is set the other shortcut comes instead (#220).
bool goesOn(const QJsonObject &lane);

/// The songs of a lane in the order it plays them from the start (as GAMETYPE GET gives them): Played oldest first
/// (st "x"), the song playing or paused or covered ("p"), the cue ("n"), what waits ("w"). `entry` is the song's
/// place for MOVE and CLEAR (1 is the cue), 0 for a played or playing one.
struct LaneSong {
    QString clip;
    QString st;
    int entry = 0;
    bool missing = false;
    /// It starts by itself after the one before (`AUTO`, #98).
    bool joined = false;
    /// The entry as the server gives it: its part, how it starts, its fade.
    QJsonObject e = {};
    /// Its place in the lane's plan, 1 the first: the order on the screen, for `CUE`, `MOVE … PLAN` and the like.
    int place = 0;
};
/// A lane's songs in the order of its plan, which is the order it plays them in, unless it shuffles or another song was
/// chosen while one plays: the server then gives each its place. A preview is not one of them (#82).
QList<LaneSong> laneSongs(const QJsonObject &lane);
/// What one press plays (#98): a song and those joined to it. `first` and `size` are its place among laneSongs().
struct LaneMix {
    /// "x" played, "p" playing, "n" next, "w" waiting.
    QString st;
    int first = 0, size = 0;
    /// Its songs that can be moved or removed: the first one's entry (0: none) and how many.
    int entry = 0, count = 0;
};
QList<LaneMix> laneMixes(const QList<LaneSong> &songs);
/// LOADBG for a played entry, as it was: its part of the song and how it starts.
QString loadAgain(const QString &addr, const QJsonObject &entry, int at);
/// The songs of a lane's plan as the server gives them: the n-th is at n - 1.
QJsonArray planOf(const QJsonObject &lane);
/// LOADBG that puts an edited song in the place of the `at`-th of the plan.
QString loadEdited(const QString &addr, const QJsonObject &entry, int at);
/// Why a lane does not move now (#316): it plays, waits between two songs, is paused, or is covered
/// and comes back; as the server has it for LANE MOVE. A song that a stop holds (HOLD) is in no way. Empty: it moves.
QString laneStuck(const QJsonObject &lane);
/// What a lane has, told apart: the song, its part and how it starts and ends; not whether it has played.
QString songKey(const QJsonObject &entry);
/// Are two plans the same songs, in the same order, set up the same?
bool samePlan(const QJsonArray &a, const QJsonArray &b);
/// The lanes back to other plans (#315): the commands, or none when it would change a song that plays, or the rest of its mix.
/// A song that is somewhere in them already is moved, so that it still has played or not. `now` has every lane in `to`.
std::optional<QStringList> plansTo(const QMap<QString, QJsonObject> &now, const QMap<QString, QJsonArray> &to);
/// Two parts of a song on each other as one (#315): when the second (`at`, 1 the first) follows with a clean cut just where the first ends.
/// Empty when they are not. A whole song again, of `length` ms, has no part of its own.
QJsonObject healed(const QJsonArray &plan, int at, qint64 length);
/// An entry joined to the song before it by a "cut", a "mix" (crossfade) or a "delay" of `ms`, or by "end": it waits for a
/// press. Spotify plays one song at a time, so between two of its songs a cut or a mix is a delay.
QJsonObject joinedBy(QJsonObject entry, const QString &kind, qint64 ms, const QJsonObject &before);
/// The part of a song an entry plays, ms: from `start` to `end`, of `length` (0: not known, and then `end` may be 0 too). `in`
/// and `out` are what the lane has for the song without a part of its own; `out` 0: to its end.
struct Extent {
    qint64 start = 0, end = 0, length = 0, in = 0, out = 0;
};
using Room = std::function<Extent(const QJsonObject &entry)>;
/// A crossfade over the cut between two songs (#341), in the middle of it: the first plays on past the cut, `over` ms, and the
/// second begins `sooner`. Where one of them has no more sound the other gives the rest, so that the lane keeps its length;
/// where neither has, it ends with the first, and the lane gets shorter. No longer than the songs allow: `ms` is what it is.
struct Crossing {
    qint64 ms = 0, over = 0, sooner = 0;
};
/// `held`: the first plays, and cannot be changed.
Crossing crossingOf(const Extent &a, const Extent &b, qint64 ms, bool held);
/// Puts it between two entries that meet with a cut; the second keeps how far it reaches past it (`past`).
void cross(QJsonObject &a, QJsonObject &b, qint64 ms, const Room &room, bool held = false);
/// And takes it away: both have their part again as it was, and meet in the cut.
void uncross(QJsonObject &a, QJsonObject &b, const Room &room);
/// The commands that move one song without the rest of its mix: song `n` of the plan `from` to the place of song `at` (counted
/// before anything moves) of `to`, joined to the song before it there, or a mix of its own. The songs it leaves stay
/// a mix.
/// `here` and `beyond` say how much there is of a song on the two lanes, for the crossfades over a cut (#341).
QStringList moveAlone(const QString &from, const QJsonArray &entries, int n, const QString &to, const QJsonArray &there, int at, bool joined,
                      const Room &here = {}, const Room &beyond = {});
/// LOADBG for every song of a plan that is not as it `was`.
QStringList planEdits(const QString &addr, const QJsonArray &was, const QJsonArray &now);
/// The song a lane previews now (`PLAY … PREVIEW`), else empty.
QString previewClip(const QJsonObject &lane);
/// Hearing a lane's plan in the headphones (#90), on their lane `ear`: from song `place`, from `from` ms in it (below 0: from
/// where it starts on its lane), with the songs joined to it, as a press would play them. Spotify plays one song at a time:
/// one of its songs is heard alone, and what is heard ends before one. Empty when there is no such song.
QStringList hearCommands(const QString &ear, const QJsonObject &lane, int place, qint64 from);
/// Only how song `place` follows the one before it: the last seconds of that one, the crossfade or the pause, and the first of
/// this one. Empty when it waits for a press, or either is Spotify's.
QStringList hearJoinCommands(const QString &ear, const QJsonObject &lane, int place, const std::function<qint64(const QString &)> &length);
/// A start point moved by `deltaMs`, kept within the song (0 to its length less 1 s; no upper bound when unknown).
/// With an end point, pass it as the length: the start stays a second before it.
qint64 nudged(qint64 startMs, qint64 deltaMs, qint64 lengthMs);
/// An end point moved by `deltaMs` (#77), kept a second after the start point; at or past the song's length it is
/// the length (no end point: ENDPOINT … NONE).
qint64 endNudged(qint64 endMs, qint64 deltaMs, qint64 startMs, qint64 lengthMs);
/// `MATCH SET HOMENAME … HOMECODE … AWAYNAME … AWAYCODE …` (#77): the teams by hand; an empty short form is left out,
/// so the server makes one from the name.
QString teamsCommand(const QString &homeName, const QString &homeCode, const QString &awayName, const QString &awayCode);

/// What a setup lacks, in words, or empty: no channels (the venue's default.toml), or no pads yet.
QString setupNote(const QJsonObject &channels, bool known);

/// A game type's preview (#49), from the server's GAMETYPE CHECK answer and the file: its name and description,
/// the pads after (name, icon, colour, pad), the pads gone (their "ch-layer"), the songs the music folder lacks
/// ("Pad: clip") and whether the music must stop first.
struct GameTypePreview {
    QString name, description;
    QList<QJsonObject> after; // {name, icon, color, pad}
    QStringList gone;
    QStringList missing;
    bool mustStop = false;
};
GameTypePreview gameTypePreview(const QJsonObject &file, const QJsonObject &plan);
/// A file name for a preset: its name as it is, without what a file name cannot have ("F14 - Brinken.json").
QString gameTypeFile(const QString &name);
/// The reason in a refusal ("403 GAMETYPE ERROR lane 1-20 …" → "lane 1-20 …"), in words for the operator.
QString refusalReason(const QString &head);

/// The sound outputs: a channel's standby (#60), as the web screen's standbyPlan. A channel's `outputs` is
/// [{output, name, state, muted, error}]; the first is its main output, the others standbys.
struct StandbyLost {
    bool any = false;    // a channel is not heard: its unmuted outputs are lost or missing
    QString from, state, error;
    QString to;          // the first muted output that is ok; empty: no standby (the usual lost banner)
    QStringList cmds;    // unmute the standby, then mute the lost outputs, for every channel losing the same one
};
struct StandbyOn {
    bool any = false;    // a channel is heard on a standby while its main output is muted
    QString main, mainState, on;
    bool back = false;   // the main output is ok again: switching back is offered (never done by itself)
    QStringList cmds;    // unmute the main output, then mute the standby
};
struct StandbyPlan {
    StandbyLost lost;
    StandbyOn standby;
};
StandbyPlan standbyPlan(const QJsonObject &channels);

} // namespace OvcpRules
