#include "names.h"
#include "deckkeys.h"

#include "ovcprules.h"
#include "words.h"

#include <QJsonArray>
#include <QRegularExpression>
#include <algorithm>
#include <cmath>

namespace Deck {

QJsonObject Face::json() const {
    QJsonObject o{{"label", label}, {"sub", sub}, {"big", big}, {"icon", icon}, {"color", color},
                  {"lit", lit}, {"gray", gray}, {"press", press}};
    if (meter())
        o["meter"] = fill;
    return o;
}

QList<int> freeRows(const QList<Face> &faces, int cols) {
    QList<int> out;
    for (int r = 0; cols > 0 && (r + 1) * cols <= faces.size(); ++r)
        if (std::all_of(faces.begin() + r * cols, faces.begin() + (r + 1) * cols, [](const Face &f) { return f.blank() && f.sub.isEmpty(); }))
            out << r + 1;
    return out;
}

Face meterFace(int col, int cols, double peak, double top) {
    Face f;
    const double wide = -MeterLow / cols;
    f.from = MeterLow + col * wide;
    f.to = f.from + wide;
    f.fill = qBound(0, qRound((peak - f.from) / wide * MeterSteps), MeterSteps);
    if (top > MeterLow && top > f.from && (top <= f.to || col == cols - 1))
        f.peak = qBound(1, qRound((top - f.from) / wide * MeterSteps), MeterSteps);
    return f;
}

std::optional<QString> color(const QString &s) {
    static const QRegularExpression re("^#[0-9a-fA-F]{6}$");
    const QString t = s.trimmed();
    if (!re.match(t).hasMatch())
        return std::nullopt;
    return t.toLower();
}

bool pathData(const QString &s) {
    if (s.size() < 2 || s.size() > 2000 || !(s.startsWith('M') || s.startsWith('m')))
        return false;
    static const QString allowed = "MmLlHhVvCcSsQqTtAaZz0123456789.,+-eE ";
    return std::all_of(s.begin(), s.end(), [](QChar c) { return allowed.contains(c); });
}

std::optional<QString> icon(const QString &s) {
    const QString t = s.trimmed();
    if (Icons.contains(t) || pathData(t))
        return t;
    return std::nullopt;
}

QString mmss(double seconds) {
    const qint64 s = qint64(std::ceil(std::max(0.0, seconds)));
    return QString("%1:%2").arg(s / 60).arg(s % 60, 2, 10, QChar('0'));
}

// ---------- the state ----------

LaneState Lane::state() const {
    if (foreground)
        return foreground->paused ? LaneState::Paused : LaneState::Playing;
    if (suspended)
        return LaneState::Covered;
    if (cue || !waiting.isEmpty())
        return LaneState::Cued;
    return LaneState::Empty;
}

QString Lane::clip() const {
    if (foreground)
        return foreground->clip;
    if (suspended)
        return suspended->clip;
    if (cue)
        return cue->first;
    return waiting.value(0);
}


static std::optional<Song> song(const QJsonValue &v) {
    if (!v.isObject())
        return std::nullopt;
    const QJsonObject o = v.toObject();
    if (!o.value("clip").isString())
        return std::nullopt;
    return Song{o.value("clip").toString(), o.value("position").toInteger(), o.value("length").toInteger(), o.value("paused").toBool()};
}

static QStringList clips(const QJsonValue &v) {
    QStringList out;
    for (const QJsonValue &e : v.toArray())
        if (e.toObject().value("clip").isString())
            out << e.toObject().value("clip").toString();
    return out;
}

QString State::title(const QString &clip) const {
    const QString t = titles.value(clip);
    return t.isEmpty() ? OvcpRules::title(clip) : t;
}

State State::from(const QJsonObject &channels) {
    State st;
    st.channels = channels;
    for (auto c = channels.begin(); c != channels.end(); ++c) {
        bool ok = false;
        const int ch = c.key().toInt(&ok);
        if (!ok)
            continue;
        const QJsonObject chan = c->toObject();
        st.duck.insert(ch, chan.value("duck").toDouble(1.0));
        const QJsonObject layers = chan.value("layers").toObject();
        for (auto l = layers.begin(); l != layers.end(); ++l) {
            const int layer = l.key().toInt(&ok);
            if (!ok)
                continue;
            const QJsonObject o = l->toObject();
            Lane x;
            x.ch = ch;
            x.layer = layer;
            x.json = o;
            x.name = o.value("name").toString();
            x.foreground = song(o.value("foreground"));
            x.suspended = song(o.value("suspended"));
            const QJsonObject bg = o.value("background").toObject();
            if (bg.value("clip").isString())
                x.cue = qMakePair(bg.value("clip").toString(), bg.value("length").toInteger());
            x.waiting = clips(o.value("waiting"));
            x.played = clips(o.value("played"));
            x.color = Deck::color(o.value("color").toString());
            x.icon = Deck::icon(o.value("icon").toString());
            st.lanes << x;
        }
    }
    st.position = [lanes = st.lanes](const QString &addr) -> qint64 {
        for (const Lane &l : lanes)
            if (l.addr() == addr)
                return l.foreground ? l.foreground->position : l.suspended ? l.suspended->position : 0;
        return 0;
    };
    return st;
}

QList<const Lane *> State::sorted() const {
    QList<const Lane *> v;
    for (const Lane &l : lanes)
        v << &l;
    std::sort(v.begin(), v.end(), [](const Lane *a, const Lane *b) { return a->ch != b->ch ? a->ch < b->ch : a->layer > b->layer; });
    return v;
}

const Lane *State::lane(const QString &addr) const {
    for (const Lane &l : lanes)
        if (l.addr() == addr)
            return &l;
    return nullptr;
}

bool State::ducked() const {
    return std::any_of(duck.begin(), duck.end(), [](double d) { return d < 0.999; });
}

std::optional<qint64> State::left(const QString &addr) const {
    const Lane *l = lane(addr);
    if (!l)
        return std::nullopt;
    if (mixLeft)
        return mixLeft(addr);
    const std::optional<Song> &s = l->foreground ? l->foreground : l->suspended;
    if (!s || s->length <= 0)
        return std::nullopt;
    return std::max<qint64>(0, s->length - (position ? position(addr) : s->position));
}

// ---------- the keys ----------

const QList<Model> &models() {
    static const QList<Model> all{{"xl", "Stream Deck XL", 8, 4, 96},
                                  {"mk2", "Stream Deck (15 keys)", 5, 3, 72},
                                  {"neo", "Stream Deck Neo", 4, 2, 96},
                                  {"mini", "Stream Deck Mini", 3, 2, 80},
                                  {"pedal", "Stream Deck Pedal", 3, 1, 0}};
    return all;
}

const Model &model(const QString &id) {
    for (const Model &m : models())
        if (m.id == id)
            return m;
    return models().first();
}

QString fnName(const QString &fn) {
    const QHash<QString, QString> names{
        {"", Words::tr("Nothing")},          {"pad", Words::tr("Shortcut")}, {"stop-music", Words::tr("Stop music")},
        {"stop-now", Words::tr("Stop now")}, {"pause", Words::tr("Pause")},      {"announce", Words::tr("Announce")},         {"now-lane", Words::tr("Now playing")},
        {"now-title", Words::tr("Title")},   {"now-left", Words::tr("Time left")}, {"commands", Words::tr("Commands")},
        {"headphones", Words::tr("Headphones")},
        {"arm-cut", Words::tr("Transition: Cut")}, {"arm-crossfade", Words::tr("Transition: Crossfade, 4 s")}, {"arm-beat", Words::tr("Transition: On the beat")}, {"arm-next", Words::tr("Transition: the next in turn")},
        {"alert", Words::tr("Alerts")}};
    return names.value(fn, fn);
}

QStringList Binding::lines() const {
    QStringList out;
    for (const QString &l : commands.split('\n'))
        if (const QString t = l.trimmed(); !t.isEmpty())
            out << t;
    return out;
}

QJsonObject Binding::json() const {
    QJsonObject o{{"fn", fn}};
    if (!name.isEmpty())
        o["name"] = name;
    if (!icon.isEmpty())
        o["icon"] = icon;
    if (!commands.isEmpty())
        o["commands"] = commands;
    return o;
}

Binding Binding::from(const QJsonObject &o) {
    Binding b(o.value("fn").toString());
    if (b.fn == "sfx") // from before the sound effects were shortcuts as the others (#264)
        b.fn = "pad";
    if (b.fn == "hand-over") // from before a transition was armed (#419)
        b.fn = "arm-next";
    if (!Fns.contains(b.fn))
        return {};
    b.name = o.value("name").toString();
    b.icon = Deck::icon(o.value("icon").toString()).value_or("");
    b.commands = o.value("commands").toString();
    return b;
}

/// The keys that steer the music, on a row of so many: the more room, the more of them; Stop now at the end.
static QStringList steering(int cols) {
    static const QList<QStringList> rows{{"stop-music"},
                                         {"stop-music", "stop-now"},
                                         {"stop-music", "announce", "stop-now"},
                                         {"stop-music", "announce", "now-left", "stop-now"},
                                         {"stop-music", "pause", "announce", "now-left", "stop-now"},
                                         {"stop-music", "pause", "announce", "now-title", "now-left", "stop-now"},
                                         {"stop-music", "pause", "announce", "now-lane", "now-title", "now-left", "stop-now"},
                                         {"stop-music", "pause", "announce", "now-lane", "now-title", "now-left", "", "stop-now"}};
    return rows[std::clamp(cols, 1, int(rows.size())) - 1];
}

Bindings standard(int cols, int rows) {
    QStringList fns;
    if (rows == 1) {
        // the Pedal's three, pressed without looking: Stop music never beside Pause
        fns = cols == 3 ? QStringList{"pause", "announce", "stop-music"} : steering(cols);
    } else {
        fns = QStringList(cols, "pad") + steering(cols) + QStringList(cols * (rows - 2), "pad");
        // the transitions at the left of the lowest row, where that takes no shortcut's place (#419)
        if (cols >= 8 && rows >= 4)
            fns = fns.first(fns.size() - cols) + QStringList{"arm-cut", "arm-crossfade", "arm-beat"} + QStringList(cols - 3, "pad");
    }
    return Bindings(fns.begin(), fns.end());
}

Bindings fromBefore(const QString &id, const QStringList &saved) {
    if (saved.size() != model(id).keys())
        return {};
    Bindings out;
    for (const QString &f : saved)
        out << (f == "commands" ? Binding() : Binding::from({{"fn", f}}));
    return out;
}

QStringList pads(const State &st, const Bindings &layoutIn) {
    const Bindings layout = layoutIn.isEmpty() ? standard() : layoutIn;
    QStringList k(layout.size());
    QList<int> keys;
    for (int i = 0; i < layout.size(); ++i)
        if (layout[i].fn == "pad")
            keys << i;
    QStringList all;
    if (st.shown) {
        for (const QString &id : *st.shown)
            if (st.laneOf(id) || (st.own.contains(id) && st.own[id].lane.isEmpty()))
                all << id;
    } else {
        for (const Lane *l : st.sorted())
            all << l->addr();
    }
    for (int i = 0; i < std::min(keys.size(), all.size()); ++i)
        k[keys[i]] = all[i];
    return k;
}

QString padCommand(const Lane &l) {
    switch (l.state()) {
    case LaneState::Playing:
        return "STOP " + l.addr() + " MIX 800";
    case LaneState::Empty:
        return {};
    default:
        return "PLAY " + l.addr();
    }
}

QStringList stoppable(const State &st) { return OvcpRules::stoppableLanes(st.channels); }

const Lane *top(const State &st) {
    const QList<const Lane *> all = st.sorted();
    for (const Lane *l : all)
        if (l->foreground && !l->foreground->paused)
            return l;
    for (const Lane *l : all)
        if (l->foreground)
            return l;
    return nullptr;
}

QStringList action(const View &v, int key) {
    const Bindings layout = v.layout();
    if (!v.connected || key < 0 || key >= layout.size())
        return {};
    const State &st = *v.state;
    if (const QString addr = pads(st, layout).value(key); !addr.isEmpty()) {
        const Lane *l = st.laneOf(addr);
        const QString c = l ? padCommand(*l) : QString();
        return c.isEmpty() ? QStringList() : QStringList{c};
    }
    const QString fn = layout[key].fn;
    if (fn == "stop-music")
        return OvcpRules::stopCommands(st.channels);
    if (fn == "stop-now")
        return OvcpRules::stopNowCommands(st.channels);
    if (fn.startsWith("arm-"))
        return {OvcpRules::armCommand(fn == "arm-crossfade" ? "crossfade 4000" : fn == "arm-beat" ? "beat 8" : fn.mid(4), v.transition)};
    if (fn == "pause") {
        if (const Lane *l = top(st))
            return {QString("%1 %2").arg(l->foreground->paused ? "RESUME" : "PAUSE", l->addr())};
        return {};
    }
    if (fn == "announce")
        return OvcpRules::announceCommands(st.channels, std::clamp(v.announce, 0, 100));
    if (fn == "commands")
        return layout[key].lines();
    return {};
}

/// A sound effect by its name, else a song.
static QPair<QString, QString> soundLook(const QString &name) {
    const QString n = name.toLower();
    auto has = [&](std::initializer_list<const char *> ws) {
        return std::any_of(ws.begin(), ws.end(), [&](const char *w) { return n.contains(QString::fromUtf8(w)); });
    };
    if (has({"air"}))
        return {"play", "warn"};
    if (has({"horn"}))
        return {"play", "home"};
    if (has({"drum", "clap", "trum"}))
        return {"play", "acc"};
    if (has({"cheer", "chant", "crowd", "fans"}))
        return {"puck", "warm"};
    if (has({"whistle", "vissl", "buzz", "bell", "klock"}))
        return {"whistle", "pen"};
    if (has({"siren"}))
        return {"auto", "ok"};
    return {"play", "acc"};
}

QPair<QString, QString> laneLook(const QString &name) {
    const QString n = name.toLower();
    auto has = [&](std::initializer_list<const char *> ws) {
        return std::any_of(ws.begin(), ws.end(), [&](const char *w) { return n.contains(QString::fromUtf8(w)); });
    };
    if (has({"horn"})) // a goal horn is a horn
        return soundLook(name);
    if (has({"away"}))
        return {"goal", "away"};
    if (has({"goal", "mål"}))
        return {"goal", "home"};
    if (has({"pause", "break", "paus"}))
        return {"pause", "pause"};
    if (has({"penalt", "utvisning"}))
        return {"whistle", "pen"};
    if (has({"power"}))
        return {"pp", "warn"};
    if (has({"crowd", "sfx", "publik"}))
        return {"puck", "warm"};
    if (has({"interm", "warm", "period"}))
        return {"zamboni", "ok"};
    return soundLook(name);
}

QPair<QString, QString> look(const Lane &l) {
    const auto [i, c] = laneLook(l.name);
    return {l.icon.value_or(i), l.color.value_or(c)};
}

static Face face(const QString &label, const QString &icon, const QString &color) {
    Face f;
    f.label = label;
    f.icon = icon;
    f.color = color;
    f.press = true;
    return f;
}

static QString leftText(const State &st, const QString &addr) {
    const std::optional<qint64> left = st.left(addr);
    return left ? mmss(*left / 1000.0) : QString();
}

static Face padFace(const State &st, const Lane &l) {
    const auto [icon, color] = look(l);
    const QString left = leftText(st, l.addr());
    Face f = face(l.name.isEmpty() ? Words::tr("Shortcut") : l.name, icon, color);
    const LaneState shown = l.leaving && !l.foreground ? LaneState::Playing : l.state();
    switch (shown) {
    case LaneState::Playing:
        f.sub = left.isEmpty() || !l.foreground ? Words::tr("Playing") : Words::tr("%1 left").arg(left);
        break;
    case LaneState::Paused:
        f.sub = Words::tr("Paused");
        break;
    case LaneState::Covered:
        f.sub = Words::tr("Covered");
        break;
    case LaneState::Cued:
        // past the songs whose files are gone (#217)
        f.sub = OvcpRules::laneView(l.json).label + " · " + st.title(OvcpRules::laneView(l.json).clip);
        break;
    case LaneState::Empty:
        f.sub = Words::tr("Nothing cued");
        break;
    }
    f.lit = shown == LaneState::Playing;
    f.gray = shown == LaneState::Empty;
    return f;
}

QList<Face> faces(const View &v) {
    const State &st = *v.state;
    const Bindings layout = v.layout();
    // the faces of the functions, by name; then each key takes its function's
    QHash<QString, Face> k;

    const bool idle = stoppable(st).isEmpty();
    k["stop-music"] = face(Words::tr("Stop music"), "fade", "warn");
    k["stop-music"].sub = Words::tr("Fade out");
    k["stop-music"].gray = idle;
    k["stop-now"] = face(Words::tr("Stop now"), "", "danger");
    k["stop-now"].sub = Words::tr("No fade");
    k["stop-now"].gray = OvcpRules::stopNowCommands(st.channels).isEmpty(); // it ends a fade that is still heard too (#280)
    // the symbol alone, white while it is armed (#419); the one in turn shows what is
    const QString armed = v.transition.value("kind").toString("cut");
    for (const QString kind : {"cut", "crossfade", "beat"}) {
        k["arm-" + kind] = face("", kind == "cut" ? "tcut" : kind == "crossfade" ? "tfade" : "tbeat", "#eef4f5");
        k["arm-" + kind].lit = kind == armed;
    }
    k["arm-next"] = k.value("arm-" + armed);
    const Lane *t = top(st);
    const bool paused = t && t->foreground && t->foreground->paused;
    if (paused) {
        k["pause"] = face(Words::tr("Resume"), "play", "ok");
        k["pause"].lit = true;
    } else {
        k["pause"] = face(Words::tr("Pause"), "pause", "acc");
    }
    k["pause"].gray = !t;
    // red while the music is down: it must not be left so
    k["announce"] = st.ducked() ? face(Words::tr("Announcing"), "", "danger") : face(Words::tr("Announce"), "", "blue");
    if (st.ducked()) {
        double level = 1.0;
        for (double d : st.duck)
            level = std::min(level, d);
        k["announce"].lit = true;
        k["announce"].sub = Words::tr("Music at %1%").arg(qRound(level * 100));
    } else {
        k["announce"].sub = v.talks ? Words::tr("Hold to talk") : QString(v.announceHold ? Words::tr("Hold · to %1%") : Words::tr("Music to %1%")).arg(v.announce);
    }

    k["headphones"] = face(Words::tr("Headphones"), "", "acc");
    k["headphones"].lit = v.ears && (v.listening || v.hearing);
    k["headphones"].gray = !v.ears;
    k["headphones"].sub = !v.ears ? Words::tr("None set up") : v.listening ? Words::tr("Press a shortcut") : v.hearing ? Words::tr("Press to stop") : Words::tr("Hold to listen");

    k["alert"] = face(Words::tr("Alerts"), "bell", "warn");
    if (v.alert.isEmpty()) {
        k["alert"].sub = Words::tr("None now");
        k["alert"].gray = true;
    } else {
        k["alert"].icon.clear();
        k["alert"].label = v.alert;
        k["alert"].big = v.alertTime;
        k["alert"].lit = v.flash;
    }

    // Now playing, over three keys.
    if (t && t->foreground) {
        const auto [icon, color] = look(*t);
        auto info = [&](const QString &label) {
            Face f;
            f.label = label;
            f.color = color;
            return f;
        };
        k["now-lane"] = info(t->name);
        k["now-lane"].icon = icon;
        k["now-lane"].sub = t->foreground->paused ? Words::tr("Paused") : Words::tr("Now playing");
        k["now-title"] = info(st.title(t->foreground->clip));
        k["now-title"].sub = Words::tr("Title");
        const QString left = leftText(st, t->addr());
        k["now-left"] = info("");
        k["now-left"].big = left.isEmpty() ? "–:––" : left;
        k["now-left"].sub = Words::tr("Left");
    } else {
        auto info = [](const QString &label) {
            Face f;
            f.label = label;
            f.color = "mute";
            f.gray = true;
            return f;
        };
        k["now-lane"] = info(Words::tr("Now"));
        k["now-lane"].icon = "play";
        k["now-lane"].sub = Words::tr("Nothing plays");
        k["now-left"] = info("");
        k["now-left"].big = "–:––";
        k["now-left"].sub = Words::tr("Left");
    }

    if (!v.connected) {
        // the now-playing key says why nothing acts
        k["now-lane"] = Face{};
        k["now-lane"].label = Names::product();
        k["now-lane"].sub = Words::tr("Not connected");
        k["now-lane"].color = "warn";
    }
    QList<Face> out;
    const QStringList p = pads(st, layout);
    for (int key = 0; key < layout.size(); ++key) {
        const Binding &b = layout[key];
        Face f;
        if (!p[key].isEmpty()) {
            const State::Pad own = st.own.value(p[key]);
            if (const Lane *l = st.laneOf(p[key])) {
                f = padFace(st, *l);
                if (v.ears && v.heard == l->addr())
                    f.sub = Words::tr("In headphones");
            } else {
                f = face(own.name, own.icon, "acc");
                f.sub = Words::tr("Automation");
            }
            if (!own.name.isEmpty())
                f.label = own.name;
            if (!own.icon.isEmpty())
                f.icon = own.icon;
            if (!own.color.isEmpty())
                f.color = own.color;
            if (own.more)
                f.label += " +"; // it does something else too
        } else if (b.fn == "commands") {
            f = face(b.name.isEmpty() ? Words::tr("Commands") : b.name, b.icon, "acc");
            f.gray = b.lines().isEmpty();
            f.sub = f.gray ? Words::tr("Nothing to send") : QString();
        } else {
            f = k.value(b.fn);
        }
        if (!v.connected) {
            // nothing acts without the server: every key gray
            f.press = f.lit = false;
            f.gray = !f.blank() && b.fn != "now-lane";
        }
        out << f;
    }
    return out;
}

} // namespace Deck
