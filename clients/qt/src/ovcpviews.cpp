#include "ovcpviews.h"

#include <QJSValue>
#include "ovcpclient.h"
#include "ovcpgame.h"
#include "ovcpline.h"
#include "ovcprules.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QRegularExpression>
#include <algorithm>
#include <cmath>

using namespace OvcpRules;

OvcpViews::OvcpViews(OvcpClient *client, OvcpGame *game, QObject *parent) : QObject(parent), m_client(client), m_game(game) {
    connect(game, &OvcpGame::changed, this, [this] {
        build();
        emit changed();
    });
    connect(client, &OvcpClient::stateChanged, this, &OvcpViews::changed);
    // the score bar moves by the second (penalties, a clock), as In-game's
    connect(game, &OvcpGame::ticked, this, &OvcpViews::scoreChanged);
    connect(client, &OvcpClient::clipsChanged, this, &OvcpViews::build);
    connect(client, &OvcpClient::tracksChanged, this, &OvcpViews::build);
    // a file may have changed, and another server has its own
    auto forget = [this] {
        m_parts.clear();
        emit waveformsChanged();
    };
    connect(client, &OvcpClient::subscribed, this, forget);
    // the state is told anew, and what was asked for before is never answered
    connect(client, &OvcpClient::subscribed, this, [this] {
        m_askedGains.clear();
        forgetEdits();
    });
    connect(client, &OvcpClient::event, this, [this](const QString &name, const QJsonObject &b) {
        const QString clip = b.value("clip").toString();
        if (name == "GAIN" && m_askedGains.value(clip).open == 0)
            m_askedGains.remove(clip);
    });
    connect(client, &OvcpClient::event, this, [forget](const QString &name) {
        if (name == "MEDIA")
            forget();
    });
    for (auto s : {&OvcpClient::clipsChanged, &OvcpClient::tracksChanged, &OvcpClient::factsChanged})
        connect(client, s, this, &OvcpViews::songsNews);
    connect(client, &OvcpClient::factsChanged, this, &OvcpViews::build); // names of a venue's songs, and what is not there
    connect(this, &OvcpViews::linkedChanged, this, &OvcpViews::songsNews);
    connect(this, &OvcpViews::changed, this, [this, was = QSet<QString>()]() mutable {
        if (!m_filter.contains("used"))
            return;
        if (const auto now = used(); now != was) {
            was = now;
            songsNews();
        }
    });
    connect(client, &OvcpClient::sessionsChanged, this, &OvcpViews::sessionsChanged);
    // the game chosen is marked in the list
    connect(game, &OvcpGame::changed, this, &OvcpViews::buildGames);
    build();
}

void OvcpViews::send(const QString &cmd, const QString &what, Then then) {
    sent << cmd;
    const QString id = m_client->request(cmd, [this, what, then](const OvcpMessage &m) {
        if (then)
            then(m);
        else
            refusal(m, what);
    });
    if (id.isEmpty())
        emit toast(tr("%1: not connected to the server").arg(what));
}

void OvcpViews::refusal(const OvcpMessage &m, const QString &what) {
    if (m.code == 503)
        emit toast(tr("This screen may not do that (pair it with the server)"));
    else if (!m.ok())
        emit toast(QString("%1: %2").arg(what, reason(m)));
}

QJsonObject OvcpViews::lane(const QString &addr) const {
    return m_game->lane(addr);
}

QString OvcpViews::reason(const OvcpMessage &m) {
    const QString r = refusalReason(m.head);
    return r.isEmpty() ? m.head : r;
}

// ---------- what the views show ----------

void OvcpViews::build() {
    QVariantList out;
    const QVariantMap ears = m_game->headphones(); // what is listened to of a lane is heard there, when there are any
    for (const OvcpGame::LaneAt &r : m_game->orderedLanes()) {
        const QJsonObject starts = r.lane.value("starts").toObject();
        const QJsonObject ends = r.lane.value("ends").toObject();
        QVariantList songs;
        int played = 0, n = 0;
        for (const LaneSong &s : laneSongs(r.lane)) {
            const bool streaming = s.clip.startsWith("spotify:");
            const QString t = m_client->trackTitle(s.clip);
            songs << QVariantMap{{"key", QString("%1:%2").arg(n++).arg(s.clip)},
                                 {"clip", s.clip},
                                 {"title", t.isEmpty() ? title(s.clip) : t},
                                 {"artist", streaming ? m_client->trackArtist(s.clip) : s.clip.section('/', 0, -2)},
                                 {"src", streaming ? "spotify" : "file"},
                                 {"st", s.st},
                                 {"entry", s.entry},
                                 {"place", s.place},
                                 {"start", starts.value(s.clip).toDouble() / 1000.0},
                                 {"end", ends.value(s.clip).toDouble() / 1000.0},
                                 {"length", m_client->clipLength(s.clip) / 1000.0},
                                 {"art", m_client->trackArt(s.clip)},
                                 {"missing", s.missing}};
            if (s.st == "x")
                ++played;
        }
        const QList<LaneSong> all = laneSongs(r.lane);
        QVariantList mixes;
        for (const LaneMix &m : laneMixes(all)) {
            QVariantList parts;
            QStringList names;
            bool missing = false, silent = false, check = false;
            for (int i = m.first; i < m.first + m.size; ++i) {
                const QJsonObject &e = all[i].e;
                const double length = m_client->clipLength(all[i].clip) / 1000.0;
                const bool own = e.contains("end");
                const double start = (own ? e.value("seek") : starts.value(all[i].clip)).toDouble() / 1000.0;
                double end = (own ? e.value("end") : ends.value(all[i].clip)).toDouble() / 1000.0;
                if (end <= start || (length > 0 && end > length))
                    end = length > start ? length : start + 30; // not known yet
                const double delay = e.value("delay").toDouble() / 1000.0, mix = e.value("mix").toDouble() / 1000.0;
                const bool early = length > 0 && end < length - 0.05;
                parts << QVariantMap{{"clip", all[i].clip},
                                     {"st", all[i].st},
                                     {"entry", all[i].entry},
                                     {"place", all[i].place},
                                     {"name", songTitle(all[i].clip).section(QStringLiteral(" – "), -1)},
                                     {"start", start},
                                     {"end", end},
                                     {"length", length},
                                     {"spotify", all[i].clip.startsWith("spotify:")},
                                     {"venue", OvcpClient::isVenue(all[i].clip)},
                                     {"away", m_client->facts(all[i].clip).away},
                                     {"check", m_client->facts(all[i].clip).check},
                                     {"silent", OvcpClient::isVenue(all[i].clip) && m_client->facts(all[i].clip).spotify.isEmpty()},
                                     {"join", !all[i].joined ? "" : delay > 0 ? "delay" : mix > 0 ? "mix" : "cut"},
                                     {"joinSec", delay > 0 ? delay : mix},
                                     {"over", e["past"][0].toDouble() / 1000.0}, // past the cut, in the song before (#341)
                                     // without one of its own the server fades a second before an end point
                                     {"fade", e.contains("fade") ? e.value("fade").toDouble() / 1000.0 : early ? std::min(1.0, (end - start) / 2) : 0.0},
                                     {"missing", all[i].missing}};
                names << songTitle(all[i].clip).section(QStringLiteral(" – "), -1); // the song without the artist: short
                missing |= all[i].missing;
                silent |= parts.last().toMap().value("silent").toBool();
                check |= parts.last().toMap().value("check").toBool();
            }
            mixes << QVariantMap{{"st", m.st}, {"name", names.join(QStringLiteral(" → "))}, {"missing", missing}, {"silent", silent}, {"check", check}, {"songs", parts}};
        }
        const auto [icon, color] = lookOf(r.lane);
        const QJsonObject fg = r.lane.value("foreground").toObject();
        QVariantMap then;
        if (const HandOver h = handOverOf(r.addr, m_game->channels()); !h.to.isEmpty())
            then = {{"to", h.to}, {"name", h.name}, {"icon", h.icon}, {"color", h.color}, {"beat", h.beat}, {"onBeat", h.onBeat}, {"n", h.n}, {"how", h.how}, {"says", h.says}, {"can", h.can}};
        out << QVariantMap{{"addr", r.addr},
                           {"name", r.lane.value("name").toString()},
                           {"icon", icon},
                           {"color", color},
                           {"ch", r.addr.section('-', 0, 0).toInt()},
                           {"auto", r.lane.value("auto").toBool()},
                           {"goesOn", goesOn(r.lane)},
                           {"loop", r.lane.value("loop").toBool()},
                           {"shuffle", r.lane.value("shuffle").toBool()},
                           {"paused", fg.value("paused").toBool()},
                           {"sounds", !fg.value("clip").toString().isEmpty() && !fg.value("preview").toBool()},
                           {"stuck", laneStuck(r.lane)},
                           {"hold", r.lane.value("hold").toBool()},
                           {"resume", r.lane.value("resume").toBool()},
                           {"mix", r.lane.value("mix").toInt()},
                           {"shape", r.lane.value("shape").toString("smooth")},
                           {"then", then},
                           {"with", r.lane.value("with").toVariant().toStringList()},
                           {"show", m_game->hasShortcut(r.addr)},
                           {"preview", ears.value("from") == r.addr ? ears.value("clip").toString() : previewClip(r.lane)},
                           {"played", played},
                           {"total", songs.size()},
                           {"mixes", mixes},
                           {"songs", songs}};
    }
    QVariantList groups, left;
    const QList<Group> all = OvcpRules::groups(m_game->channels());
    for (const Group &g : all) {
        if (!m_game->showsBus(g.ch)) {
            left << QVariantMap{{"ch", g.ch}, {"name", g.name}};
            continue;
        }
        QStringList of;
        for (const QVariant &l : std::as_const(out))
            if (l.toMap().value("ch").toInt() == g.ch)
                of << l.toMap().value("addr").toString();
        groups << QVariantMap{{"ch", g.ch}, {"name", g.name}, {"music", g.ch == all.first().ch}, {"lanes", of}};
    }
    // the lanes first: a group never names one that is not there
    const bool other = groups != m_groups || left != m_busesLeft;
    m_groups = groups;
    m_busesLeft = left;
    if (out != m_lanes) {
        m_lanes = out;
        emit lanesChanged();
    }
    if (other)
        emit groupsChanged();
    followLanes();
}

