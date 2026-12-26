#pragma once
// The Stream Deck's keys (requirements/04-sd-stream-deck.md, SD-13, SD-14, SD-17 to SD-19, SD-21, SD-24 to SD-26): what
// each key shows and sends, worked out from the OVCP state alone, as the In-game screen has it (OvcpGame: the lanes with
// the duck of the last MIXER event, where each song is). The lane pads follow the web screen's rules
// (clients/ovcp-web/app.js); the commands are OvcpRules'.
//
//  0  1  2  3  4  5  6  7    lane pads, by channel, the highest layer first
//  8  9 10 11 12 13 14 15    Stop music, Pause/Resume, Announce | now playing: lane, title, time left | · | Stop now
// 16 … 31                    more lane pads
//
// That is the standard layout of 8 × 4 keys. The keys are a grid of columns and rows (#139), and what each does is set
// in Setup's deck editor (a Binding): a View says which.

#include <QHash>
#include <QJsonObject>
#include <QList>
#include <QMap>
#include <QString>
#include <QStringList>
#include <functional>
#include <optional>

namespace Deck {

constexpr int Cols = 8, Rows = 4, Keys = Cols * Rows;
/// The skins a deck is drawn in (the desktop client's, skins.json).
inline const QStringList Skins{"lcars", "solarized-dark", "solarized-light"};
/// The built-in lane icons of OVCP (`ICON name`, ovcp/src/gametype.rs), which the deck draws with its own pictures.
inline const QStringList Icons{"music", "crowd", "mic", "puck", "net", "pause", "whistle", "bolt", "burst",
                               "horn", "drum", "bell", "loop", "trophy", "swap", "flag", "star", "clock"};

/// What a key shows. Colours are skin tokens (`home`, `acc`, …) or a lane's own `#rrggbb`.
struct Face {
    QString label;
    /// A second, smaller line: the song cued, a hint.
    QString sub;
    /// Large text, for numbers: the score, the clock, time left.
    QString big;
    /// An icon name of the deck's set, one of OVCP's lane icons, or a lane's own SVG path data.
    QString icon;
    QString color;
    /// Lit: the lane that plays, a switch that is on.
    bool lit = false;
    /// Gray: nothing to act on.
    bool gray = false;
    /// Pressing it does something.
    bool press = false;
    /// The beat (#406), 0 to 4, and a goal's burst, 1 to 10 (0: none): the edge that moves on a key.
    int beat = 0, burst = 0;
    /// A piece of the level meter (#406): from and to where on it, dBFS; up to where it is filled, and the highest recent peak, in
    /// thirtieths of the key (peak -1: not on this one). No piece while from == to.
    double from = 0, to = 0;
    int fill = 0, peak = -1;
    bool meter() const { return from < to; }

    bool blank() const { return label.isEmpty() && big.isEmpty() && icon.isEmpty(); }
    bool operator==(const Face &) const = default;
    QJsonObject json() const;
};

/// A lane's colour: `#rrggbb` in lower case; anything else is none.
std::optional<QString> color(const QString &s);
/// SVG path data for a 24 × 24 box, as OVCP lets it through: path commands, numbers, commas and spaces only.
bool pathData(const QString &s);
/// A lane's icon as the deck takes it: a built-in name, or path data; anything else is none.
std::optional<QString> icon(const QString &s);
/// m:ss, rounded up, so 0:00 is the end.
QString mmss(double seconds);

struct Song {
    QString clip;
    qint64 position = 0, length = 0;
    bool paused = false;
};

enum class LaneState { Playing, Paused, Covered, Cued, Empty };

struct Lane {
    int ch = 0, layer = 0;
    QString name;
    std::optional<Song> foreground, suspended;
    /// The cue (entry 1): its clip and length when known.
    std::optional<QPair<QString, qint64>> cue;
    QStringList waiting;
    /// Played, newest first.
    QStringList played;
    std::optional<QString> color, icon;
    /// It was stopped, and is heard until it has faded out (#266): shown as playing, pressed as the lane is.
    bool leaving = false;
    /// The lane as the server gave it.
    QJsonObject json;

    QString addr() const { return QString("%1-%2").arg(ch).arg(layer); }
    LaneState state() const;
    /// The song the pad shows: the one sounding, paused or covered, else the cue (or the first waiting).
    QString clip() const;
};

/// The server's state as far as the deck shows it.
struct State {
    /// The streaming tracks' own names, by clip; without one a song's name is made from its clip.
    QHash<QString, QString> titles;
    QString title(const QString &clip) const;
    QList<Lane> lanes;
    /// Channel → duck level (1.0: not ducked).
    QMap<int, double> duck;
    /// The channels as the server gave them (the commands are worked out from these).
    QJsonObject channels;
    /// Where a lane's song is now, in ms; by default where the state said it was.
    std::function<qint64(const QString &)> position;
    /// What is left, when the app knows better than the song's own end: a mix's.
    std::function<std::optional<qint64>(const QString &)> mixLeft;

