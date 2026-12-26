#include "ovcprules.h"
#include "ovcpline.h"
#include "words.h"

#include <QJsonObject>
#include <QDateTime>
#include <QLocale>
#include <QJsonArray>
#include <QRegularExpression>
#include <algorithm>
#include <cmath>

namespace OvcpRules {

static QStringList numericKeys(const QJsonObject &o) {
    QStringList k = o.keys();
    std::sort(k.begin(), k.end(), [](const QString &a, const QString &b) { return a.toInt() < b.toInt(); });
    return k;
}

bool anyDucked(const QJsonObject &channels) {
    for (const QJsonValue &c : channels) {
        const QJsonObject ch = c.toObject();
        if (ch.contains("duck") && ch.value("duck").toDouble(1) < 0.999)
            return true;
    }
    return false;
}

QStringList announceCommands(const QJsonObject &channels, int pct) {
    return duckCommands(channels, pct, !anyDucked(channels));
}

QStringList duckCommands(const QJsonObject &channels, int pct, bool on) {
    QStringList out;
    for (const QString &c : numericKeys(channels))
        out << (on ? QString("MIXER %1 DUCK %2 300").arg(c).arg(pct / 100.0, 0, 'f', 2) : QString("MIXER %1 DUCK 1.0 800").arg(c));
    return out;
}

QStringList stoppableLanes(const QJsonObject &channels) {
    QStringList out;
    for (const QString &c : numericKeys(channels)) {
        const QJsonObject layers = channels.value(c).toObject().value("layers").toObject();
        for (const QString &l : numericKeys(layers)) {
            const QJsonObject lane = layers.value(l).toObject();
            if (lane.value("foreground").isObject() || lane.value("suspended").isObject() || lane.contains("delay") || lane.contains("coming"))
                out << c + "-" + l;
        }
    }
    return out;
}

QStringList stopCommands(const QJsonObject &channels) {
    QStringList out;
    for (const QString &a : stoppableLanes(channels))
        out << "STOP " + a + " MIX 800";
    return out;
}

QStringList stopNowCommands(const QJsonObject &channels) {
    QStringList out;
    for (const QString &a : stoppableLanes(channels))
        out << "STOP " + a + " MIX 0";
    // nothing plays, but something may still fade out: any lane's STOP ends that (#280)
    for (const QString &c : out.isEmpty() ? numericKeys(channels) : QStringList()) {
        const QStringList layers = numericKeys(channels.value(c).toObject().value("layers").toObject());
        if (!layers.isEmpty())
            return {"STOP " + c + "-" + layers.first() + " MIX 0"};
    }
    return out;
}

QStringList stopOrder(const QStringList &commands) {
    QStringList seen, out;
    for (const QString &c : commands) {
        const QString a = c.section(' ', 1, 1);
        if (!seen.contains(a)) {
            seen << a;
            out << c;
        }
    }
    auto lane = [](const QString &c) {
        const QString a = c.section(' ', 1, 1);
        return qMakePair(a.section('-', 0, 0).toInt(), a.section('-', 1, 1).toInt());
    };
    std::stable_sort(out.begin(), out.end(), [&](const QString &x, const QString &y) { return lane(x) < lane(y); });
    return out;
}

QString padCommand(const QString &state, const QString &addr) {
    return state == "playing" ? "STOP " + addr + " MIX 800" : "PLAY " + addr;
}

bool resendsItself(const QString &command) {
    static const QRegularExpression re("^MATCH (UN)?READ |^MIXER \\d+ OUTPUT \\d+ MUTE (ON|OFF)$");
    return re.match(command).hasMatch();
}

QList<Group> groups(const QJsonObject &channels) {
    QList<Group> out;
    for (const QString &c : numericKeys(channels)) {
        const QString name = channels.value(c).toObject().value("name").toString();
        // the server calls one without a name of its own by its number, as a channel (#314)
        out << Group{c.toInt(), name.isEmpty() || name == "Channel " + c ? Words::tr("Bus %1").arg(c) : name};
    }
    return out;
}

QString newLane(const QJsonObject &channels, int ch) {
    const QString c = QString::number(ch);
    if (!channels.contains(c))
        return {};
    const QStringList layers = numericKeys(channels.value(c).toObject().value("layers").toObject());
    return QString("%1-%2").arg(ch).arg(layers.isEmpty() ? 10 : layers.last().toInt() + 10);
}

QString laneBetween(const QJsonObject &channels, int ch, const QString &above, const QString &below) {
    const QJsonObject layers = channels.value(QString::number(ch)).toObject().value("layers").toObject();
    const int up = above.section('-', 1).toInt(), low = below.section('-', 1).toInt();
    if (up > low) { // free places between the two: the middle; at the bottom one step down
        const int n = low ? (up + low) / 2 : up > 10 ? up - 10 : up / 2;
        if (n > low && n < up && !layers.contains(QString::number(n)))
            return QString("%1-%2").arg(ch).arg(n);
    }
    return newLane(channels, ch);
}


int sheetDefaultHeight(int windowHeight) { return windowHeight >= 800 ? 300 : 254; }

QString personName(const QString &name) {
    static const QRegularExpression re(R"(^\s*([^,]+),\s*(.+?)\s*$)");
    const auto m = re.match(name);
    return m.hasMatch() ? m.captured(2) + " " + m.captured(1) : name.trimmed();
}

static QString numberText(const QJsonValue &v) {
    if (v.isDouble())
        return QString::number(v.toInteger());
    return v.toString();
}

QList<LineupGroup> readoutOrder(const QJsonObject &team) {
    QList<LineupGroup> out;
    if (team.isEmpty())
        return out;
    QList<QJsonObject> players;
    for (const QJsonValue &p : team.value("players").toArray())
        players << p.toObject();
    auto row = [](const QJsonObject &p) {
        QStringList n;
        for (const char *k : {"first", "last"})
            if (!p.value(k).toString().isEmpty())
                n << p.value(k).toString();
        const QString num = numberText(p.value("number"));
        return LineupRow{"#" + num, num, n.join(' '), p.value("position").toString()};
    };
    auto fwdFirst = [](QList<QJsonObject> rows) {
        std::stable_sort(rows.begin(), rows.end(), [](const QJsonObject &a, const QJsonObject &b) {
            return (a.value("position").toString() == "D") < (b.value("position").toString() == "D");
        });
        return rows;
    };
    auto group = [&](const QString &label, const QList<QJsonObject> &rows) {
        LineupGroup g{label, {}};
        for (const QJsonObject &p : rows)
            g.rows << row(p);
        out << g;
    };
    QList<QJsonObject> goalies, rest;
    QList<int> lines;
    for (const QJsonObject &p : players) {
        if (p.value("position").toString() == "G")
            goalies << p;
        else if (p.value("line").isNull() || p.value("line").isUndefined())
            rest << p;
        else if (!lines.contains(p.value("line").toInt()))
            lines << p.value("line").toInt();
    }
    std::sort(lines.begin(), lines.end());
    if (!goalies.isEmpty())
        group(Words::tr("GOALIES"), goalies);
    for (int l : lines) {
        QList<QJsonObject> rows;
        for (const QJsonObject &p : players)
            if (p.value("position").toString() != "G" && !p.value("line").isNull() && !p.value("line").isUndefined() && p.value("line").toInt() == l)
                rows << p;
        group(Words::tr("LINE %1").arg(l), fwdFirst(rows));
    }
    if (!rest.isEmpty())
        group(Words::tr("PLAYERS"), fwdFirst(rest));
    const QJsonArray coaches = team.value("coaches").toArray();
    if (!coaches.isEmpty()) {
        LineupGroup g{Words::tr("COACHES"), {}};
        for (int i = 0; i < coaches.size(); ++i) {
            const QJsonObject c = coaches[i].toObject();
            g.rows << LineupRow{QString("c%1").arg(i), {}, personName(c.value("name").toString()), c.value("role").toString()};
        }
        out << g;
    }
    return out;
}

QString lineupState(const QJsonObject &team, qint64 start, qint64 now) {
    if (!team.value("players").toArray().isEmpty() || !team.value("coaches").toArray().isEmpty())
        return "ready";
    return start >= 0 && start - now <= 10 * 60000 ? "missing" : "pending";
}

qint64 startOf(const QString &hhmm, qint64 now) {
    static const QRegularExpression re(R"(^(\d{1,2}):(\d\d)$)");
    const auto m = re.match(hhmm);
    if (!m.hasMatch())
        return -1;
    QDateTime d = QDateTime::fromMSecsSinceEpoch(now);
    d.setTime(QTime(m.captured(1).toInt(), m.captured(2).toInt()));
    return d.toMSecsSinceEpoch();
}

quint32 hash(const QString &s) {
    quint32 h = 2166136261u;
    for (const char32_t c : s.toUcs4()) {
        h ^= quint32(c);
        h *= 16777619u;
    }
    return h;
}

qint64 Mix::position(qint64 inSong) const {
    if (now >= parts.size())
        return 0;
    return std::clamp<qint64>(parts[now].at + inSong - parts[now].from, 0, length);
}

Mix mixOf(const QJsonObject &lane, const std::function<qint64(const QString &)> &length) {
    const QJsonObject fg = lane.value("foreground").isObject() ? lane.value("foreground").toObject() : lane.value("suspended").toObject();
    Mix m;
    if (!fg.value("clip").isString())
        return m;
    const auto automatic = [](const QJsonValue &e) { return e.toObject().value("auto").toBool(); };
    QList<QJsonObject> all{fg};
    if (!fg.value("preview").toBool() && !fg.value("once").toBool()) {
        const QJsonArray played = lane.value("played").toArray(), waiting = lane.value("waiting").toArray();
        for (int i = 0; i < played.size() && automatic(all.first()); ++i)
            all.prepend(played[i].toObject());
        m.now = int(all.size()) - 1;
        QJsonArray next = waiting;
        if (lane.value("background").isObject())
            next.prepend(lane.value("background"));
        for (int i = 0; i < next.size() && automatic(next[i]); ++i)
            all << next[i].toObject();
    }
    const QJsonObject starts = lane.value("starts").toObject(), ends = lane.value("ends").toObject();
    for (int i = 0; i < all.size(); ++i) {
        const QJsonObject &e = all[i];
        MixPart p;
        p.clip = e.value("clip").toString();
        const bool own = e.contains("end");
        // a song alone is drawn whole, with its place in it
        p.from = own || e.contains("seek") ? e.value("seek").toInteger() : all.size() > 1 ? starts.value(p.clip).toInteger() : 0;
        p.end = own ? e.value("end").toInteger() : ends.value(p.clip).toInteger();
        if (i == m.now && e.value("length").toInteger())
            p.end = e.value("length").toInteger(); // the server's: the end point when it has one
        if (p.end <= 0)
            p.end = length(p.clip);
        p.end = std::max(p.end, p.from);
        if (i) {
            const MixPart &was = m.parts.last();
            p.fade = std::min(e.value("mix").toInteger(), was.end / 2); // as the server
            p.at = std::max<qint64>(0, was.at + was.end - was.from - p.fade + e.value("delay").toInteger());
        }
        m.parts << p;
    }
    const MixPart &last = m.parts.last();
    m.length = last.at + last.end - last.from;
    return m;
}

QString since(const QDateTime &then, const QDateTime &now) {
    const qint64 s = std::max<qint64>(0, then.secsTo(now));
    if (s < 60)
        return Words::tr("%1 s ago").arg(s);
    if (s < 3600)
        return Words::tr("%1 min ago").arg(s / 60);
    const QLocale en; // the language chosen (#259)
    if (then.date() == now.date())
        return en.toString(then, "HH:mm");
    return en.toString(then, then.daysTo(now) < 7 ? "ddd HH:mm" : "d MMM");
}

QString title(const QString &clip) {
    if (clip.isEmpty())
        return {};
    QString base = clip.startsWith("spotify:") ? Words::tr("Spotify track") : clip.startsWith("venue:") ? Words::tr("A venue's song") : clip.section('/', -1);
    base.remove(QRegularExpression(R"(\.[a-z0-9]{2,4}$)", QRegularExpression::CaseInsensitiveOption));
    base.replace(" - ", " – "); // artist and song
    base.replace(QRegularExpression("[-_]+"), " ");
    base = base.trimmed();
    bool start = true;
    for (QChar &c : base) {
        if (start && c.isLower())
            c = c.toUpper();
        start = c.isSpace();
    }
    return base;
}

QString mmss(qint64 ms) {
    const qint64 s = std::max<qint64>(0, (ms + 500) / 1000);
    return QString("%1:%2").arg(s / 60).arg(s % 60, 2, 10, QChar('0'));
}

LaneView laneView(const QJsonObject &lane) {
    const QJsonObject fg = lane.value("foreground").toObject(), sus = lane.value("suspended").toObject();
    if (!fg.isEmpty())
        return fg.value("paused").toBool() ? LaneView{"suspended", fg.value("clip").toString(), Words::tr("Paused")}
                                           : LaneView{"playing", fg.value("clip").toString(), Words::tr("Playing")};
    if (!sus.isEmpty())
        return {"suspended", sus.value("clip").toString(), Words::tr("Covered")};
    // A Spotify song on its way (#418): what plays plays on until it sounds.
    if (const QString c = lane.value("coming").toString(); !c.isEmpty())
        return {"coming", c, Words::tr("Loading …")};
    // What a press plays: it goes past the songs whose files are gone (#217, RP-41).
    QJsonArray next = lane.value("waiting").toArray();
    if (const QJsonObject bg = lane.value("background").toObject(); !bg.value("clip").toString().isEmpty())
        next.prepend(bg);
    if (next.isEmpty())
        return {"empty", {}, {}};
    int gone = 0;
    while (gone < next.size() && next[gone].toObject().value("missing").toBool())
        ++gone;
    const bool none = gone == next.size();
    return {"cued", next[none ? 0 : gone].toObject().value("clip").toString(), none ? Words::tr("Missing") : gone ? Words::tr("Skips %1 missing").arg(gone) : Words::tr("Cued"), gone > 0};
}

static QJsonObject laneAt(const QJsonObject &channels, const QString &addr) {
    return channels.value(addr.section('-', 0, 0)).toObject().value("layers").toObject().value(addr.section('-', 1)).toObject();
}

static bool hasSong(const QJsonObject &lane) {
    if (lane.value("foreground").isObject() || lane.value("suspended").isObject())
        return true;
    QJsonArray next = lane.value("waiting").toArray();
    next << lane.value("background");
    return std::any_of(next.begin(), next.end(), [](const QJsonValue &e) { return e.toObject().contains("clip") && !e.toObject().value("missing").toBool(); });
}

HandOver handOverOf(const QString &addr, const QJsonObject &channels) {
    const QJsonObject lane = laneAt(channels, addr), then = lane.value("then").toObject();
    HandOver h;
    if (then.isEmpty())
        return h;
    h.addr = addr;
    h.to = then.value("lane").toString();
    const QJsonObject other = laneAt(channels, h.to);
    h.name = other.value("name").toString(h.to);
    std::tie(h.icon, h.color) = lookOf(other);
    h.beat = then.contains("beat");
    h.n = then.value(h.beat ? "beat" : "mix").toInt();
    h.can = hasSong(other);
    const QString match = lane.value("match").toString();
    h.onBeat = h.beat && match == "ON";
    h.how = !h.beat              ? QString(h.n ? Words::tr("a crossfade") : Words::tr("at once"))
            : h.onBeat           ? Words::tr("on the beat")
            : match == "TEMPO"   ? Words::tr("a crossfade: tempos too far apart")
            : match == "SPOTIFY" ? Words::tr("a crossfade: from Spotify")
            : match.isEmpty()    ? Words::tr("on the beat if the songs fit")
                                 : Words::tr("a crossfade: no beats known");
    h.says = h.can ? Words::tr("To %1, %2").arg(h.name, h.how) : Words::tr("%1 has no song to play").arg(h.name);
    return h;
}

QString armCommand(const QString &how, const QJsonObject &now) {
    if (how != "next")
        return "TRANSITION ARM " + how.toUpper();
    const QString is = now.value("kind").toString("cut");
    return is == "cut" ? "TRANSITION ARM CROSSFADE 4000" : is == "crossfade" ? "TRANSITION ARM BEAT 8" : "TRANSITION ARM CUT";
}

HandOver handsOver(const QJsonObject &channels) {
    HandOver none;
    none.says = Words::tr("Nothing plays");
    for (const QString &c : numericKeys(channels)) {
        const QJsonObject layers = channels.value(c).toObject().value("layers").toObject();
        QStringList down = numericKeys(layers);
        std::reverse(down.begin(), down.end());
        for (const QString &l : down) {
            const QJsonObject lane = layers.value(l).toObject(), fg = lane.value("foreground").toObject();
            if (fg.isEmpty() ? !lane.contains("delay") : fg.value("paused").toBool() || fg.value("preview").toBool())
                continue;
            const HandOver h = handOverOf(c + "-" + l, channels);
            if (h.can)
                return h;
            if (!h.addr.isEmpty() && none.addr.isEmpty())
                none = h;
            else if (none.addr.isEmpty())
                none.says = Words::tr("No hand-over set");
        }
    }
    return none;
}

bool played(const QJsonObject &lane, const QString &clip) {
    if (clip.isEmpty())
        return false;
    for (const QJsonValue &h : lane.value("played").toArray())
        if (h.toObject().value("clip").toString() == clip)
            return true;
    return false;
}

int seconds(const QString &t) {
    static const QRegularExpression re(R"(^(\d+):(\d\d)$)");
    const auto m = re.match(t);
    return m.hasMatch() ? m.captured(1).toInt() * 60 + m.captured(2).toInt() : -1;
}

Feed feedOf(const QJsonObject &match, const QJsonObject &ovr, const QString &section) {
    const QJsonObject f = match.value(section).toObject();
    if (!f.isEmpty())
        return {f.value("adapter").toString("off"), f.value("state").toString()};
    const bool connected = ovr.value("connected").toBool();
    if (section == "gametime")
        return {connected ? "ovr" : "off", "ok"};
    return {ovr.value("on").toBool() ? "ovr" : "off", connected || !ovr.value("on").toBool() ? "ok" : "waiting"};
}

QString feedText(const Feed &f) {
    if (!f.ovr())
        return Words::tr("By hand");
    return f.state == "stale" ? Words::tr("No answer from OVR") : f.state == "waiting" ? Words::tr("Waiting for OVR") : "OVR";
}

GameFormat gameFormat(const QJsonObject &o) {
    GameFormat f;
    if (o.isEmpty())
        return f;
    f.periods = o.value("periods").toInt(3);
    f.length = std::max(1, seconds(o.value("length").toString()));
    f.intermission = std::max(0, seconds(o.value("intermission").toString()));
    const QString over = o.value("overtime").toString();
    f.overtime = over == "none" ? 0 : over == "open" ? -1 : seconds(over);
    f.shootout = o.value("shootout").toBool();
    return f;
}

QString formatSays(const GameFormat &f) {
    const auto min = [](int s) { return Words::tr("%1 min").arg(s % 60 ? QString("%1:%2").arg(s / 60).arg(s % 60, 2, 10, QChar('0')) : QString::number(s / 60)); };
    QString s = (f.periods == 1 ? Words::tr("1 period of %1") : Words::tr("%1 periods of %2").arg(f.periods)).arg(min(f.length));
    if (f.overtime > 0)
        s = (f.shootout ? Words::tr("%1, then overtime of %2 and a shootout") : Words::tr("%1, then overtime of %2")).arg(s, min(f.overtime));
    else if (f.overtime)
        s = (f.shootout ? Words::tr("%1, then overtime and a shootout") : Words::tr("%1, then overtime")).arg(s);
    else if (f.shootout)
        s = Words::tr("%1, then a shootout").arg(s);
    return s + "." + (f.intermission && f.periods > 1 ? " " + Words::tr("Intermission %1.").arg(min(f.intermission)) : QString());
}

int nextPeriod(const QJsonValue &period, const GameFormat &f) {
    const int next = period.toInt() + 1;
    return period.isString() || next > f.periods + (f.overtime ? 1 : 0) ? 0 : next;
}

QString clockInPeriod(const QString &clock, const QJsonValue &period, const QJsonObject &format) {
    const GameFormat f = gameFormat(format);
    const int c = seconds(clock);
    if (c < 0)
        return clock.isEmpty() ? QString("––:––") : clock;
    int start = 0;
    if (period.toString() == "OT")
        start = f.periods * f.length;
    else if (period.isDouble() && period.toInt() > 1)
        start = (period.toInt() - 1) * f.length;
    return mmss(qint64(c - (c >= start ? start : 0)) * 1000);
}

static bool has(const QString &n, const char *re) { return QRegularExpression(re).match(n).hasMatch(); }

/// A sound effect by its name, else a song.
static QPair<QString, QString> soundIcon(const QString &name) {
    const QString n = name.toLower();
    if (has(n, "horn|air"))
        return {"horn", has(n, "air") ? "yellow" : "home"};
    if (has(n, "drum|clap|trum"))
        return {"drum", "acc"};
    if (has(n, "cheer|chant|crowd|fans"))
        return {"ingame", "coral"};
    if (has(n, "buzz|bell|klock"))
        return {"bell", "pink"};
    if (has(n, "siren"))
        return {"loop", "ok"};
    if (has(n, "whistle|vissl"))
        return {"whistle", "pink"};
    return {"tracks", "violet"};
}

QPair<QString, QString> slotIcon(const QString &name) {
    const QString n = name.toLower();
    if (has(n, "horn")) // a goal horn is a horn
        return soundIcon(name);
    if (has(n, "away"))
        return {"net", "acc"};
    if (has(n, "goal|mål"))
        return {"puck", "home"};
    if (has(n, "pause|break|paus"))
        return {"pause", "violet"};
    if (has(n, "penalt|utvisning"))
        return {"whistle", "pink"};
    if (has(n, "power"))
        return {"bolt", "yellow"};
    if (has(n, "crowd|sfx|publik"))
        return {"burst", "coral"};
    if (has(n, "interm|warm|period"))
        return {"loop", "ok"};
    return soundIcon(name);
}

QPair<QString, QString> lookOf(const QJsonObject &lane) {
    const QString name = lane.value("name").toString();
    const auto [icon, color] = slotIcon(name);
    const QString own = lane.value("icon").toString(), col = lane.value("color").toString();
    return {own.isEmpty() ? icon : own, col.isEmpty() ? color : col};
}

QString previewClip(const QJsonObject &lane) {
    const QJsonObject fg = lane.value("foreground").toObject();
    return fg.value("preview").toBool() ? fg.value("clip").toString() : QString();
}

namespace {
/// The part of a song that plays on its lane, ms; `end` 0: to the song's end.
struct Part {
    qint64 start = 0, end = 0;
};
Part partOf(const QJsonObject &lane, const LaneSong &s) {
    if (s.e.contains("end"))
        return {s.e.value("seek").toInteger(), s.e.value("end").toInteger()};
    return {lane.value("starts").toObject().value(s.clip).toInteger(), lane.value("ends").toObject().value(s.clip).toInteger()};
}
bool streamed(const LaneSong &s) { return s.clip.startsWith("spotify:"); }
QString hearLoad(const QString &ear, const LaneSong &s, const Part &p) {
    QString c = QString("LOADBG %1 %2 SEEK %3").arg(ear, OvcpLine::quote(s.clip)).arg(p.start);
    return p.end > p.start ? c + QString(" LENGTH %1").arg(p.end - p.start) : c;
}
/// How it follows the song before it. `mix`: what the lane does by itself.
QString hearJoin(const LaneSong &s, qint64 mix) {
    const qint64 delay = s.joined ? s.e.value("delay").toInteger() : 0, ms = s.joined ? s.e.value("mix").toInteger() : mix;
    return delay > 0 ? QString(" AUTO DELAY %1").arg(delay) : QString(" AUTO MIX %1").arg(ms);
}
QString hearFade(const LaneSong &s) {
    return s.e.value("fade").isDouble() ? QString(" FADE %1").arg(s.e.value("fade").toInteger()) : QString();
}
} // namespace

bool goesOn(const QJsonObject &lane) { return lane.value("auto").toBool() && lane.value("then").toObject().isEmpty(); }

QStringList hearCommands(const QString &ear, const QJsonObject &lane, int place, qint64 from) {
    const QList<LaneSong> songs = laneSongs(lane);
    if (ear.isEmpty() || place < 1 || place > songs.size())
        return {};
    const LaneSong &first = songs[place - 1];
    Part p = partOf(lane, first);
    if (from >= 0 && (p.end <= 0 || from < p.end))
        p.start = from;
    if (streamed(first))
        return {QString("PLAY %1 %2 SEEK %3").arg(ear, OvcpLine::quote(first.clip)).arg(p.start)};
    QStringList out{"CLEAR " + ear, hearLoad(ear, first, p) + hearFade(first)};
    // The rest of its mix; on a lane that plays on by itself what comes after it too, and with LOOP the songs before it: one
    // round, and no more than a few, as all are sent again when the line is moved (#227).
    constexpr qsizetype Most = 12;
    const bool on = goesOn(lane);
    const qsizetype last = on && lane.value("loop").toBool() ? songs.size() + place - 1 : songs.size();
    for (qsizetype i = place; i < last && out.size() <= Most; ++i) {
        const LaneSong &s = songs[i % songs.size()];
        if (!(s.joined || on) || streamed(s))
            break; // a press, or Spotify, which plays one song at a time
        if (on && s.missing)
            continue;
        out << hearLoad(ear, s, partOf(lane, s)) + hearJoin(s, lane.value("mix").toInteger()) + hearFade(s);
    }
    return out << "PLAY " + ear;
}

QStringList hearJoinCommands(const QString &ear, const QJsonObject &lane, int place, const std::function<qint64(const QString &)> &length) {
    constexpr qint64 Before = 6000, After = 8000;
    const QList<LaneSong> songs = laneSongs(lane);
    if (ear.isEmpty() || place < 2 || place > songs.size())
        return {};
    const LaneSong &a = songs[place - 2], &b = songs[place - 1];
    if ((!b.joined && !goesOn(lane)) || streamed(a) || streamed(b))
        return {};
    const qint64 mix = lane.value("mix").toInteger();
    const qint64 fade = !b.joined ? mix : b.e.value("delay").toInteger() > 0 ? a.e.value("fade").toInteger() : b.e.value("mix").toInteger();
    Part p = partOf(lane, a), q = partOf(lane, b);
    if (p.end <= p.start)
        p.end = length(a.clip);
    if (p.end <= p.start)
        return {}; // how long it is, is not known: where it ends neither
    p.start = std::max(p.start, p.end - fade - Before);
    q.end = q.end > q.start ? std::min(q.end, q.start + fade + After) : q.start + fade + After;
    if (const qint64 all = length(b.clip); all > 0)
        q.end = std::min(q.end, all);
    return {"CLEAR " + ear, hearLoad(ear, a, p) + hearFade(a), hearLoad(ear, b, q) + hearJoin(b, mix), "PLAY " + ear};
}

QList<LaneSong> laneSongs(const QJsonObject &lane) {
    QList<QPair<int, LaneSong>> all;
    const auto add = [&all](const QJsonObject &e, const char *st, int entry) {
        all << qMakePair(e.value("place").toInt(-1), LaneSong{e.value("clip").toString(), st, entry, e.value("missing").toBool(), e.value("auto").toBool(), e});
    };
    const QJsonArray played = lane.value("played").toArray();
    for (qsizetype i = played.size() - 1; i >= 0; --i)
        add(played[i].toObject(), "x", 0);
    const QJsonObject fg = lane.value("foreground").toObject(), sus = lane.value("suspended").toObject();
    // A preview (#77) leaves the lane as it was, so it is no song of the lane (#82): the song it covers, if any,
    // is the one playing. previewClip() tells which song is previewed. Nor is one that is played once (#402).
    const QJsonObject now = fg.isEmpty() || fg.value("preview").toBool() || fg.value("once").toBool() ? sus : fg;
    if (!now.value("clip").toString().isEmpty())
        add(now, "p", 0);
    int entry = 1;
    if (const QJsonObject bg = lane.value("background").toObject(); !bg.value("clip").toString().isEmpty())
        add(bg, "n", entry++);
    for (const QJsonValue &w : lane.value("waiting").toArray())
        add(w.toObject(), "w", entry++);
    // one without a place among others that have one (a song played by its name) comes after the one before it
    if (std::any_of(all.begin(), all.end(), [](const auto &s) { return s.first >= 0; }))
        for (qsizetype i = 0; i < all.size(); ++i)
            if (all[i].first < 0)
                all[i].first = i ? all[i - 1].first : 0;
    std::stable_sort(all.begin(), all.end(), [](const auto &a, const auto &b) { return a.first < b.first; });
    QList<LaneSong> out;
    for (auto &[place, s] : all) {
        s.place = int(out.size()) + 1;
        out << s;
    }
    return out;
}

QJsonArray planOf(const QJsonObject &lane) {
    QJsonArray out;
    for (const LaneSong &s : laneSongs(lane))
        out << s.e;
    return out;
}

QList<LaneMix> laneMixes(const QList<LaneSong> &songs) {
    QList<LaneMix> out;
    const auto rank = [](const QString &st) { return QStringLiteral("xwnp").indexOf(st); };
    int rest = 0; // what is left of the mix that plays comes first, so the next press plays the one after it
    for (int i = 0; i < songs.size(); ++i) {
        const LaneSong &s = songs[i];
        if (!s.joined || !i)
            out << LaneMix{s.st, i, 0, 0, 0};
        LaneMix &m = out.last();
        ++m.size;
        if (rank(s.st) > rank(m.st))
            m.st = s.st;
        if (s.entry > 0 && (!m.count++ || s.entry < m.entry))
            m.entry = s.entry;
    }
    for (const LaneMix &m : out)
        if (m.st == "p")
            rest = m.count;
    if (rest)
        for (LaneMix &m : out)
            if (m.st != "p" && m.count && m.entry == rest + 1)
                m.st = "n";
    return out;
}

QString loadAgain(const QString &addr, const QJsonObject &e, int at) {
    QString c = "LOADBG " + addr + " " + OvcpLine::quote(e.value("clip").toString());
    if (e.contains("end"))
        c += QString(" SEEK %1 LENGTH %2").arg(e.value("seek").toInteger()).arg(e.value("end").toInteger() - e.value("seek").toInteger());
    if (e.value("auto").toBool()) {
        c += " AUTO";
        if (const qint64 ms = e.value("delay").toInteger())
            c += QString(" DELAY %1").arg(ms);
        else if (const qint64 ms = e.value("mix").toInteger())
            c += QString(" MIX %1").arg(ms) + (e.contains("past") ? QString(" PAST %1 %2").arg(e["past"][0].toInteger()).arg(e["past"][1].toInteger()) : QString());
    }
    if (e.contains("fade") && !e.value("fade").isNull())
        c += QString(" FADE %1").arg(e.value("fade").toInteger());
    return c + QString(" PLAN %1").arg(at);
}

QString loadEdited(const QString &addr, const QJsonObject &e, int at) { return loadAgain(addr, e, at) + " REPLACE"; }

QString laneStuck(const QJsonObject &lane) {
    const QJsonObject fg = lane.value("foreground").toObject();
    const bool plays = (!fg.isEmpty() && !fg.value("preview").toBool() && !fg.value("paused").toBool()) || lane.value("delay").isDouble();
    const bool paused = !fg.isEmpty() && fg.value("paused").toBool() && !fg.value("preview").toBool() && !lane.value("hold").toBool();
    if (!plays && !paused && !lane.value("suspended").isObject())
        return {};
    if (paused)
        return Words::tr("%1 is paused: stop it before you move it").arg(lane.value("name").toString());
    return (plays ? Words::tr("%1 plays: stop it before you move it") : Words::tr("%1 is covered and comes back: stop it before you move it")).arg(lane.value("name").toString());
}

QString songKey(const QJsonObject &e) {
    const bool on = e.value("auto").toBool();
    const auto ms = [&e](const char *k) { return e.value(QLatin1String(k)).toInteger(); };
    return QStringList{e.value("clip").toString(),
                       QString::number(e.contains("end") ? ms("seek") : 0), // else it is where the song starts on the lane
                       QString::number(e.value("end").toInteger(-1)),
                       on ? QString("%1+%2+%3+%4").arg(ms("delay") ? 0 : ms("mix")).arg(ms("delay")).arg(e["past"][0].toInteger()).arg(e["past"][1].toInteger()) : QString(),
                       QString::number(e.value("fade").toInteger(-1))}
        .join('\n');
}

bool samePlan(const QJsonArray &a, const QJsonArray &b) {
    return a.size() == b.size() && std::equal(a.begin(), a.end(), b.begin(), [](const QJsonValue &x, const QJsonValue &y) { return songKey(x.toObject()) == songKey(y.toObject()); });
}

std::optional<QStringList> plansTo(const QMap<QString, QJsonObject> &now, const QMap<QString, QJsonArray> &to) {
    struct Song {
        QString key, clip;
        bool plays = false; // it, or the rest of its mix: the server changes none of it
        bool stays = false;
        bool wanted = false;
        QString lane;
        qsizetype gap = 0; // how many that stay are before it
    };
    QList<Song> songs;
    QMap<QString, QList<int>> have, want; // a lane's songs, by their place in `songs`
    struct Slot {
        QString lane;
        int at;
        qsizetype gap;
    };
    QList<Slot> open;
    for (auto l = to.begin(); l != to.end(); ++l) {
        QList<int> &mine = have[l.key()];
        bool plays = false;
        for (const LaneSong &s : laneSongs(now.value(l.key()))) {
            plays = s.st == "p" || (plays && s.joined);
            mine << int(songs.size());
            songs << Song{songKey(s.e), s.clip, plays, false, false, l.key(), 0};
        }
        // the most songs that can stay where they are; one that plays before any number of others
        const int n = int(mine.size()), m = int(l->size());
        QStringList keys;
        for (const QJsonValue &v : *l)
            keys << songKey(v.toObject());
        QList<int> most((n + 1) * (m + 1), 0);
        const auto best = [&](int i, int j) -> int & { return most[i * (m + 1) + j]; };
        const auto worth = [&](int i) { return songs[mine[i]].plays ? 100000 : 1; };
        for (int i = n - 1; i >= 0; --i)
            for (int j = m - 1; j >= 0; --j) {
                best(i, j) = std::max(best(i + 1, j), best(i, j + 1));
                if (songs[mine[i]].key == keys[j])
                    best(i, j) = std::max(best(i, j), worth(i) + best(i + 1, j + 1));
            }
        QList<int> &its = want[l.key()];
        its.fill(-1, m);
        qsizetype gap = 0;
        for (int i = 0, j = 0; i < n || j < m;) {
            if (i < n && j < m && songs[mine[i]].key == keys[j] && best(i, j) == worth(i) + best(i + 1, j + 1)) {
                songs[mine[i]].stays = songs[mine[i]].wanted = true;
                its[j++] = mine[i++];
                ++gap;
            } else if (j < m && (i == n || best(i, j) == best(i, j + 1))) {
                open << Slot{l.key(), j++, gap};
            } else {
                if (songs[mine[i]].plays)
                    return std::nullopt;
                songs[mine[i++]].gap = gap;
            }
        }
    }
    // the others: the same song in the hand, the same place with another part or join, or the same song from elsewhere
    const auto fill = [&](auto fits) {
        for (qsizetype k = 0; k < open.size();) {
            const Slot &o = open[k];
            const QJsonObject e = to[o.lane].at(o.at).toObject();
            const auto s = std::find_if(songs.begin(), songs.end(), [&](const Song &x) { return !x.wanted && fits(x, o, e); });
            if (s == songs.end()) {
                ++k;
                continue;
            }
            s->wanted = true;
            want[o.lane][o.at] = int(s - songs.begin());
            open.removeAt(k);
        }
    };
    fill([](const Song &x, const Slot &o, const QJsonObject &e) { return x.lane == o.lane && x.key == songKey(e); });
    fill([](const Song &x, const Slot &, const QJsonObject &e) { return x.key == songKey(e); });
    fill([](const Song &x, const Slot &o, const QJsonObject &e) { return x.lane == o.lane && x.gap == o.gap && x.clip == e.value("clip").toString(); });
    fill([](const Song &x, const Slot &, const QJsonObject &e) { return x.clip == e.value("clip").toString(); });

    QStringList out;
    for (auto l = have.begin(); l != have.end(); ++l)
        for (qsizetype i = l->size() - 1; i >= 0; --i)
            if (!songs[l->at(i)].wanted) {
                out << QString("CLEAR %1 PLAN %2").arg(l.key()).arg(i + 1);
                l->removeAt(i);
            }
    for (auto l = want.begin(); l != want.end(); ++l)
        for (int j = 0; j < l->size(); ++j) {
            int id = l->at(j);
            if (id >= 0 && songs[id].stays)
                continue;
            QList<int> &mine = have[l.key()];
            const auto after = [&] { return j ? mine.indexOf(l->at(j - 1)) + 1 : 0; };
            QString cmd;
            if (id < 0) {
                const QJsonObject e = to[l.key()].at(j).toObject();
                id = (*l)[j] = int(songs.size());
                songs << Song{songKey(e), e.value("clip").toString(), false, false, true, l.key(), 0};
                cmd = loadAgain(l.key(), e, int(after()) + 1);
            } else {
                QList<int> &its = have[songs[id].lane];
                const qsizetype was = its.indexOf(id);
                its.removeAt(was);
                if (songs[id].lane != l.key() || after() != was)
                    cmd = QString("MOVE %1 PLAN %2 %3").arg(songs[id].lane).arg(was + 1).arg(after() + 1) + (songs[id].lane == l.key() ? QString() : " TO " + l.key());
                songs[id].lane = l.key();
            }
            const qsizetype at = after();
            if (!cmd.isEmpty() && at > 0 && at < mine.size() && songs[mine[at - 1]].plays && songs[mine[at]].plays)
                return std::nullopt; // in the middle of the mix that plays
            mine.insert(at, id);
            if (!cmd.isEmpty())
                out << cmd;
        }
    for (auto l = want.begin(); l != want.end(); ++l)
        for (int j = 0; j < l->size(); ++j)
            if (const QJsonObject e = to[l.key()].at(j).toObject(); songs[l->at(j)].key != songKey(e))
                out << loadEdited(l.key(), e, j + 1);
    return out;
}

QJsonObject healed(const QJsonArray &plan, int at, qint64 length) {
    if (at < 2 || at > plan.size())
        return {};
    QJsonObject a = plan[at - 2].toObject();
    const QJsonObject b = plan[at - 1].toObject();
    const QString clip = a.value("clip").toString();
    if (clip != b.value("clip").toString() || clip.startsWith("spotify:") || !b.value("auto").toBool() || b.value("mix").toInteger() > 0 || b.value("delay").toInteger() > 0
        || !a.contains("end") || a.value("end").toInteger() != b.value("seek").toInteger())
        return {};
    const qint64 end = b.contains("end") ? b.value("end").toInteger() : length;
    a["end"] = end;
    a.remove("fade");
    if (b.contains("fade"))
        a["fade"] = b["fade"];
    if (length > 0 && a.value("seek").toInteger() == 0 && end >= length) {
        a.remove("seek");
        a.remove("end");
    }
    return end > 0 ? a : QJsonObject();
}

QJsonObject joinedBy(QJsonObject e, const QString &kind, qint64 ms, const QJsonObject &before) {
    const auto streams = [](const QJsonObject &o) { return o.value("clip").toString().startsWith("spotify:"); };
    for (const char *k : {"auto", "mix", "delay", "past"})
        e.remove(QLatin1String(k));
    if (kind == "end")
        return e;
    e["auto"] = true;
    if (kind == "delay" || (streams(e) && streams(before)))
        e["delay"] = kind == "delay" ? std::max<qint64>(100, ms) : 500;
    else
        e["mix"] = kind == "mix" ? std::max<qint64>(100, ms) : 0;
    return e;
}

Crossing crossingOf(const Extent &a, const Extent &b, qint64 ms, bool held) {
    const qint64 after = held || a.length <= 0 ? 0 : std::max<qint64>(0, a.length - a.end), before = b.start;
    const auto at = [&](qint64 l) {
        Crossing c{l, std::min(after, l / 2), 0};
        c.sooner = std::min(before, l - c.over);
        c.over = std::min(after, l - c.sooner);
        return c;
    };
    // not over more than either song plays, nor over half of the first, as the server has it
    const auto fits = [&](const Crossing &c) {
        return (a.end <= a.start || (c.ms <= a.end - a.start + c.over && 2 * c.ms <= a.end + c.over)) && (b.end <= b.start || c.ms <= b.end - b.start + c.sooner);
    };
    qint64 least = 100, most = std::max(least, ms);
    if (fits(at(most)))
        return at(most);
    while (most - least > 1) {
        const qint64 mid = (least + most) / 2;
        (fits(at(mid)) ? least : most) = mid;
    }
    return at(least);
}

void cross(QJsonObject &a, QJsonObject &b, qint64 ms, const Room &room, bool held) {
    const auto streams = [](const QJsonObject &o) { return o.value("clip").toString().startsWith("spotify:"); };
    b["auto"] = true;
    b["mix"] = std::max<qint64>(100, ms);
    if (!room || streams(a) || streams(b))
        return; // Spotify does not start to the millisecond: its songs keep the part they have
    const Extent x = room(a), y = room(b);
    const Crossing c = crossingOf(x, y, ms, held);
    b["mix"] = c.ms;
    if (c.over > 0) {
        a["seek"] = x.start;
        a["end"] = x.end + c.over;
    }
    if (c.sooner > 0 && y.end > y.start) {
        b["seek"] = y.start - c.sooner;
        b["end"] = y.end;
    }
    if (c.over + c.sooner > 0)
        b["past"] = QJsonArray{c.over, c.sooner};
}

void uncross(QJsonObject &a, QJsonObject &b, const Room &room) {
    const qint64 over = b["past"][0].toInteger(), sooner = b["past"][1].toInteger();
    b.remove("past");
    // what it plays without a part of its own is no part
    const auto tidy = [&room](QJsonObject &e) {
        const Extent x = room ? room(e) : Extent{};
        if (x.length > 0 && x.start == x.in && x.end == (x.out > 0 ? x.out : x.length)) {
            e.remove("seek");
            e.remove("end");
        }
    };
    constexpr qint64 Least = 100;
    if (over > 0 && a.contains("end")) {
        a["end"] = std::max(a.value("seek").toInteger() + Least, a.value("end").toInteger() - over);
        tidy(a);
    }
    if (sooner > 0 && b.contains("end")) {
        b["seek"] = std::min(b.value("end").toInteger() - Least, b.value("seek").toInteger() + sooner);
        tidy(b);
    }
}

QStringList planEdits(const QString &addr, const QJsonArray &was, const QJsonArray &now) {
    QStringList out;
    for (qsizetype i = 0; i < now.size(); ++i)
        if (was.at(i) != now.at(i))
            out << loadEdited(addr, now.at(i).toObject(), int(i) + 1);
    return out;
}

QStringList moveAlone(const QString &from, const QJsonArray &entries, int n, const QString &to, const QJsonArray &there, int at, bool joined, const Room &here,
                      const Room &beyond) {
    if (n < 1 || n > entries.size())
        return {};
    const bool same = from == to;
    const bool follows = entries[n - 1].toObject().value("auto").toBool();
    at = std::clamp(at, 1, int((same ? entries : there).size()) + 1);
    const int pos = same && at > n ? at - 1 : at; // its place once it is moved
    joined = joined && pos > 1;
    QStringList out;
    if (!same || pos != n)
        out << QString("MOVE %1 PLAN %2 %3").arg(from).arg(n).arg(pos) + (same ? QString() : " TO " + to);
    else if (joined == follows)
        return {}; // where it is
    // The crossfades over a cut (#341) that it leaves or comes between give the songs their cut again; one that is still there
    // is put over the new cut.
    QJsonArray src = entries, dst = there;
    const auto apart = [](QJsonArray &list, int i, const Room &room) { // song i and the one before it
        if (i < 2 || i > list.size() || !list[i - 1].toObject().contains("past"))
            return;
        QJsonObject a = list[i - 2].toObject(), b = list[i - 1].toObject();
        uncross(a, b, room);
        b["again"] = true;
        list[i - 2] = a;
        list[i - 1] = b;
    };
    apart(src, n, here);
    apart(src, n + 1, here);
    if (same && at != n && at != n + 1)
        apart(src, at, here);
    else if (!same)
        apart(dst, at, beyond);
    // the lists after the move: as the server has them, and as they are to be
    const auto moved = [&](QJsonArray one, QJsonArray other) {
        const QJsonValue e = one[n - 1];
        one.removeAt(n - 1);
        (same ? one : other).insert(pos - 1, e);
        return std::pair(one, other);
    };
    const auto [srcWas, dstWas] = moved(entries, there);
    std::tie(src, dst) = moved(src, dst);
    QJsonArray &goal = same ? src : dst;
    const auto put = [](QJsonArray &list, int i, const char *kind) {
        list[i - 1] = joinedBy(list[i - 1].toObject(), kind, 0, i > 1 ? list[i - 2].toObject() : QJsonObject());
    };
    // the song after it: the first of what is left, or joined to the one before it
    const int i = same && pos <= n ? n + 1 : n;
    if (n < entries.size() && entries[n].toObject().value("auto").toBool() && !(same && joined && i == pos + 1 && follows)) {
        const QString before = n > 1 ? entries[n - 2].toObject().value("clip").toString() : QString();
        src[i - 1] = joinedBy(src[i - 1].toObject(), follows ? "cut" : "end", 0, QJsonObject{{"clip", before}});
    }
    if (joined || follows)
        put(goal, pos, joined ? "cut" : "end");
    const auto settle = [](QJsonArray &list, const Room &room) {
        for (qsizetype k = 0; k < list.size(); ++k) {
            QJsonObject b = list[k].toObject();
            if (!b.contains("again"))
                continue;
            b.remove("again");
            if (k > 0 && b.value("mix").toInteger() > 0) {
                QJsonObject a = list[k - 1].toObject();
                cross(a, b, b.value("mix").toInteger(), room);
                list[k - 1] = a;
            }
            list[k] = b;
        }
    };
    settle(src, here);
    out << planEdits(from, srcWas, src);
    if (!same) {
        settle(dst, beyond);
        out << planEdits(to, dstWas, dst);
    }
    return out;
}

qint64 endNudged(qint64 endMs, qint64 deltaMs, qint64 startMs, qint64 lengthMs) {
    qint64 v = std::max<qint64>(startMs + 1000, endMs + deltaMs);
    if (lengthMs > 0)
        v = std::min(v, lengthMs);
    return v;
}

QString teamsCommand(const QString &homeName, const QString &homeCode, const QString &awayName, const QString &awayCode) {
    QString c = "MATCH SET HOMENAME " + OvcpLine::quote(homeName.trimmed());
    if (!homeCode.trimmed().isEmpty())
        c += " HOMECODE " + OvcpLine::quote(homeCode.trimmed());
    c += " AWAYNAME " + OvcpLine::quote(awayName.trimmed());
    if (!awayCode.trimmed().isEmpty())
        c += " AWAYCODE " + OvcpLine::quote(awayCode.trimmed());
    return c;
}

qint64 nudged(qint64 startMs, qint64 deltaMs, qint64 lengthMs) {
    qint64 v = std::max<qint64>(0, startMs + deltaMs);
    if (lengthMs > 1000)
        v = std::min(v, lengthMs - 1000);
    return v;
}

QString setupNote(const QJsonObject &channels, bool known) {
    if (!known)
        return {};
    if (channels.isEmpty())
        return Words::tr("No buses set up — see default.toml on the server");
    for (const QJsonValue &c : channels)
        if (!c.toObject().value("layers").toObject().isEmpty())
            return {};
    return Words::tr("No shortcuts set up yet");
}

GameTypePreview gameTypePreview(const QJsonObject &file, const QJsonObject &plan) {
    GameTypePreview p;
    p.name = plan.value("name").toString(file.value("name").toString());
    p.description = plan.value("description").toString(file.value("description").toString());
    QHash<QString, QString> names;
    for (const QJsonValue &v : file.value("lanes").toArray()) {
        const QJsonObject l = v.toObject();
        names.insert(l.value("lane").toString(), l.value("name").toString());
        p.after << QJsonObject{{"name", l.value("name")}, {"icon", l.value("icon")}, {"color", l.value("color")}};
    }
    for (const QJsonValue &v : plan.value("removed").toArray())
        p.gone << v.toObject().value("lane").toString();
    for (const QJsonValue &v : plan.value("replaced").toArray())
        if (v.toObject().value("was").toString() != v.toObject().value("name").toString())
            p.gone << v.toObject().value("lane").toString();
    for (const QJsonValue &v : plan.value("missing").toArray()) {
        const QString lane = v.toObject().value("lane").toString();
        const QString title = v.toObject().value("title").toString();
        p.missing << names.value(lane, lane) + ": " + (title.isEmpty() ? v.toObject().value("clip").toString() : title);
    }
    p.mustStop = !plan.value("playing").toArray().isEmpty();
    return p;
}

QString gameTypeFile(const QString &name) {
    QString s = name;
    s.replace(QRegularExpression("[\\x00-\\x1f/\\\\:*?\"<>|]+"), " ");
    s = s.simplified();
    // no hidden file, and no dots at the end (Windows drops them)
    s.remove(QRegularExpression("^[. ]+|[. ]+$"));
    return (s.isEmpty() ? Words::tr("My game type") : s) + ".json";
}

QString refusalReason(const QString &head) {
    QString s = head;
    s.remove(QRegularExpression("^\\d+ "));
    s.remove(QRegularExpression("^\\S+ (ERROR|FAILED) ?"));
    return s;
}

StandbyPlan standbyPlan(const QJsonObject &channels) {
    struct Lost {
        QJsonObject from, to;
        QStringList cmds;
    };
    struct On {
        QJsonObject main, on;
        bool back;
        QStringList cmds;
    };
    QList<Lost> lost;
    QList<On> standby;
    const auto mute = [](const QString &c, const QJsonObject &o, bool on) {
        return QString("MIXER %1 OUTPUT %2 MUTE %3").arg(c).arg(o.value("output").toInt()).arg(on ? "ON" : "OFF");
    };
    for (const QString &c : numericKeys(channels)) {
        const QJsonArray outs = channels.value(c).toObject().value("outputs").toArray();
        if (outs.isEmpty())
            continue;
        QList<QJsonObject> heard, down;
        QJsonObject to;
        for (const QJsonValue &v : outs) {
            const QJsonObject o = v.toObject();
            const QString st = o.value("state").toString();
            if (!o.value("muted").toBool()) {
                heard << o;
                if (st == "lost" || st == "missing")
                    down << o;
            } else if (st == "ok" && to.isEmpty()) {
                to = o;
            }
        }
        const auto okOf = [](const QJsonObject &o) { return o.value("state").toString() == "ok"; };
        const auto heardOk = std::find_if(heard.begin(), heard.end(), okOf);
        if (heardOk == heard.end() && !down.isEmpty()) {
            Lost x{down.first(), to, {}};
            if (!to.isEmpty()) {
                x.cmds << mute(c, to, false);
                for (const QJsonObject &o : down)
                    x.cmds << mute(c, o, true);
            }
            lost << x;
        } else if (outs.size() > 1 && outs.first().toObject().value("muted").toBool() && heardOk != heard.end()) {
            const QJsonObject main = outs.first().toObject();
            On x{main, *heardOk, okOf(main), {}};
            if (x.back) {
                x.cmds << mute(c, main, false);
                for (const QJsonObject &o : heard)
                    x.cmds << mute(c, o, true);
            }
            standby << x;
        }
    }
    StandbyPlan p;
    if (!lost.isEmpty()) {
        const auto f = std::find_if(lost.begin(), lost.end(), [](const Lost &x) { return !x.to.isEmpty(); });
        const Lost &first = f != lost.end() ? *f : lost.first();
        p.lost.any = true;
        p.lost.from = first.from.value("name").toString();
        p.lost.state = first.from.value("state").toString();
        p.lost.error = first.from.value("error").toString();
        p.lost.to = first.to.value("name").toString();
        for (const Lost &x : lost)
            if (x.from.value("name") == first.from.value("name") && !x.to.isEmpty())
                p.lost.cmds << x.cmds;
    }
    if (!standby.isEmpty()) {
        const auto f = std::find_if(standby.begin(), standby.end(), [](const On &x) { return x.back; });
        const On &first = f != standby.end() ? *f : standby.first();
        p.standby.any = true;
        p.standby.main = first.main.value("name").toString();
        p.standby.mainState = first.main.value("state").toString();
        p.standby.on = first.on.value("name").toString();
        p.standby.back = first.back;
        for (const On &x : standby)
            if (x.main.value("name") == first.main.value("name") && x.back == first.back)
                p.standby.cmds << x.cmds;
    }
    return p;
}

} // namespace OvcpRules