void OvcpViews::chooseLane(const QString &addr) {
    if (addr == m_chosenLane)
        return;
    m_chosenLane = addr;
    m_clicked = true;
    emit chosenLaneChanged();
}

// So that Space acts on what is heard: the lane that starts is chosen, wherever it was started from. One that was covered and
// comes back is too, unless the operator clicked another meanwhile; the next song of a lane that runs is no start. A
// sound effect (any group but the first, #264) changes nothing: Space is for the music. Of several at once it is the one
// In-game says plays.
void OvcpViews::followLanes() {
    QHash<QString, bool> now;
    QStringList begun, back;
    for (const OvcpGame::LaneAt &r : m_game->orderedLanes()) {
        const QJsonObject fg = r.lane.value("foreground").toObject();
        const bool heard = !fg.isEmpty() && !fg.value("preview").toBool();
        if (r.addr.section('-', 0, 0).toInt() != m_game->music() || (!heard && !r.lane.value("suspended").isObject() && !r.lane.contains("delay")))
            continue;
        now[r.addr] = heard;
        if (heard && !m_running.contains(r.addr))
            begun << r.addr;
        else if (heard && !m_running.value(r.addr))
            back << r.addr;
    }
    m_running = now;
    if (!begun.isEmpty())
        m_clicked = false;
    const QStringList &of = begun.isEmpty() ? back : begun;
    if (of.isEmpty() || m_clicked)
        return;
    const QString top = m_game->now().value("cmd").toString().section(' ', 1, 1);
    if (const QString to = of.contains(top) ? top : of.first(); to != m_chosenLane) {
        m_chosenLane = to;
        emit chosenLaneChanged();
    }
}

QVariantMap OvcpViews::session() const {
    const QJsonObject s = m_game->session();
    return {{"name", s.value("name").toString()}, {"modified", s.value("modified").toBool()}};
}

QVariantList OvcpViews::sessions() const {
    QVariantList out;
    for (const QJsonValue &v : m_client->sessionList()) {
        const QJsonObject o = v.toObject();
        const QJsonObject sc = o.value("score").toObject();
        out << QVariantMap{{"name", o.value("name").toString()},
                           {"saved", o.value("saved").toInteger()},
                           {"game", o.value("game").isString() ? o.value("game").toString() : QString()},
                           {"home", sc.value("home").toInt()},
                           {"away", sc.value("away").toInt()},
                           {"homeTeam", o.value("home").toObject().value("name").toString()},
                           {"awayTeam", o.value("away").toObject().value("name").toString()},
                           {"songs", o.value("songs").toInt(-1)}};
    }
    return out;
}

static QString teamField(const QJsonValue &t, const char *key) { return t.isObject() ? t.toObject().value(key).toString() : QString(); }

QVariantMap OvcpViews::teams() const {
    const QJsonObject m = m_game->match(), o = m_game->ovr();
    // OVR names the teams: it feeds something, and its page is read.
    const bool named = o.value("on").toBool() && !o.value("last_update").toString().isEmpty() && (m.value("home").isObject() || m.value("away").isObject());
    return {{"home", teamField(m.value("home"), "name")},
            {"homeCode", teamField(m.value("home"), "code")},
            {"away", teamField(m.value("away"), "name")},
            {"awayCode", teamField(m.value("away"), "code")},
            {"game", m.value("game").toString()},
            {"ovr", named}};
}

QVariantMap OvcpViews::ovr() const {
    const QJsonObject o = m_game->ovr();
    const QString game = o.value("game").toString();
    QString text = tr("No game chosen");
    for (const QJsonValue &v : m_gameRows)
        if (v.toObject().value("id").toString() == game && !game.isEmpty()) {
            const QJsonObject g = v.toObject();
            text = QString("%1 – %2 · %3 · %4").arg(g.value("home").toString(), g.value("away").toString(), g.value("time").toString(),
                                                     g.value("arena").toString());
        }
    const QVariantMap t = teams();
    if (text == tr("No game chosen") && !game.isEmpty())
        text = o.value("connected").toBool() && !t.value("home").toString().isEmpty() ? QString("%1 – %2").arg(t.value("home").toString(), t.value("away").toString())
                                                                                     : tr("Game %1").arg(game);
    const Feed time = feedOf(m_game->match(), o, "gametime"), data = feedOf(m_game->match(), o, "matchdata");
    return {{"on", o.value("on").toBool()},
            {"game", game},
            {"connected", o.value("connected").toBool()},
            {"polling", o.value("polling").toBool()},
            {"gametime", time.adapter},
            {"gametimeText", time.ovr() ? feedText(time) : QString()},
            {"gametimeWarn", time.ovr() && time.state != "ok"},
            {"matchdata", data.adapter},
            {"matchdataText", data.ovr() ? feedText(data) : QString()},
            {"matchdataWarn", data.ovr() && data.state != "ok"},
            {"text", text}};
}

void OvcpViews::buildGames() {
    const QString game = m_game->ovr().value("game").toString();
    QVariantList out;
    for (const QJsonValue &v : std::as_const(m_gameRows)) {
        QVariantMap g = v.toObject().toVariantMap();
        g["current"] = !game.isEmpty() && g.value("id").toString() == game;
        out << g;
    }
    if (out != m_games) {
        m_games = out;
        emit gamesChanged();
    }
}

void OvcpViews::loadGames() {
    m_gamesNote = tr("Reading today's games …");
    emit gamesChanged();
    send("MATCH GAMES", tr("Games"), [this](const OvcpMessage &m) {
        if (!m.ok()) {
            m_gamesNote = m.code == 501 ? tr("This server reads no game list (it is built without OVR).")
                        : m.code == 503 ? tr("This screen may not do that (pair it with the server)")
                                        : tr("No game list: %1").arg(reason(m));
            m_gameRows = {};
        } else {
            m_gameRows = QJsonDocument::fromJson(m.body.value(0).toUtf8()).array();
            m_gamesNote = m_gameRows.isEmpty() ? tr("No games today.") : QString();
        }
        m_games.clear();
        buildGames();
        emit gamesChanged();
        emit changed();
    });
}

void OvcpViews::chooseGame(const QString &id) {
    if (!id.isEmpty())
        send("MATCH GAME " + OvcpLine::quote(id), tr("Choose game"));
}

void OvcpViews::setFeed(const QString &section, const QString &adapter) {
    if (section != "gametime" && section != "matchdata")
        return;
    send("MATCH " + section.toUpper() + " " + adapter.toUpper(), section == "gametime" ? tr("Game time") : tr("Match data"), [this, adapter](const OvcpMessage &m) {
        if (m.code == 501)
            emit toast(tr("This server is built without OVR"));
        else if (!m.ok())
            emit toast(tr("Game time and match data: %1").arg(reason(m)));
        else if (adapter == "ovr" && m_game->ovr().value("game").toString().isEmpty())
            loadGames(); // no game chosen: the day's games, to pick one
    });
}

QVariantMap OvcpViews::points() const {
    QVariantMap out;
    const QJsonObject all = m_game->points();
    for (auto it = all.begin(); it != all.end(); ++it) {
        const QJsonObject p = it->toObject();
        out.insert(it.key(), QVariantMap{{"in", p.value("in").toDouble() / 1000}, {"out", p.value("out").toDouble() / 1000}});
    }
    return out;
}

// ---------- Media ----------

void OvcpViews::sendPoints(const QString &clip, const QString &which, qint64 ms) {
    if (clip.isEmpty())
        return;
    send(QString("POINTS %1 %2 %3").arg(OvcpLine::quote(clip), which, ms > 0 ? QString::number(ms) : QString("NONE")), which == "IN" ? tr("In point") : tr("Out point"),
         [this, which](const OvcpMessage &m) {
             if (m.code == 403)
                 emit toast(which == "IN" ? tr("The in point comes before the out point") : tr("The out point comes after the in point"));
             else if (!m.ok())
                 emit toast(tr("Points: %1").arg(reason(m)));
         });
}

void OvcpViews::setIn(const QString &clip, double sec) { sendPoints(clip, "IN", qRound64(std::max(0.0, sec) * 1000)); }

void OvcpViews::setOut(const QString &clip, double sec) {
    const qint64 length = m_client->clipLength(clip), ms = qRound64(sec * 1000);
    sendPoints(clip, "OUT", length > 0 && ms >= length - 50 ? 0 : ms);
}