    /// From the state's `channels` ({"1": {"duck", "layers": {…}}}).
    static State from(const QJsonObject &channels);
    /// The shortcuts that get a key, by ID, in the app's order; none: every lane, as sorted(). A lane's own has the lane's address.
    std::optional<QStringList> shown;
    /// A shortcut that is not just its lane's (#351): the lane it shows, if any, and a name and look of its own.
    struct Pad {
        QString lane, name, icon, color;
        bool more = false; // it does something else too
    };
    QHash<QString, Pad> own;
    const Lane *laneOf(const QString &id) const { return lane(own.contains(id) ? own[id].lane : id); }
    /// By channel, the highest layer first (as the web screen lists them).
    QList<const Lane *> sorted() const;
    const Lane *lane(const QString &addr) const;
    bool ducked() const;
    /// Time left of the song `addr` plays or holds, in ms, when its length is known.
    std::optional<qint64> left(const QString &addr) const;
};

/// A deck model: its keys, cols × rows, and how large their pictures are (0: keys without screens, the Pedal).
struct Model {
    QString id, name;
    int cols = 8, rows = 4, px = 96;
    int keys() const { return cols * rows; }
};
/// The decks OV DJ Desktop knows: xl, mk2 (15 keys), neo, mini, pedal.
const QList<Model> &models();
/// The model by id; the XL for one not known.
const Model &model(const QString &id);
/// What a key can do, by name; "" is nothing. "pad": the lane pads, in order; "commands": OVCP lines of one's own.
inline const QStringList Fns{"",         "pad",       "stop-music", "stop-now", "pause",
                             "announce", "now-lane", "now-title", "now-left",   "commands", "headphones", "arm-cut", "arm-crossfade", "arm-beat", "arm-next", "alert"};
/// A function in words, for the editor.
QString fnName(const QString &fn);

/// What a key of the grid is set to do. The name, the icon and the OVCP lines are those of a "commands" key.
struct Binding {
    QString fn;
    QString name, icon, commands;
    Binding(const QString &f = {}) : fn(f) {}
    Binding(const char *f) : fn(f) {}
    bool operator==(const Binding &) const = default;
    /// The OVCP lines, in order, without the empty ones.
    QStringList lines() const;
    QJsonObject json() const;
    /// From the settings; a function not known (any more) is nothing.
    static Binding from(const QJsonObject &o);
};
using Bindings = QList<Binding>;
/// The standard layout of a grid, row by row.
Bindings standard(int cols = Cols, int rows = Rows);
/// The layout kept for a model before there was a grid (#88: a function per key), for that model's size; the keys
/// whose function is gone do nothing. Empty when it is not one.
Bindings fromBefore(const QString &model, const QStringList &saved);

struct View {
    const State *state;
    /// Connected to the OVCP server and subscribed.
    bool connected = true;
    /// Announce lowers the music to this many per cent.
    int announce = 20;
    /// Announce lowers the music only while its key is down.
    bool announceHold = false;
    /// What each key does; empty: the standard layout of 8 × 4.
    Bindings keys = {};
    /// The operator's headphones (#90): there are any; their key is held down, so that a pad is listened to rather than
    /// played; and the pad that is heard ("" for none) and whether anything is.
    bool ears = false, listening = false;
    QString heard = {};
    bool hearing = false;
    /// This computer's microphone is ready (#158): Announce is held to talk.
    bool talks = false;
    /// What a script tells now (#414), with the time left; and whether the key is bright at this moment of its flashing.
    QString alert = {}, alertTime = {};
    bool flash = false;
    /// The transition that is armed (#419), as the server says it.
    QJsonObject transition = {};
    Bindings layout() const { return keys.isEmpty() ? standard() : keys; }
    /// The function of a key ("" for none, or no such key).
    QString fn(int key) const { return layout().value(key).fn; }
};

/// Keys of the standard layout of 8 × 4.
enum Key {
    StopMusic = 8, Pause = 9, Announce = 10, NowLane = 11, NowTitle = 12, NowLeft = 13, StopNow = 15,
    /// The first of the keys with more lane pads.
    More = 16,
};

/// The shortcut on each key, by ID, a lane's own by the lane's address (empty for none), for the layout (the standard one of 8 × 4 by default).
QStringList pads(const State &st, const Bindings &layout = {});
/// A tap on a lane pad: a playing one stops (fading); any other plays. Empty for nothing to play.
QString padCommand(const Lane &l);
/// The lanes Stop music and Stop now act on, the lowest layer first on each channel.
QStringList stoppable(const State &st);
/// The lane that sounds on top: the first playing one, else the first paused one.
const Lane *top(const State &st);
/// The commands pressing `key` sends now, in order; none for a key that only shows something.
QStringList action(const View &v, int key);
/// A lane key's pictogram and colour: the lane's own, else picked by its name.
QPair<QString, QString> look(const Lane &l);
QPair<QString, QString> laneLook(const QString &name);
/// The keys, row by row, left to right, as many as the layout has.
QList<Face> faces(const View &v);

/// The level meter's range, dBFS, where its colours change, and in how many steps a key is filled.
constexpr double MeterLow = -48, MeterYellow = -18, MeterRed = -6;
constexpr int MeterSteps = 30;
/// The rows of a grid with `cols` columns on which no key shows anything, from 1.
QList<int> freeRows(const QList<Face> &faces, int cols);
/// Key `col` of a meter `cols` keys wide, at a peak and a highest recent peak, dBFS.
Face meterFace(int col, int cols, double peak, double top);

} // namespace Deck