void OvcpViews::setPoints(const QString &clip, double in, double out) {
    if (clip.isEmpty())
        return;
    const qint64 length = m_client->clipLength(clip), a = qRound64(in * 1000);
    qint64 b = qRound64(out * 1000);
    if (length > 0 && b >= length - 50)
        b = 0;
    auto ms = [](qint64 v) { return v > 0 ? QString::number(v) : QString("NONE"); };
    send(QString("POINTS %1 IN %2 OUT %3").arg(OvcpLine::quote(clip), ms(a), ms(b)), tr("In and out"), [this](const OvcpMessage &m) {
        if (m.code == 403)
            emit toast(tr("The in point comes before the out point"));
        else if (!m.ok())
            emit toast(tr("Points: %1").arg(reason(m)));
    });
}

void OvcpViews::nudgeIn(const QString &clip, double deltaSec) {
    const QJsonObject p = m_game->points().value(clip).toObject();
    setIn(clip, p.value("in").toDouble() / 1000 + deltaSec);
}

void OvcpViews::nudgeOut(const QString &clip, double deltaSec) {
    const QJsonObject p = m_game->points().value(clip).toObject();
    const double length = m_client->clipLength(clip) / 1000.0;
    const double now = p.value("out").isDouble() ? p.value("out").toDouble() / 1000 : length;
    const double in = p.value("in").toDouble() / 1000;
    setOut(clip, std::max(in + 1, length > 0 ? std::min(length, now + deltaSec) : now + deltaSec));
}
QVariantMap OvcpViews::gains() const { return m_game->gains().toVariantMap(); }

void OvcpViews::setGain(const QString &clip, double db) {
    if (clip.isEmpty())
        return;
    db = std::clamp(std::round(db * 10) / 10, -20.0, 10.0);
    const QString cmd = QString("GAIN %1 %2").arg(OvcpLine::quote(clip), db == 0 ? QString("NONE") : QString::number(db, 'f', 1));
    if (m_client->connected()) {
        AskedGain &a = m_askedGains[clip];
        a.db = db;
        ++a.open;
    }
    send(cmd, tr("Level"), [this, clip](const OvcpMessage &m) {
        const auto a = m_askedGains.find(clip);
        // the event follows the answer; none does when it was refused, or was that already
        if (a != m_askedGains.end() && --a->open <= 0 && (!m.ok() || qFuzzyCompare(1 + a->db, 1 + m_game->gains().value(clip).toDouble())))
            m_askedGains.erase(a);
        refusal(m, tr("Level"));
    });
}

QVariantMap OvcpViews::sponsors() const { return m_game->sponsors().toVariantMap(); }

void OvcpViews::setSponsor(const QString &clip, const QString &name) {
    if (clip.isEmpty())
        return;
    QString is = name.simplified().left(60);
    const QJsonObject all = m_game->sponsors();
    for (const QJsonValue &v : all)
        if (v.toString().compare(is, Qt::CaseInsensitive) == 0) {
            is = v.toString();
            break;
        }
    send(QString("SPONSOR %1 %2").arg(OvcpLine::quote(clip), is.isEmpty() ? QString("NONE") : OvcpLine::quote(is)), tr("Sponsor"), [this](const OvcpMessage &m) { refusal(m, tr("Sponsor")); });
}

QVariantMap OvcpViews::levels() const { return m_game->levels().toVariantMap(); }

void OvcpViews::setLevels(const QString &clip, const QVariantList &points) {
    if (clip.isEmpty())
        return;
    QString cmd = "LEVELS " + OvcpLine::quote(clip);
    for (const QVariant &v : points) {
        const QVariantList p = v.toList();
        if (p.size() == 2)
            cmd += QString(" %1 %2").arg(qint64(std::max(0.0, std::round(p[0].toDouble())))).arg(std::clamp(p[1].toDouble(), -30.0, 30.0), 0, 'f', 1);
    }
    send(points.isEmpty() ? cmd + " NONE" : cmd, tr("Level"), [this](const OvcpMessage &m) { refusal(m, tr("Level")); });
}

void OvcpViews::nudgeGain(const QString &clip, double deltaDb) {
    const auto a = m_askedGains.constFind(clip);
    setGain(clip, (a != m_askedGains.constEnd() ? a->db : m_game->gains().value(clip).toDouble()) + deltaDb);
}

QVariantMap OvcpViews::spotify() const {
    return m_client->state().value("streaming").toObject().value("spotify").toObject().toVariantMap();
}

bool OvcpViews::playing() const { return !stoppableLanes(m_game->channels()).isEmpty(); }

QVariantMap OvcpViews::score() const {
    const QVariantMap s = m_game->score();
    return {{"home", s.value("home")},
            {"away", s.value("away")},
            {"homeCode", s.value("homeCode")},
            {"awayCode", s.value("awayCode")},
            {"top", s.value("top")},
            {"clock", s.value("clock")}};
}

// ---------- Planning ----------

/// As people type it: small letters, no accents, and no apostrophes or dashes ("own/Lioness – Lejoninnorna").
static QString plain(const QString &s) {
    static const QRegularExpression none("[\\p{M}'’`]"), space("[^\\p{L}\\p{N}]+");
    return s.normalized(QString::NormalizationForm_KD).toLower().remove(none).replace(space, " ");
}

QString OvcpViews::songTitle(const QString &clip) const {
    const QString t = m_client->trackTitle(clip);
    return t.isEmpty() ? title(clip) : t;
}

QList<LaneMix> OvcpViews::mixesOf(const QString &addr) const { return laneMixes(laneSongs(lane(addr))); }

void OvcpViews::makeMixNext(const QString &addr, int mix) {
    const QList<LaneMix> all = mixesOf(addr);
    if (mix >= 0 && mix < all.size() && all[mix].st != "p" && all[mix].st != "n")
        send(QString("CUE %1 %2").arg(addr).arg(all[mix].first + 1), tr("Next"));
}

void OvcpViews::moveMix(const QString &addr, int mix, const QString &to, int before) {
    const QList<LaneMix> all = mixesOf(addr);
    if (mix < 0 || mix >= all.size() || all[mix].st == "p" || lane(to).isEmpty())
        return;
    const LaneMix &m = all[mix];
    int at = placeBefore(to, before);
    if (addr == to && at > m.first + 1)
        at -= m.size; // the places are counted without what is moved
    if (addr == to && at == m.first + 1)
        return;
    QString c = QString("MOVE %1 PLAN %2 %3").arg(addr).arg(m.first + 1).arg(at);
    if (m.size > 1)
        c += QString(" COUNT %1").arg(m.size);
    if (addr != to)
        c += " TO " + to;
    edit({addr, to}, {c}, tr("Move"));
}

int OvcpViews::placeBefore(const QString &addr, int mix) const {
    const QList<LaneMix> all = mixesOf(addr);
    return (mix >= 0 && mix < all.size() ? all[mix].first : all.isEmpty() ? 0 : all.last().first + all.last().size) + 1;
}

QString OvcpViews::laneLeft(const QString &addr) const {
    const QJsonObject l = lane(addr), fg = l.value("foreground").toObject();
    const QJsonValue left = l.value("time").toObject().value("left");
    if (!left.isDouble())
        return {};
    // it goes down while the lane plays for the arena, and in the pause before its next song
    const bool runs = fg.isEmpty() ? l.value("delay").isDouble() : !fg.value("paused").toBool() && !fg.value("preview").toBool();
    return tr("%1 left").arg(mmss(std::max<qint64>(0, left.toInteger() - (runs ? m_game->sinceRead() : 0))));
}

QString OvcpViews::laneNote(const QString &addr, bool brief) const {
    const QList<LaneMix> mixes = mixesOf(addr);
    if (mixes.isEmpty())
        return {};
    const bool many = std::any_of(mixes.begin(), mixes.end(), [](const LaneMix &m) { return m.size > 1; });
    const auto n = mixes.size();
    QStringList out{many ? (n == 1 ? tr("1 mix") : tr("%1 mixes").arg(n)) : n == 1 ? tr("1 song") : tr("%1 songs").arg(n)};
    const QJsonObject l = lane(addr), time = l.value("time").toObject(), fg = l.value("foreground").toObject();
    if (time.isEmpty())
        return out.first(); // a server from before #135
    out << (time.value("about").toBool() ? QStringLiteral("≈ ") : QString()) + mmss(time.value("total").toInteger());
    const bool sounds = !fg.isEmpty() && !fg.value("preview").toBool();
    if (time.value("left").isNull())
        out << tr("loops");
    else if (!sounds && fg.isEmpty() && l.value("delay").isDouble()) // the pause before its next song: it plays on
        out << laneLeft(addr).replace(' ', QChar::Nbsp); // never "1:00" on one line and "left" on the next
    if (brief && out.size() > 2)
        out.removeFirst();
    return out.join(QStringLiteral(" · "));
}

void OvcpViews::removeMix(const QString &addr, int mix) {
    const QList<LaneMix> all = mixesOf(addr);
    if (mix < 0 || mix >= all.size() || all[mix].st == "p")
        return;
    edit({addr}, {QString("CLEAR %1 PLAN %2").arg(addr).arg(all[mix].first + 1) + (all[mix].size > 1 ? QString(" COUNT %1").arg(all[mix].size) : QString())}, tr("Remove"));
}

void OvcpViews::dropSong(const QString &clip, const QString &to, int before) {
    if (!clip.isEmpty() && !lane(to).isEmpty())
        edit({to}, {QString("LOADBG %1 %2 PLAN %3").arg(to, OvcpLine::quote(clip)).arg(placeBefore(to, before))}, tr("Add"));
}

void OvcpViews::lookUp(const QString &link) {
    const QString l = link.trimmed();
    if (l == m_link)
        return;
    m_link = l;
    m_linked.clear();
    emit linkedChanged();
    send("STREAMING LINK " + OvcpLine::quote(l), tr("Link"), [this, l](const OvcpMessage &m) {
        if (l != m_link)
            return; // another one was written since
        if (!m.ok()) {
            m_link.clear();
            emit toast(m.code == 503 ? tr("Spotify is off or not logged in on the server (Setup › Spotify)")
                                     : m.code == 404 ? tr("Nothing found at that link")
                                     : m.code == 403 ? tr("Not a link of a service the server knows")
                                                     : tr("Link: %1").arg(reason(m)));
            return;
        }
        for (const QJsonValue &v : QJsonDocument::fromJson(m.body.value(0).toUtf8()).array())
            m_linked << v.toObject().value("clip").toString();
        emit linkedChanged();
    });
}

void OvcpViews::songsNews() {
    ++m_songsRev;
    emit songsChanged();
}

QSet<QString> OvcpViews::used() const {
    QSet<QString> out;
    for (const QVariant &l : m_lanes)
        for (const QVariant &m : l.toMap().value("mixes").toList())
            for (const QVariant &s : m.toMap().value("songs").toList())
                out << s.toMap().value("clip").toString();
    return out;
}

void OvcpViews::setSongFilter(const QString &what, const QVariant &given) {
    const QVariant value = given.canConvert<QJSValue>() ? given.value<QJSValue>().toVariant() : given;
    const bool none = !value.isValid() || (value.typeId() == QMetaType::QString ? value.toString().isEmpty()
                                           : value.canConvert<QVariantList>()   ? value.toList().isEmpty()
                                                                                : value.toDouble() <= 0);
    if (none ? !m_filter.contains(what) : m_filter.value(what) == value)
        return;
    if (none)
        m_filter.remove(what);
    else
        m_filter[what] = value;
    songsNews();
}

void OvcpViews::clearSongFilter() {
    if (m_filter.isEmpty())
        return;
    m_filter.clear();
    songsNews();
}

/// The files, the venues' songs that are none of them (#178), and the Spotify tracks. A track that is a venue's song is that song.
QStringList OvcpViews::allSongs() const {
    QSet<QString> same;
    for (const QString &c : m_client->venueClips())
        same << m_client->facts(c).spotify;
    QStringList out = m_client->clips() + m_client->venueClips();
    for (const QString &c : m_client->trackClips())
        if (!same.contains(c))
            out << c;
    return out;
}

int OvcpViews::librarySize() const { return int(allSongs().size()); }

QVariantList OvcpViews::styles() const {
    QMap<QString, QPair<QString, int>> all; // by the name in small letters: "rock" is Rock
    int none = 0;
    for (const QString &c : allSongs()) {
        const QString s = m_client->facts(c).style;
        if (s.isEmpty()) {
            ++none;
            continue;
        }
        auto &one = all[s.toLower()];
        if (one.first.isEmpty())
            one.first = s.left(1).toUpper() + s.mid(1);
        ++one.second;
    }
    QList<QPair<QString, int>> order = all.values();
    std::stable_sort(order.begin(), order.end(), [](const auto &a, const auto &b) { return a.second > b.second; });
    if (none)
        order << qMakePair(QString(), none);
    QVariantList out;
    for (const auto &[name, count] : order)
        out << QVariantMap{{"name", name}, {"count", count}};
    return out;
}

QVariantList OvcpViews::library(const QString &text, const QString &sort, bool down) const {
    const QString t = text.trimmed();
    const bool link = t.startsWith("http", Qt::CaseInsensitive) || t.startsWith("spotify:", Qt::CaseInsensitive);
    const QStringList words = link ? QStringList() : plain(t).split(' ', Qt::SkipEmptyParts);
    const QVariantMap f = link ? QVariantMap() : m_filter;
    const QString from = f.value("from").toString(), use = f.value("used").toString();
    QStringList styles;
    for (const QVariant &s : f.value("styles").toList())
        styles << s.toString().toLower();
    const QSet<QString> inLanes = use.isEmpty() ? QSet<QString>() : used();
    // a limit at either end: a song that has no value is out
    const auto within = [&f](const QString &what, double x) {
        const double a = f.value(what + "From").toDouble(), b = f.value(what + "To").toDouble();
        return (a <= 0 && b <= 0) || (x > 0 && x >= a && (b <= 0 || x <= b));
    };
    struct One {
        QVariantMap song;
        QString words;
        double number;
    };
    QList<One> all;
    for (const QString &c : link ? m_linked : allSongs()) {
        const OvcpClient::Facts k = m_client->facts(c);
        const bool spotify = c.startsWith("spotify:");
        const double length = m_client->clipLength(c) / 1000.0;
        const bool venue = OvcpClient::isVenue(c);
        if ((!from.isEmpty() && from != (spotify ? "spotify" : venue ? "venue" : "file")) || (!use.isEmpty() && inLanes.contains(c) != (use == "in"))
            || (!styles.isEmpty() && !styles.contains(k.style.toLower())) || !within("tempo", k.tempo) || !within("length", length))
            continue;
        const QString title = songTitle(c), hay = words.isEmpty() ? QString() : plain(c + " " + title + " " + k.title + " " + k.artist + " " + k.style);
        if (!std::all_of(words.begin(), words.end(), [&](const QString &w) { return hay.contains(w); }))
            continue;
        // by the tags; a file without an artist there often has it in its name
        QString artist = k.artist, name = k.artist.isEmpty() || k.title.isEmpty() ? title : k.title;
        if (const qsizetype at = title.indexOf(QStringLiteral(" – ")); artist.isEmpty() && at > 0) {
            artist = title.left(at);
            name = title.mid(at + 3);
        }
        const QString more = title.contains(artist, Qt::CaseInsensitive) ? QString() : artist;
        One o{{{"clip", c}, {"title", title}, {"name", name}, {"artist", artist}, {"more", more}, {"length", length}, {"style", k.style}, {"tempo", k.tempo}, {"spotify", spotify}, {"venue", venue}, {"away", k.away}, {"check", k.check}, {"track", k.spotify}}, {}, 0};
        o.words = sort == "artist" && !artist.isEmpty() ? artist + " " + name : name;
        o.number = sort == "length" ? length : sort == "tempo" ? k.tempo : sort == "added" ? double(k.added) : 0;
        all << o;
    }
    if (sort == "name" || sort == "artist") {
        std::stable_sort(all.begin(), all.end(), [down](const One &a, const One &b) {
            const int c = a.words.localeAwareCompare(b.words);
            return down ? c > 0 : c < 0;
        });
    } else if (!sort.isEmpty()) {
        std::stable_sort(all.begin(), all.end(), [down](const One &a, const One &b) {
            if ((a.number > 0) != (b.number > 0))
                return a.number > 0;
            if (a.number != b.number)
                return down ? a.number > b.number : a.number < b.number;
            return a.words.localeAwareCompare(b.words) < 0;
        });
    }
    QVariantList out;
    for (const One &o : all)
        out << o.song;
    return out;
}

void OvcpViews::replace(const QString &addr, int entry, const QJsonObject &e, const QString &what) {
    if (e != planOf(lane(addr)).at(entry - 1).toObject())
        edit({addr}, {loadEdited(addr, e, entry)}, what);
}

void OvcpViews::setPart(const QString &addr, int entry, double start, double end) {
    QJsonObject e = planOf(lane(addr)).at(entry - 1).toObject();
    if (e.isEmpty())
        return;
    const qint64 length = m_client->clipLength(e.value("clip").toString());
    qint64 to = qRound64(end * 1000);
    if (length > 0)
        to = std::min(to, length);
    e["seek"] = std::max<qint64>(0, std::min(qRound64(start * 1000), to - 500));
    e["end"] = to;
    replace(addr, entry, e, tr("Trim"));
}

Room OvcpViews::roomOn(const QString &addr) const {
    const QJsonObject l = lane(addr), starts = l.value("starts").toObject(), ends = l.value("ends").toObject();
    return [this, starts, ends](const QJsonObject &e) {
        const QString clip = e.value("clip").toString();
        Extent x;
        x.length = m_client->clipLength(clip);
        x.in = starts.value(clip).toInteger();
        x.out = ends.value(clip).toInteger();
        const bool own = e.contains("end");
        x.start = own ? e.value("seek").toInteger() : x.in;
        x.end = own ? e.value("end").toInteger() : x.out > 0 ? x.out : x.length;
        if (x.length > 0)
            x.end = std::min(x.end, x.length);
        return x;
    };
}

std::optional<OvcpViews::Meeting> OvcpViews::meeting(const QString &addr, int entry) const {
    const QJsonArray all = planOf(lane(addr));
    if (entry < 2 || entry > all.size())
        return {};
    Meeting m{all[entry - 2].toObject(), all[entry - 1].toObject(), roomOn(addr), false};
    for (const LaneMix &x : mixesOf(addr))
        m.held = m.held || (x.st == "p" && entry - 2 >= x.first && entry - 2 < x.first + x.size);
    uncross(m.a, m.b, m.room);
    return m;
}

void OvcpViews::setPlan(const QString &addr, const QJsonArray &to, const QString &what) { edit({addr}, planEdits(addr, planOf(lane(addr)), to), what); }

void OvcpViews::setJoin(const QString &addr, int entry, const QString &kind, double sec) {
    QJsonArray all = planOf(lane(addr));
    if (entry < 1 || entry > all.size())
        return;
    const auto m = meeting(addr, entry);
    QJsonObject a = m ? m->a : QJsonObject(), b = joinedBy(m ? m->b : all[entry - 1].toObject(), kind, qRound64(sec * 1000), a);
    if ((kind == "cut" || kind == "mix") && b.contains("delay"))
        return emit toast(tr("Spotify plays one song at a time: a delay is what fits between two of its songs"));
    if (m && kind == "mix")
        cross(a, b, qRound64(sec * 1000), m->room, m->held);
    if (m)
        all[entry - 2] = a;
    all[entry - 1] = b;
    setPlan(addr, all, kind == "mix" ? tr("Crossfade") : kind == "delay" ? tr("Delay") : tr("Join"));
}

QVariantMap OvcpViews::crossing(const QString &addr, int entry, double sec) const {
    const auto m = meeting(addr, entry);
    if (!m)
        return {};
    QJsonObject a = m->a, b = m->b;
    const Extent x = m->room(a), y = m->room(b);
    cross(a, b, qRound64(sec * 1000), m->room, m->held);
    const qint64 over = b["past"][0].toInteger(), sooner = b["past"][1].toInteger(), ms = b.value("mix").toInteger();
    const auto name = [this](const QJsonObject &e) { return songTitle(e.value("clip").toString()).section(QStringLiteral(" – "), -1); };
    // why it is not in the middle of the cut
    QString note;
    if (over + sooner == 0)
        note = tr("Ends with %1: neither song has more sound at the cut").arg(name(a));
    else if (over == 0)
        note = tr("Ends at the cut: %1 has no more sound after it").arg(name(a));
    else if (sooner == 0)
        note = tr("Begins at the cut: %1 has no sound before it").arg(name(b));
    else if (std::abs(over - sooner) > 1)
        note = tr("Not in the middle: %1 has too little sound past the cut").arg(name(over < sooner ? a : b));
    return {{"sec", ms / 1000.0}, {"over", over / 1000.0}, {"start", (y.start - sooner) / 1000.0}, {"end", (x.end + over) / 1000.0}, {"note", note}};
}

QVariantMap OvcpViews::crossingBy(const QString &addr, int entry, double by) const {
    const auto m = meeting(addr, entry);
    const QJsonObject now = planOf(lane(addr)).at(entry - 1).toObject();
    if (!m)
        return {};
    const qint64 was = now.value("mix").toInteger(), over = now["past"][0].toInteger();
    // one that begins at the cut gets longer at its end
    if (over >= was)
        return crossing(addr, entry, std::max(.1, was / 1000.0 - by));
    const qint64 left = was - over - qRound64(by * 1000);
    const Extent x = m->room(m->a), y = m->room(m->b);
    qint64 least = 100, most = 600000;
    while (most - least > 1) {
        const qint64 mid = (least + most) / 2;
        const Crossing c = crossingOf(x, y, mid, m->held);
        (c.ms == mid && c.ms - c.over <= left ? least : most) = mid;
    }
    return crossing(addr, entry, least / 1000.0);
}

void OvcpViews::cutSong(const QString &addr, int entry, double start, double at, double end) {
    QJsonObject a = planOf(lane(addr)).at(entry - 1).toObject();
    if (a.isEmpty() || at < start + 0.5 || at > end - 0.5)
        return; // too near an edge for a part of its own
    if (a.value("clip").toString().startsWith("spotify:")) {
        emit toast(tr("Spotify plays one song at a time: its songs cannot be cut in two"));
        return;
    }
    QJsonObject b = a;
    a["seek"] = qRound64(start * 1000);
    a["end"] = b["seek"] = qRound64(at * 1000);
    b["end"] = qRound64(end * 1000);
    a.remove("fade"); // the mix's end is the second part's
    b = joinedBy(b, "cut", 0, a);
    edit({addr}, {loadAgain(addr, b, entry + 1), loadEdited(addr, a, entry)}, tr("Cut"));
}

void OvcpViews::healCut(const QString &addr, int entry) {
    const QJsonArray all = planOf(lane(addr));
    if (const QJsonObject one = healed(all, entry, m_client->clipLength(all.at(entry - 1).toObject().value("clip").toString())); !one.isEmpty())
        edit({addr}, {QString("CLEAR %1 PLAN %2").arg(addr).arg(entry), loadEdited(addr, one, entry - 1)}, tr("One song again"));
}

void OvcpViews::unmix(const QString &addr, int mix) {
    const QList<LaneMix> of = mixesOf(addr);
    if (mix < 0 || mix >= of.size() || of[mix].st == "p")
        return;
    QJsonArray all = planOf(lane(addr));
    for (int i = of[mix].first + 1; i < of[mix].first + of[mix].size; ++i) {
        QJsonObject a = all[i - 1].toObject(), b = all[i].toObject();
        uncross(a, b, roomOn(addr));
        all[i - 1] = a;
        all[i] = joinedBy(b, "end", 0, a);
    }
    setPlan(addr, all, tr("Join"));
}

void OvcpViews::setFade(const QString &addr, int entry, double sec) {
    QJsonObject e = planOf(lane(addr)).at(entry - 1).toObject();
    if (e.isEmpty())
        return;
    e["fade"] = std::max<qint64>(200, qRound64(sec * 1000));
    replace(addr, entry, e, tr("Fade-out"));
}

void OvcpViews::moveAlone(const QString &addr, int entry, const QString &to, int at, bool joined) {
    if (lane(to).isEmpty())
        return;
    edit({addr, to}, OvcpRules::moveAlone(addr, planOf(lane(addr)), entry, to, planOf(lane(to)), at, joined, roomOn(addr), roomOn(to)), tr("Move"));
}

void OvcpViews::insertSong(const QString &clip, const QString &to, int at, bool joined) {
    if (clip.isEmpty() || lane(to).isEmpty())
        return;
    QJsonArray all = planOf(lane(to));
    at = std::clamp(at, 1, int(all.size()) + 1);
    QJsonObject e{{"clip", clip}};
    if (joined && at > 1)
        e = joinedBy(e, "cut", 0, all.at(at - 2).toObject());
    // into a crossfade over a cut (#341): the first has its end again, and the second is faded in after the new song
    QJsonArray was = all;
    was.insert(at - 1, e);
    if (const auto m = meeting(to, at); m && all[at - 1].toObject().contains("past")) {
        QJsonObject before = m->a, after = m->b, mid = e;
        cross(mid, after, after.value("mix").toInteger(), m->room);
        all[at - 2] = before;
        all[at - 1] = after;
        all.insert(at - 1, mid);
    } else {
        all.insert(at - 1, e);
    }
    edit({to}, QStringList{loadAgain(to, e, at)} + planEdits(to, was, all), tr("Add"));
}

void OvcpViews::removeAlone(const QString &addr, int entry) {
    const QJsonArray all = planOf(lane(addr));
    if (entry < 1 || entry > all.size())
        return;
    QJsonArray was = all, to = all;
    // the crossfades over a cut go with it: the songs beside it have their part again (#341)
    for (const int n : {entry, entry + 1})
        if (n >= 2 && n <= to.size()) {
            QJsonObject a = to[n - 2].toObject(), b = to[n - 1].toObject();
            uncross(a, b, roomOn(addr));
            to[n - 2] = a;
            to[n - 1] = b;
        }
    was.removeAt(entry - 1);
    to.removeAt(entry - 1);
    if (const QJsonObject next = to.at(entry - 1).toObject(); next.value("auto").toBool())
        to[entry - 1] = joinedBy(next, all[entry - 1].toObject().value("auto").toBool() ? "cut" : "end", 0, entry > 1 ? to.at(entry - 2).toObject() : QJsonObject());
    edit({addr}, QStringList{QString("CLEAR %1 PLAN %2").arg(addr).arg(entry)} + planEdits(addr, was, to), tr("Remove"));
}

// ---------- undo (#315) ----------

QJsonObject OvcpViews::laneNow(const QString &addr) const {
    return m_told.value(addr.section('-', 0, 0)).toObject().value("layers").toObject().value(addr.section('-', 1, 1)).toObject();
}

void OvcpViews::look(std::function<void()> then) {
    ++m_open;
    m_client->request("INFO", [this, round = m_round, then](const OvcpMessage &m) {
        if (round != m_round)
            return;
        m_told = m.json().value("channels").toObject();
        if (then)
            then();
        if (round == m_round && --m_open == 0)
            settled();
    });
}

void OvcpViews::edit(const QStringList &lanes, const QStringList &cmds, const QString &what) {
    if (cmds.isEmpty())
        return;
    if (!m_client->connected())
        return send(cmds.first(), what); // says so
    if (!m_edit)
        m_edit = Edit{what, {}, {}, {}};
    // The server does it in this order: how the lanes are, the edit, and how they are then. Our own are told later.
    look([this, lanes] {
        for (const QString &a : lanes)
            if (m_edit && !m_edit->was.contains(a))
                m_edit->was[a] = planOf(laneNow(a));
    });
    for (const QString &c : cmds)
        send(c, what);
    look();
}

/// All that was sent is answered, and the lanes are told.
void OvcpViews::settled() {
    const std::optional<Edit> mine = std::exchange(m_edit, {});
    const auto goal = std::exchange(m_goal, {});
    m_moving.reset();
    // an edit made before the undo was answered: how the lanes were before it is how the undo left them (#342)
    for (auto l = goal.begin(); l != goal.end(); ++l)
        if (!samePlan(*l, mine && mine->was.contains(l.key()) ? mine->was[l.key()] : planOf(laneNow(l.key()))))
            return forgetEdits(); // some of it was refused, which was said
    if (mine) {
        Edit e = *mine;
        bool other = false;
        for (auto l = e.was.begin(); l != e.was.end(); ++l) {
            e.is[l.key()] = planOf(laneNow(l.key()));
            other = other || !samePlan(*l, e.is[l.key()]);
        }
        if (other) { // else it was refused
            m_undo << e;
            if (m_undo.size() > 100)
                m_undo.removeFirst();
            m_redo.clear();
            emit editsChanged();
        }
    }
    if (!m_asked.isEmpty())
        step(m_asked.takeFirst() ? m_undo : m_redo);
}

void OvcpViews::forgetEdits() {
    ++m_round;
    m_open = 0;
    m_edit.reset();
    m_goal.clear();
    m_undo.clear();
    m_redo.clear();
    m_asked.clear();
    m_moving.reset();
    emit editsChanged();
}

void OvcpViews::step(QList<Edit> &from) {
    const bool back = &from == &m_undo;
    if (m_open) // what it undoes is on its way
        m_asked << back;
    else if (from.isEmpty())
        m_asked.clear();
    else if (m_client->connected())
        look([this, back] { stepNow(back); });
}

void OvcpViews::stepNow(bool back) {
    QList<Edit> &from = back ? m_undo : m_redo;
    if (m_edit) { // one came between
        m_asked.prepend(back);
        return;
    }
    if (from.isEmpty())
        return;
    const Edit e = from.last();
    const auto over = [this](const QString &why) {
        forgetEdits();
        emit toast(why);
    };
    const auto plays = [this, back](const QString &addr) {
        m_asked.clear();
        emit toast((back ? tr("%1 plays: undo when it has stopped") : tr("%1 plays: redo when it has stopped")).arg(laneNow(addr).value("name").toString()));
    };
    // A lane that plays is left alone (#342): for the arena, by ourselves with Space, or in the headphones.
    const QString heard = m_game->headphones().value("from").toString();
    if (!e.lane.isEmpty()) {
        const QJsonObject l = laneNow(e.lane);
        if (l.isEmpty())
            return over(tr("The lane is not there any more: there is nothing to undo"));
        if (!laneStuck(l).isEmpty() || l.value("foreground").toObject().value("preview").toBool() || e.lane == heard) // the server moves neither of the first two
            return plays(e.lane);
        m_moving = e;
        const int ch = back ? e.wasCh : e.ch;
        emit placeLane(e.lane, ch, back ? e.wasAt : e.at);
        if (m_moving && ch == e.lane.section('-', 0, 0).toInt()) { // it is there already
            m_moving.reset();
            from.removeLast();
            emit editsChanged();
        }
        look(); // answered after the move
        return;
    }
    const QMap<QString, QJsonArray> &is = back ? e.is : e.was, &to = back ? e.was : e.is;
    QMap<QString, QJsonObject> now;
    for (auto l = is.begin(); l != is.end(); ++l) {
        now[l.key()] = laneNow(l.key());
        if (now[l.key()].isEmpty())
            return over(tr("The lane is not there any more: there is nothing to undo"));
        if (!samePlan(*l, planOf(now[l.key()])))
            return over(tr("%1 was changed from elsewhere: there is nothing to undo").arg(now[l.key()].value("name").toString()));
    }
    for (auto l = now.begin(); l != now.end(); ++l) {
        const QJsonObject fg = l->value("foreground").toObject();
        if ((!fg.isEmpty() && !fg.value("paused").toBool()) || l->value("delay").isDouble() || l.key() == heard)
            return plays(l.key());
    }
    const std::optional<QStringList> cmds = plansTo(now, to);
    if (!cmds) {
        const auto busy = std::find_if(now.begin(), now.end(), [](const QJsonObject &l) { return l.value("foreground").isObject() || l.value("suspended").isObject(); });
        return plays(busy == now.end() ? now.firstKey() : busy.key());
    }
    from.removeLast();
    (back ? m_redo : m_undo) << e;
    emit editsChanged();
    m_goal = to;
    for (const QString &c : *cmds)
        send(c, back ? tr("Undo") : tr("Redo"));
    look();
}

void OvcpViews::lanePlaced(const QString &addr, int wasAt, const QString &as, int at) {
    const auto ch = [](const QString &a) { return a.section('-', 0, 0).toInt(); };
    if (addr != as) { // it has another address in all that was done before
        const auto rename = [&](Edit &e) {
            if (e.lane == addr)
                e.lane = as;
            for (auto *plans : {&e.was, &e.is})
                if (plans->contains(addr))
                    plans->insert(as, plans->take(addr));
        };
        std::for_each(m_undo.begin(), m_undo.end(), rename);
        std::for_each(m_redo.begin(), m_redo.end(), rename);
        if (m_edit)
            rename(*m_edit);
    }
    if (m_moving && m_moving->lane == addr) {
        const bool back = !m_undo.isEmpty() && m_undo.last().lane == as && m_moving->wasCh == ch(as) && m_moving->wasAt == at;
        QList<Edit> &from = back ? m_undo : m_redo;
        if (!from.isEmpty())
            (back ? m_redo : m_undo) << from.takeLast();
    } else {
        m_undo << Edit{tr("Move lane"), {}, {}, as, ch(addr), wasAt, ch(as), at};
        m_redo.clear();
    }
    m_moving.reset();
    emit editsChanged();
}

void OvcpViews::listen(const QString &addr, int entry, double sec) {
    if (entry < 1)
        return;
    // What is in the headphones stays there when its line is moved, also with their button off since (#215): the arena never
    // gets it by that. The other way round, the arena's ends first.
    if (m_game->listening() || m_game->headphones().value("from") == addr) {
        if (!previewClip(lane(addr)).isEmpty())
            send(QString("STOP %1").arg(addr), tr("Stop preview"));
        return m_game->hear(addr, entry, sec < 0 ? -1 : qRound64(sec * 1000));
    }
    QString c = QString("PLAY %1 PREVIEW PLAN %2").arg(addr).arg(entry);
    if (sec >= 0)
        c += QString(" SEEK %1").arg(qRound64(sec * 1000));
    send(c, tr("Listen"), [this](const OvcpMessage &m) {
        if (m.code == 404)
            emit toast(tr("Listen: that song is not in the music folder"));
        else if (!m.ok())
            emit toast(tr("Listen: %1").arg(reason(m)));
    });
}

QVariantList OvcpViews::wavePart(const QString &clip, double from, double to, int bars) {
    if (clip.isEmpty() || clip.startsWith("spotify:") || OvcpClient::isVenue(clip) || !m_client->connected() || bars < 1 || to <= from)
        return {};
    // asked for in whole pieces of the song, so that a drag or a zoom asks for nothing new: long ones, or short and fine
    const double piece = (to - from) / bars < 0.09 ? 10 : 60;
    QVariantList out;
    for (int i = 0; i < bars; ++i) {
        const double a = from + (to - from) * i / bars, b = from + (to - from) * (i + 1) / bars;
        const int k = int(std::max(0.0, a) / piece);
        const QString key = QString("%1:%2:%3").arg(piece).arg(k).arg(clip);
        auto it = m_parts.constFind(key);
        if (it == m_parts.constEnd()) {
            m_parts.insert(key, {}); // asked once
            m_client->request(QString("WAVEFORM %1 SEEK %2 LENGTH %3").arg(OvcpLine::quote(clip)).arg(qint64(k * piece * 1000)).arg(qint64(piece * 1000)),
                              [this, key](const OvcpMessage &m) {
                                  if (!m.ok())
                                      return;
                                  m_parts[key] = m.json().value("peaks").toArray().toVariantList();
                                  emit waveformsChanged();
                              });
            it = m_parts.constFind(key);
        }
        const int n = int(it->size());
        double most = 0;
        if (n) {
            const int x = std::clamp(int((a - k * piece) / piece * n), 0, n - 1), y = std::clamp(int(std::ceil((b - k * piece) / piece * n)), x + 1, n);
            for (int j = x; j < y; ++j)
                most = std::max(most, it->at(j).toDouble());
        }
        out << most;
    }
    return out;
}

void OvcpViews::moveSong(const QString &addr, int from, int to) {
    if (from >= 1 && to >= 1 && from != to)
        send(QString("MOVE %1 PLAN %2 %3").arg(addr).arg(from).arg(to), tr("Move"));
}

void OvcpViews::removeSong(const QString &addr, int entry) {
    if (entry >= 1)
        send(QString("CLEAR %1 %2").arg(addr).arg(entry), tr("Remove"));
}

static QString stopFirst() { return OvcpViews::tr("Stop the music first: a new game starts only while nothing plays"); }

bool OvcpViews::newGameWaits() {
    const QJsonObject all = m_game->channels();
    for (const QJsonValue &c : all)
        for (const QJsonValue &v : c.toObject().value("layers").toObject()) {
            // as the server has it: a preview counts, a song that is held for its next press does not
            const QJsonObject l = v.toObject(), fg = l.value("foreground").toObject();
            const bool held = l.value("hold").toBool() && fg.value("paused").toBool() && !fg.value("preview").toBool();
            if (l.value("delay").isDouble() || (!fg.isEmpty() && !held)) {
                emit toast(stopFirst());
                return true;
            }
        }
    return false;
}

void OvcpViews::newGame() {
    send("SESSION RESTART", tr("New game"), [this](const OvcpMessage &m) {
        if (m.code == 403)
            emit toast(stopFirst());
        else if (!m.ok())
            emit toast(tr("New game: %1").arg(reason(m)));
        else
            emit toast(tr("New game: every shortcut from its first song, 0–0"));
    });
}

// ---------- Tracks ----------

bool OvcpViews::add(const QString &addr, const QString &text) {
    const QString t = text.trimmed();
    if (t.isEmpty() || addr.isEmpty())
        return false;
    const QString name = lane(addr).value("name").toString();
    if (t.startsWith("http", Qt::CaseInsensitive) || t.startsWith("spotify:", Qt::CaseInsensitive)) {
        // a track, an album or a playlist: its tracks, each added to the lane in order
        send("STREAMING LINK " + OvcpLine::quote(t), tr("Add"), [this, addr, name](const OvcpMessage &m) {
            if (!m.ok()) {
                emit toast(m.code == 503 ? tr("Spotify is off or not logged in on the server (Setup › Spotify)")
                                         : m.code == 404 ? tr("Nothing found at that link")
                                         : m.code == 403 ? tr("Not a link of a service the server knows")
                                                         : tr("Add: %1").arg(reason(m)));
                return;
            }
            const QJsonArray tracks = QJsonDocument::fromJson(m.body.value(0).toUtf8()).array();
            for (const QJsonValue &v : tracks)
                send(QString("LOADBG %1 %2").arg(addr, OvcpLine::quote(v.toObject().value("clip").toString())), tr("Add"));
            emit toast(tr("Added %1 to %2").arg(tracks.size() == 1 ? tracks[0].toObject().value("title").toString() : tr("%1 songs").arg(tracks.size()), name));
        });
        return true;
    }
    if (!m_client->clips().contains(t) && !m_client->venueClips().contains(t)) {
        emit toast(tr("Not a Spotify link or a song in the music folder"));
        return false;
    }
    send(QString("LOADBG %1 %2").arg(addr, OvcpLine::quote(t)), tr("Add"), [this, t, name](const OvcpMessage &m) {
        emit toast(m.ok() ? tr("Added %1 to %2").arg(OvcpClient::isVenue(t) ? songTitle(t) : title(t), name) : tr("Add: %1").arg(reason(m)));
    });
    return true;
}


bool OvcpViews::hasSong(const QString &clip) const {
    return clip.startsWith("spotify:") || m_client->clips().isEmpty() || m_client->clips().contains(clip) || m_client->venueClips().contains(clip);
}

QVariantList OvcpViews::findSongs(const QString &text, int most) const {
    const QStringList words = plain(text).split(' ', Qt::SkipEmptyParts);
    QVariantList out;
    if (words.isEmpty())
        return out;
    for (const QString &c : m_client->clips() + m_client->venueClips()) {
        const QString hay = plain(c + " " + songTitle(c));
        if (!std::all_of(words.begin(), words.end(), [&](const QString &w) { return hay.contains(w); }))
            continue;
        out << QVariantMap{{"clip", c}, {"title", songTitle(c)}, {"folder", OvcpClient::isVenue(c) ? tr("At the venue") : c.section('/', 0, -2)}, {"length", m_client->clipLength(c) / 1000.0}};
        if (out.size() >= most)
            break;
    }
    return out;
}

void OvcpViews::nudgeStart(const QString &addr, const QString &clip, double deltaSec) {
    const QJsonObject l = lane(addr);
    const qint64 now = qint64(l.value("starts").toObject().value(clip).toDouble());
    // the start stays before the song's end point on the lane, as the server wants it
    const qint64 length = m_client->clipLength(clip);
    const qint64 end = qint64(l.value("ends").toObject().value(clip).toDouble(double(length)));
    const qint64 to = nudged(now, qint64(deltaSec * 1000), length > 0 ? std::min(length, end) : end);
    if (to != now)
        send(QString("START %1 %2 %3").arg(addr, OvcpLine::quote(clip)).arg(to), tr("Start point"));
}

double OvcpViews::playhead(const QString &addr, const QString &clip) const {
    const QVariantMap ears = m_game->headphones();
    if (!clip.isEmpty() && ears.value("from") == addr && ears.value("clip") == clip)
        return m_game->position(m_game->ear()) / 1000.0;
    const QJsonObject fg = lane(addr).value("foreground").toObject();
    if (fg.value("clip").toString() != clip || clip.isEmpty())
        return -1;
    return m_game->position(addr) / 1000.0;
}

void OvcpViews::preview(const QString &addr, const QString &clip) {
    if (!addr.isEmpty() && !clip.isEmpty())
        send(QString("PLAY %1 %2 PREVIEW").arg(addr, OvcpLine::quote(clip)), tr("Preview"), [this](const OvcpMessage &m) {
            if (m.code == 404)
                emit toast(tr("Preview: that song is not in the music folder"));
            else if (!m.ok())
                emit toast(tr("Preview: %1").arg(reason(m)));
        });
}

void OvcpViews::stopPreview(const QString &addr) {
    const QVariantMap ears = m_game->headphones();
    if (!addr.isEmpty() && (addr == m_game->ear() || ears.value("from") == addr))
        return m_game->stopHearing();
    // a preview's end leaves the lane as it was: nothing goes to Played (RP-83)
    if (!addr.isEmpty() && !previewClip(lane(addr)).isEmpty())
        send(QString("STOP %1").arg(addr), tr("Stop preview"));
}

void OvcpViews::nudgeEnd(const QString &addr, const QString &clip, double deltaSec) {
    const QJsonObject l = lane(addr);
    const qint64 length = m_client->clipLength(clip);
    const qint64 start = qint64(l.value("starts").toObject().value(clip).toDouble());
    const qint64 now = qint64(l.value("ends").toObject().value(clip).toDouble(double(length)));
    const qint64 to = endNudged(now, qint64(deltaSec * 1000), start, length);
    if (to == now)
        return;
    send(QString("ENDPOINT %1 %2 %3").arg(addr, OvcpLine::quote(clip), to >= length ? QString("NONE") : QString::number(to)), tr("End point"));
}

void OvcpViews::endAtPlayhead(const QString &addr, const QString &clip) {
    const double at = playhead(addr, clip);
    if (at < 0)
        return;
    send(QString("ENDPOINT %1 %2 %3").arg(addr, OvcpLine::quote(clip)).arg(qint64(at * 1000)), tr("End point"), [this](const OvcpMessage &m) {
        if (m.code == 403)
            emit toast(tr("The end comes after the start"));
        else if (!m.ok())
            emit toast(tr("End point: %1").arg(reason(m)));
    });
}

void OvcpViews::clearEnd(const QString &addr, const QString &clip) { send(QString("ENDPOINT %1 %2 NONE").arg(addr, OvcpLine::quote(clip)), tr("End point")); }

void OvcpViews::startAtPlayhead(const QString &addr, const QString &clip) {
    const double at = playhead(addr, clip);
    if (at < 0)
        return;
    // heard past the end point: that one goes, or the server refuses a start after it
    const QJsonValue end = lane(addr).value("ends").toObject().value(clip);
    if (end.isDouble() && at * 1000 >= end.toDouble())
        clearEnd(addr, clip);
    setStart(addr, clip, at);
}

void OvcpViews::setStart(const QString &addr, const QString &clip, double sec) {
    if (!addr.isEmpty() && !clip.isEmpty())
        send(QString("START %1 %2 %3").arg(addr, OvcpLine::quote(clip)).arg(qint64(std::max(0.0, sec) * 1000)), tr("Start point"));
}

void OvcpViews::setEnd(const QString &addr, const QString &clip, double sec) {
    if (addr.isEmpty() || clip.isEmpty())
        return;
    if (sec * 1000 >= m_client->clipLength(clip) - 50)
        clearEnd(addr, clip);
    else
        send(QString("ENDPOINT %1 %2 %3").arg(addr, OvcpLine::quote(clip)).arg(qint64(sec * 1000)), tr("End point"));
}

void OvcpViews::playFrom(const QString &addr, const QString &clip, double sec) {
    if (addr.isEmpty() || clip.isEmpty())
        return;
    const qint64 ms = qint64(std::max(0.0, sec) * 1000);
    if (addr == m_game->ear() && playhead(addr, clip) < 0)
        m_game->hearSong(clip, ms);
    else if (playhead(addr, clip) >= 0)
        send(QString("CALL %1 SEEK %2").arg(addr).arg(ms), tr("Play from here"));
    else
        send(QString("PLAY %1 %2 SEEK %3 PREVIEW").arg(addr, OvcpLine::quote(clip)).arg(ms), tr("Preview"));
}

// ---------- A/B ----------

QVariantMap OvcpViews::ab() const {
    const auto side = [this](const Side &s) { return s.clip.isEmpty() ? QVariantMap() : QVariantMap{{"clip", s.clip}, {"title", songTitle(s.clip)}, {"sec", s.sec}}; };
    return {{"a", side(m_a)}, {"b", side(m_b)}, {"on", m_abOn}};
}

void OvcpViews::abSet(const QString &side, const QString &clip, double sec) {
    if (clip.isEmpty())
        return;
    (side == "b" ? m_b : m_a) = Side{clip, std::max(0.0, sec)};
    if (m_abOn == side)
        m_abOn.clear();
    emit abChanged();
}

void OvcpViews::abSwitch() {
    if (m_a.clip.isEmpty() || m_b.clip.isEmpty())
        return;
    m_abOn = m_abOn == "a" ? "b" : "a";
    const Side &s = m_abOn == "a" ? m_a : m_b;
    m_game->hearSong(s.clip, qRound64(s.sec * 1000));
    emit abChanged();
}

QString OvcpViews::abKeep() {
    if (m_abOn.isEmpty())
        return {};
    const Side s = m_abOn == "a" ? m_a : m_b;
    setIn(s.clip, s.sec);
    abClear();
    return s.clip;
}

void OvcpViews::abClear() {
    if (!m_abOn.isEmpty())
        m_game->stopHearing();
    m_a = m_b = Side{};
    m_abOn.clear();
    emit abChanged();
}

// ---------- Sessions ----------

static QString sessionKey(const QString &name) { return name.toLower().remove(QRegularExpression("[^\\p{L}\\p{N}]")); }

void OvcpViews::sessionSave(const QString &name, bool overwrite) {
    const QString n = name.trimmed();
    const QString cmd = n.isEmpty() ? QString("SESSION SAVE") : "SESSION SAVE " + OvcpLine::quote(n) + (overwrite ? " OVERWRITE" : "");
    send(cmd, tr("Save"), [this, n](const OvcpMessage &m) {
        if (m.ok()) {
            const QString shown = n.isEmpty() ? m_game->session().value("name").toString() : n;
            emit toast(tr("Saved %1").arg(shown));
            emit saved(shown);
            return;
        }
        // The server says no to a name that is none, and to one that is taken. Which it is the name tells: one saved a moment ago is
        // not in the list here yet (#373).
        if (m.code == 403 && !sessionKey(n).isEmpty() && n.size() <= 60) {
            emit toast(tr("%1 exists: click again to replace it").arg(n));
            emit nameTaken(n);
        } else if (m.code == 403) {
            emit toast(tr("A name has 1 to 60 characters, with a letter or a digit"));
        } else {
            emit toast(tr("Save: %1").arg(reason(m)));
        }
    });
}

void OvcpViews::sessionLoad(const QString &name, bool fresh) {
    // with music playing the server refuses: the operator clicked twice, so it stops at once first (in order)
    for (const QString &c : stopNowCommands(m_game->channels()))
        send(c, tr("Stop"));
    send("SESSION LOAD " + OvcpLine::quote(name) + (fresh ? " FRESH" : ""), tr("Load"), [this, name, fresh](const OvcpMessage &m) {
        if (m.ok())
            emit toast(QString(fresh ? tr("New game from %1") : tr("Loaded %1")).arg(name));
        else if (m.code == 403)
            emit toast(tr("Stop the music first: a session loads only while nothing plays"));
        else
            emit toast(tr("Load: %1").arg(reason(m)));
    });
}

void OvcpViews::setTeams(const QString &homeName, const QString &homeCode, const QString &awayName, const QString &awayCode) {
    send(teamsCommand(homeName, homeCode, awayName, awayCode), tr("Teams"), [this](const OvcpMessage &m) {
        if (!m.ok())
            emit toast(tr("Teams: %1").arg(reason(m)));
        else
            emit toast(tr("Teams set"));
    });
}

void OvcpViews::sessionDelete(const QString &name) {
    send("SESSION DELETE " + OvcpLine::quote(name), tr("Delete"), [this, name](const OvcpMessage &m) {
        emit toast(m.ok() ? tr("Deleted %1").arg(name) : tr("Delete: %1").arg(reason(m)));
    });
}

// ---------- Spotify ----------

void OvcpViews::spotifyLogin() {
    send("STREAMING SPOTIFY LOGIN", "Spotify", [this](const OvcpMessage &m) {
        if (!m.ok()) {
            emit toast(m.code == 503 ? tr("The server has no Spotify app set up") : tr("Spotify: %1").arg(reason(m)));
            return;
        }
        const QJsonObject o = m.json();
        const QString url = o.value("url").toString(m.body.value(0).trimmed().remove('"'));
        if (!url.isEmpty())
            emit openLogin(url);
    });
}

void OvcpViews::spotifyCode(const QString &url) {
    send("STREAMING SPOTIFY CODE " + OvcpLine::quote(url.trimmed()), "Spotify", [this](const OvcpMessage &m) {
        if (m.code == 403)
            emit toast(tr("That is not the address of this login: log in again"));
        else if (!m.ok())
            emit toast(tr("Spotify: %1").arg(reason(m)));
    });
}

void OvcpViews::spotifyLogout() { send("STREAMING SPOTIFY LOGOUT", "Spotify"); }

// ---------- the score bar ----------

void OvcpViews::changeScore(const QString &side, int delta) {
    if (side != "home" && side != "away")
        return;
    const int n = std::max(0, m_game->score().value(side).toInt() + delta);
    send(QString("MATCH SET %1 %2").arg(side.toUpper()).arg(n), tr("Score"), [this](const OvcpMessage &m) {
        if (!m.ok())
            emit toast(tr("Score: %1").arg(reason(m)));
    });
}

static QVariantMap formatRow(const QJsonObject &o) {
    const GameFormat f = gameFormat(o);
    const auto min = [](int s) { return QString::number(s / 60); };
    const QString name = o.value("name").toString();
    return {{"name", name}, {"label", QString("%1 %2 × %3").arg(name).arg(f.periods).arg(f.length / 60)}, {"says", formatSays(f)}, {"own", !o.value("built_in").toBool()},
            {"periods", f.periods}, {"minutes", min(f.length)}, {"breakMinutes", min(f.intermission)}, {"overMinutes", f.overtime > 0 ? min(f.overtime) : QString()},
            {"overtime", o.value("overtime").toString()}, {"shootout", f.shootout}};
}

QVariantList OvcpViews::formats() const {
    QVariantList all;
    for (const QJsonValue &v : m_game->match().value("formats").toArray())
        all << formatRow(v.toObject());
    return all;
}

QVariantMap OvcpViews::format() const {
    const QJsonObject o = m_game->match().value("format").toObject();
    if (o.isEmpty())
        return {};
    QVariantMap row = formatRow(o);
    // one that is taken from the list is still what this game is played as; it is no longer there to change
    const QVariantList all = formats();
    row["own"] = std::any_of(all.begin(), all.end(), [&](const QVariant &v) { return v.toMap().value("name") == row["name"] && v.toMap().value("own").toBool(); });
    return row;
}

void OvcpViews::useFormat(const QString &name) {
    send("MATCH FORMAT USE " + OvcpLine::quote(name), tr("Game format"), [this](const OvcpMessage &m) {
        if (!m.ok())
            emit toast(tr("Game format: %1").arg(reason(m)));
    });
}

void OvcpViews::saveFormat(const QString &name, int periods, int minutes, int breakMinutes, int over, bool shootout) {
    const QString o = over < 0 ? QString("OPEN") : over == 0 ? QString("NONE") : QString("%1:00").arg(over);
    send(QString("MATCH FORMAT SAVE %1 PERIODS %2 LENGTH %3:00 INTERMISSION %4:00 OVERTIME %5 SHOOTOUT %6")
             .arg(OvcpLine::quote(name)).arg(periods).arg(minutes).arg(breakMinutes).arg(o, shootout ? "ON" : "OFF"),
         tr("Game format"), [this](const OvcpMessage &m) {
             if (!m.ok())
                 emit toast(m.code == 403 ? tr("Game format: that name is one of the server's own, or a time is out of range") : tr("Game format: %1").arg(reason(m)));
         });
}

void OvcpViews::removeFormat(const QString &name) {
    send("MATCH FORMAT REMOVE " + OvcpLine::quote(name), tr("Game format"), [this](const OvcpMessage &m) {
        if (!m.ok())
            emit toast(tr("Game format: %1").arg(reason(m)));
    });
}

QString OvcpViews::nextPeriod() const {
    const GameFormat f = gameFormat(m_game->match().value("format").toObject());
    const int next = OvcpRules::nextPeriod(m_game->match().value("period"), f);
    return !next ? QString() : next > f.periods ? tr("Overtime") : m_game->sport() == "handball" ? tr("Next half") : m_game->sport() == "basketball" ? tr("Next quarter") : tr("Next period");
}

void OvcpViews::periodNext() {
    const int next = OvcpRules::nextPeriod(m_game->match().value("period"), gameFormat(m_game->match().value("format").toObject()));
    if (!next)
        return;
    send(QString("MATCH SET PERIOD %1").arg(next), tr("Period"), [this](const OvcpMessage &m) {
        if (!m.ok())
            emit toast(tr("Period: %1").arg(reason(m)));
    });
}
