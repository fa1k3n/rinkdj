#include "ovcpgame.h"
#include "ovcpclient.h"
#include "ovcpline.h"
#include "ovcprules.h"

#include <QDateTime>
#include <QJsonArray>
#include <QJsonDocument>
#include <QPointer>
#include <algorithm>
#include <tuple>

using namespace OvcpRules;

static qint64 nowMs() { return QDateTime::currentMSecsSinceEpoch(); }
/// How long the server remembers a reply to a REQ id (60 s): a resend within it keeps the id, so it runs once.
static constexpr qint64 RememberMs = 55000;
static constexpr int LateMs = 3000;

static QString teamCode(const QJsonValue &t) {
    if (t.isObject())
        return t.toObject().value("code").toString(t.toObject().value("name").toString());
    return t.toString();
}
static QString teamName(const QJsonValue &t) {
    if (t.isObject())
        return t.toObject().value("name").toString(t.toObject().value("code").toString());
    return t.toString();
}
static QPair<int, int> scoreOf(const QJsonObject &m) {
    const QJsonValue s = m.value("score");
    if (s.isArray())
        return {s.toArray().at(0).toInt(), s.toArray().at(1).toInt()};
    if (s.isObject())
        return {s.toObject().value("home").toInt(), s.toObject().value("away").toInt()};
    return {0, 0};
}
static int assists(const QJsonObject &e) { return e.value("details").toObject().value("assists").toArray().size(); }
static QString hhmm(qint64 ms) { return QDateTime::fromMSecsSinceEpoch(ms).toString("HH:mm"); }

OvcpGame::OvcpGame(OvcpClient *client, QObject *parent)
    : QObject(parent), m_client(client), m_store(QSettings::IniFormat, QSettings::UserScope, "ovdj-desktop", "desktop"),
      m_pads("key", {"sid", "kind", "arg", "more", "col", "row", "across", "down", "addr", "name", "st", "label", "gone", "song", "title", "played", "icon", "color", "then", "thenIcon", "thenColor", "beat", "next", "how"}),
      m_buttons("key", {"sid", "kind", "arg", "more", "col", "row", "across", "down", "name", "icon", "color", "small", "below", "lit"}),
      m_events("key", {"eid", "clock", "type", "team", "who", "more", "tag", "change", "read", "next"}),
      m_lineup("key", {"kind", "label", "number", "name", "pos", "read", "next", "col"}) {
    m_duckPct = m_store.value("ingame/duck", 20).toInt();
    m_padText = m_store.value("ingame/padtext", "medium").toString();
    m_standbyMode = m_store.value("ingame/standby", "ask").toString() == "auto" ? "auto" : "ask";
    m_mode = m_store.value("ingame/sheet", "open").toString();
    if (!QStringList({"open", "collapsed", "max"}).contains(m_mode))
        m_mode = "open";
    m_sheetH = m_store.value("ingame/sheeth", 0).toInt();
    m_tab = m_store.value("ingame/tab", "events").toString();
    m_matchAt = nowMs();
    connect(client, &OvcpClient::connectedChanged, this, [this] {
        if (!m_client->connected() && m_up) {
            m_up = false;
            rebuild();
        }
    });
    connect(client, &OvcpClient::subscribed, this, &OvcpGame::onSubscribed);
    connect(client, &OvcpClient::event, this, &OvcpGame::onEvent);
    connect(client, &OvcpClient::clipsChanged, this, &OvcpGame::rebuild);
    connect(client, &OvcpClient::tracksChanged, this, &OvcpGame::rebuild); // a streaming track's name came
    m_refresh.setSingleShot(true);
    m_refresh.setInterval(40);
    connect(&m_refresh, &QTimer::timeout, this, [this] {
        m_client->request("INFO", [this](const OvcpMessage &m) {
            if (m.code != 201)
                return;
            applyState(QJsonObject{{"channels", m.json().value("channels")}, {"master", m.json().value("master")}, {"pfl", m.json().value("pfl")}, {"talking", m.json().value("talking")}});
            soon();
        });
    });
    m_soon.setSingleShot(true);
    m_soon.setTimerType(Qt::PreciseTimer);
    connect(&m_soon, &QTimer::timeout, this, [this] {
        const qint64 begun = m_clock.elapsed();
        rebuild();
        // how long this took, and how much later than asked it began (the drawing of the one before, a busy computer):
        // twice that is left for clicks and keys before the next
        m_rest = std::clamp((m_clock.elapsed() - begun + std::max(qint64(0), begun - m_soonAt)) * 2, qint64(20), qint64(400));
        m_free = m_clock.elapsed() + m_rest;
    });
    m_clock.start();
    m_earTimer.setSingleShot(true);
    m_earTimer.setInterval(50);
    connect(&m_earTimer, &QTimer::timeout, this, [this] {
        if (!m_earLeft.isEmpty()) {
            sendEar();
            m_earTimer.start();
        }
    });
    m_faderTimer.setSingleShot(true);
    m_faderTimer.setInterval(50);
    connect(&m_faderTimer, &QTimer::timeout, this, [this] {
        if (!m_faderLeft.isEmpty()) {
            sendFaders();
            m_faderTimer.start();
        }
    });
    m_ticker.setInterval(250);
    connect(&m_ticker, &QTimer::timeout, this, &OvcpGame::onTick);
    m_ticker.start();
    // The line-up has no event: read again every 30 s while a game is followed (the OVR connection on).
    m_rosterTimer.setInterval(30000);
    connect(&m_rosterTimer, &QTimer::timeout, this, [this] {
        if (m_up && m_ovr.value("on").toBool() && !m_ovr.value("game").toString().isEmpty())
            loadRoster();
    });
    m_rosterTimer.start();
    m_askTimer.setSingleShot(true);
    connect(&m_askTimer, &QTimer::timeout, this, [this] { scorer(m_askNumber); });
    rebuild();
}

// ---------- presses ----------

void OvcpGame::act(const QString &cmd, const QString &what, const QString &key, Then then) {
    sent << cmd;
    const qint64 t = nowMs();
    const bool again = m_nd.contains(key) && m_nd[key].cmd == cmd && t - m_nd[key].at < RememberMs;
    const Nd press{again ? m_nd[key].id : m_client->nextReq(), cmd, again ? m_nd[key].at : t};
    if (!key.isEmpty() && m_nd.remove(key))
        emit undeliveredChanged();
    auto *late = new QTimer(this);
    late->setSingleShot(true);
    QPointer<QTimer> lateRef(late);
    connect(late, &QTimer::timeout, this, [this, press, key, what, late] {
        late->deleteLater();
        if (!key.isEmpty()) {
            m_nd.insert(key, press);
            emit undeliveredChanged();
        } else {
            emit toast(tr("%1: not delivered").arg(what));
        }
        if (resendsItself(press.cmd) && std::none_of(m_resend.begin(), m_resend.end(), [&](const Nd &r) { return r.id == press.id; }))
            m_resend << press;
    });
    late->start(LateMs);
    const QString id = m_client->request("REQ " + press.id + " " + cmd, [this, press, key, what, lateRef, then](const OvcpMessage &m) {
        if (lateRef) {
            lateRef->stop();
            lateRef->deleteLater();
        }
        m_resend.erase(std::remove_if(m_resend.begin(), m_resend.end(), [&](const Nd &r) { return r.id == press.id; }), m_resend.end());
        if (!key.isEmpty() && m_nd.value(key).id == press.id) {
            m_nd.remove(key);
            emit undeliveredChanged();
        }
        if (m.code == 503)
            emit toast(tr("This screen may not do that (pair it with the server)"));
        else if (!m.ok()) {
            const QStringList at = press.cmd.section(' ', 1, 1).split('-');
            const QJsonObject cue = m_channels.value(at.value(0)).toObject()["layers"].toObject()[at.value(1)].toObject()["background"].toObject();
            if (m.code == 404 && cue.value("unmatched").toBool()) // a venue's song (#178)
                emit toast(tr("%1: that song is at the venue. Pick it on Spotify in Media to hear it here").arg(what));
            else
                emit toast(m.code == 404 && press.cmd.startsWith("PLAY") ? (cue.value("missing").toBool() ? tr("%1: its song is not in the music folder") : tr("%1: nothing cued")).arg(what) : QString("%1: %2").arg(what, refusalReason(m.head).isEmpty() ? m.head : refusalReason(m.head)));
            if (!key.isEmpty())
                emit refused(key);
        }
        if (then)
            then(m);
    });
    if (id.isEmpty()) // not connected: not delivered at once
        late->setInterval(0), late->start();
}

void OvcpGame::tapPad(const QString &addr) {
    if (lane(addr).isEmpty())
        return;
    // the shortcut of this lane, with all it does
    for (const Shortcuts::Shortcut &s : shortcutList())
        if (s.lane() == addr)
            return press(s.id);
    tapLane(addr, "pad:" + addr);
}

void OvcpGame::tapLane(const QString &addr, const QString &key) {
    if (listening())
        return hearPad(addr);
    if (askScorer(addr))
        return;
    // by the lane, not by what the pad shows: one that only fades out yet starts its next song (#266)
    act(padCommand(laneView(lane(addr)).st, addr), lane(addr).value("name").toString(tr("Shortcut")), key);
}

static const Shortcuts::Shortcut *shortcut(const Shortcuts::List &l, const QString &id) {
    const auto it = std::find_if(l.begin(), l.end(), [&](const Shortcuts::Shortcut &s) { return s.id == id; });
    return it == l.end() ? nullptr : &*it;
}

void OvcpGame::press(const QString &id) {
    const Shortcuts::List all = shortcutList();
    const Shortcuts::Shortcut *s = shortcut(all, id);
    if (!s)
        return;
    const QString first = s->lane();
    if (!first.isEmpty() && listening())
        return hearPad(first); // the arena hears nothing of it, whatever else it does
    // the lane it shows plays: this press is a stop; or who scored is asked, and this is the answer
    const bool stops = !first.isEmpty() && laneView(lane(first)).st == "playing";
    const bool answers = !first.isEmpty() && m_asking.value("addr").toString() == first;
    for (const Shortcuts::Action &a : s->actions) {
        const QString key = "pad:" + id + (a.kind == "play" && a.arg == first ? QString() : "#" + a.kind + a.arg);
        if (a.kind == "play") {
            if (a.arg == first)
                tapLane(a.arg, key);
            else if (const QString st = laneView(lane(a.arg)).st; !answers && stops == (st == "playing"))
                act(padCommand(st, a.arg), lane(a.arg).value("name").toString(tr("Shortcut")), key);
        } else if (stops || answers) {
            continue;
        } else if (a.kind == "run") {
            act("AUTOMATION RUN " + a.arg, s->name.isEmpty() ? tr("Automation") : s->name, key);
        } else if (a.kind == "announce") {
            if (m_held != id && !talkReady() && a.arg != "hold")
                announcePress();
        } else if (a.kind == "arm") {
            arm(a.arg, key);
        } else if (a.kind == "stop") {
            stopMusic();
        } else if (a.kind == "stopnow") {
            stopNow();
        }
    }
    m_held.clear();
}

bool OvcpGame::hold(const QString &id, bool down) {
    if (!down) {
        if (m_held != id)
            return false;
        // the press that comes with letting go is for the rest of what it does: `press` clears it
        if (!talk(false))
            duckHeld(false);
        return true;
    }
    const Shortcuts::List all = shortcutList();
    const Shortcuts::Shortcut *s = shortcut(all, id);
    if (!s)
        return false;
    for (const Shortcuts::Action &a : s->actions) {
        if (a.kind != "announce" || (!talkReady() && a.arg != "hold"))
            continue;
        if (!talk(true))
            duckHeld(true);
        m_held = id;
        return true;
    }
    return false;
}

void OvcpGame::setShortcuts(const Shortcuts::List &list) {
    if (list == m_shortcuts)
        return;
    m_shortcuts = list;
    rebuild();
}

QStringList OvcpGame::shownLanes() const {
    QStringList out;
    for (const LaneAt &l : shortcuts())
        if (!m_hiddenPads.contains(l.addr))
            out << l.addr;
    return out;
}

bool OvcpGame::hasShortcut(const QString &addr) const {
    for (const Shortcuts::Shortcut &s : shortcutList())
        for (const Shortcuts::Action &a : s.actions)
            if (a.kind == "play" && a.arg == addr)
                return true;
    return false;
}

Shortcuts::List OvcpGame::shortcutList() const { return m_shortcuts.isEmpty() ? Shortcuts::standard(shownLanes()) : m_shortcuts; }

Shortcuts::List OvcpGame::padShortcuts() const {
    Shortcuts::List out;
    for (int i = 0; i < m_pads.count(); ++i) {
        const QString id = m_pads.get(i).value("sid").toString();
        for (const Shortcuts::Shortcut &s : shortcutList())
            if (s.id == id)
                out << s;
    }
    return out;
}

bool OvcpGame::announces(const QString &id) const {
    const Shortcuts::List all = shortcutList();
    return std::any_of(all.begin(), all.end(), [&](const auto &s) { return s.id == id && s.does("announce"); });
}

// ---------- who scored? (#402) ----------

static constexpr int AskMs = 1000, AnswerMs = 3000;

bool OvcpGame::askScorer(const QString &addr) {
    const bool again = m_asking.value("addr").toString() == addr;
    if (again) {
        scorer(-1);
        return true;
    }
    dropAsking(); // another shortcut is what is wanted
    const LaneView is = laneView(lane(addr));
    // OVR tells of goals only while it gives the match data, and answers
    const Feed feed = feedOf(m_match, m_ovr, "matchdata");
    if ((is.st != "cued" && is.st != "empty") || (feed.ovr() && feed.state != "stale" && feed.state != "waiting"))
        return false;
    QVariantList players;
    for (const QJsonValue &v : m_client->state().value("automation").toArray()) {
        const QJsonObject i = v.toObject(), p = i.value("params").toObject();
        if (i.value("script").toString() != "goal-song" || !i.value("on").toBool())
            continue;
        for (const QString side : {"home", "away"}) {
            if (p.value(side).toString() != addr)
                continue;
            for (const QJsonValue &one : p.value(side + "_players").toArray()) {
                const int n = one.toObject().value("number").toInt();
                const QString clip = one.toObject().value("clip").toString();
                players << QVariantMap{{"number", n}, {"clip", clip}, {"name", playerName(side, n)}, {"title", titleOf(clip)}};
            }
        }
        if (!players.isEmpty())
            break;
    }
    if (players.isEmpty())
        return false;
    std::sort(players.begin(), players.end(), [](const QVariant &a, const QVariant &b) { return a.toMap().value("number").toInt() < b.toMap().value("number").toInt(); });
    const auto [icon, color] = lookOf(lane(addr));
    m_asking = {{"addr", addr}, {"name", lane(addr).value("name").toString()}, {"color", color}, {"icon", icon}, {"wait", AskMs}, {"players", players}};
    m_askNumber = -1;
    m_askTimer.start(AskMs);
    emit askingChanged();
    return true;
}

void OvcpGame::holdAsking(int number) {
    if (m_asking.isEmpty())
        return;
    m_askNumber = number;
    m_askTimer.start(AnswerMs);
    m_asking["wait"] = AnswerMs;
    emit askingChanged();
}

void OvcpGame::dropAsking() {
    m_askTimer.stop();
    if (m_asking.isEmpty())
        return;
    m_asking.clear();
    emit askingChanged();
}

void OvcpGame::scorer(int number) {
    const QVariantMap was = m_asking;
    dropAsking();
    const QString addr = was.value("addr").toString();
    // it was started meanwhile, by OVR or from another screen
    if (addr.isEmpty() || laneView(lane(addr)).st == "playing")
        return;
    const QString name = was.value("name").toString(), team = "PLAY " + addr, key = "pad:" + addr;
    for (const QVariant &v : was.value("players").toList())
        if (const QVariantMap p = v.toMap(); p.value("number").toInt() == number)
            // a song that is gone is refused: then it is the team's
            return act(team + " " + OvcpLine::quote(p.value("clip").toString()) + " ONCE", name, key, [this, team, name, key](const OvcpMessage &m) {
                if (m.code == 404 || m.code == 403)
                    act(team, name, key);
            });
    act(team, name, key);
}

QString OvcpGame::playerName(const QString &side, int number) const {
    for (const QJsonValue &v : m_roster.value(side).toObject().value("players").toArray())
        if (const QJsonObject p = v.toObject(); p.value("number").toInt() == number)
            return (p.value("first").toString() + " " + p.value("last").toString()).trimmed();
    return {};
}

void OvcpGame::tapSlot(int n) {
    if (n >= 0 && n < m_pads.count())
        press(m_pads.get(n).value("sid").toString());
}

/// The marks of a button that acts on every channel or lane: one per command.
static QString markOf(const QString &key, const QString &cmd) { return key + "#" + cmd.section(' ', 1, 1); }

void OvcpGame::announcePress() {
    for (const QString &c : announceCommands(m_channels, m_duckPct))
        act(c, tr("Announce"), markOf("ann", c));
}

void OvcpGame::duckHeld(bool down) {
    for (const QString &c : duckCommands(m_channels, m_duckPct, down))
        act(c, tr("Announce"), markOf("ann", c));
}

void OvcpGame::talkChanged() {
    rebuild();
}

bool OvcpGame::talk(bool down) {
    if (!m_talker || (down && !m_talker->ready()) || down == m_holdsTalk)
        return false;
    m_holdsTalk = down;
    m_talker->hold(down);
    rebuild();
    return true;
}

void OvcpGame::stopMusic() {
    dropAsking();
    emit stopPressed();
    QStringList cmds = stopCommands(m_channels);
    // A press again sends the undelivered ones too (same REQ id), even for lanes that stopped since.
    for (auto it = m_nd.begin(); it != m_nd.end(); ++it)
        if (it.key().startsWith("stop#"))
            cmds.prepend(it->cmd);
    for (const QString &c : stopOrder(cmds))
        act(c, tr("Stop music"), markOf("stop", c));
}

void OvcpGame::arm(const QString &how, const QString &key) { act(armCommand(how, m_transition), tr("Transition"), key); }

bool OvcpGame::armed(const QString &how) const {
    const QString kind = m_transition.value("kind").toString("cut");
    if (how.section(' ', 0, 0) != kind || kind == "cut")
        return how == kind;
    const QString is = kind + " " + QString::number(m_transition.value(kind == "beat" ? "beats" : "length").toInt());
    if (how == is)
        return true;
    const Shortcuts::List all = shortcutList();
    return std::none_of(all.begin(), all.end(), [&](const auto &s) { return s.actions.contains(Shortcuts::Action{"arm", is}); });
}

bool OvcpGame::canHandOver(const QString &addr) const {
    return padOf(addr).value("st").toString() == "playing" && handOverOf(addr, m_channels).can;
}

void OvcpGame::handOverFrom(const QString &addr) {
    if (canHandOver(addr))
        return act("PLAY " + addr + " THEN", tr("Hand over"), "handover");
    const QString says = handOverOf(addr, m_channels).says;
    emit toast(says.isEmpty() ? tr("Hand over: nothing plays there, or no hand-over is set") : tr("Hand over: %1").arg(says));
}

void OvcpGame::stopNow() {
    dropAsking();
    QStringList cmds = stopNowCommands(m_channels);
    for (auto it = m_nd.begin(); it != m_nd.end(); ++it)
        if (it.key().startsWith("stopnow#"))
            cmds.prepend(it->cmd);
    for (const QString &c : stopOrder(cmds))
        act(c, tr("Stop now"), markOf("stopnow", c));
}

void OvcpGame::pauseResume() {
    const QString c = m_now.value("cmd").toString();
    if (!c.isEmpty())
        act(c, c.startsWith("PAUSE") ? tr("Pause") : tr("Resume"), "pause");
}

void OvcpGame::space() {
    const QString top = m_now.value("cmd").toString().section(' ', 1, 1);
    if (listening()) { // it never touches the arena's music then
        if (!headphones().value("clip").toString().isEmpty())
            return stopHearing();
        const QString addr = !top.isEmpty() ? top : m_spaceLane;
        return addr.isEmpty() ? void() : hearPad(addr);
    }
    if (!top.isEmpty() && padOf(top).isEmpty())
        return pauseResume(); // not a shortcut (a sound effect): it pauses
    const QString addr = !top.isEmpty() ? top : m_spaceLane;
    if (addr.isEmpty() || padOf(addr).isEmpty())
        return;
    // a stop that goes to the next song leaves nothing playing: the next Space is for the same lane
    m_spaceLane = addr;
    tapPad(addr);
}

// ---------- the headphones ----------

QVariantMap OvcpGame::headphones() const {
    if (ear().isEmpty())
        return {};
    const QString clip = lane(ear()).value("foreground").toObject().value("clip").toString();
    const QJsonObject out = m_headphones.value("output").toObject();
    const QString state = out.value("state").toString();
    const bool heard = state == "ok" || !m_client->soundPort();
    return {{"lane", ear()},
            {"lanes", m_headphones.value("lanes").toVariant().toStringList()},
            {"buses", m_headphones.value("channels").toArray().toVariantList()},
            {"takesBuses", m_headphones.contains("channels")},
            {"clip", clip},
            {"level", m_earSet.value("MASTERVOLUME", m_headphones.value("mastervolume").toDouble(1))},
            {"blend", m_earSet.value("BLEND", m_headphones.value("blend").toDouble(0))},
            {"from", !clip.isEmpty() && m_heardSongs.contains(clip) ? m_heardFrom : QString()},
            {"heard", heard},
            {"ok", state.isEmpty() || state == "ok" || state == "off"},
            {"error", out.value("error").toString()}};
}

QString OvcpGame::deskOutput() const {
    const auto desks = [](const QJsonObject &bus) {
        const QJsonArray outs = bus.value("outputs").toArray();
        return std::any_of(outs.begin(), outs.end(), [](const QJsonValue &o) { return o.toObject().value("network").toBool(); });
    };
    if (desks(m_headphones))
        return ear();
    for (auto c = m_channels.begin(); c != m_channels.end(); ++c)
        if (desks(c->toObject()))
            return c.key();
    return {};
}

void OvcpGame::hearAll(const QStringList &cmds, const QString &from) {
    if (cmds.isEmpty())
        return;
    if (!headphones().value("heard").toBool()) {
        emit toast(tr("Nobody would hear it: turn on the headphones on this computer in Setup › Sound"));
        return;
    }
    m_heardFrom = from;
    m_heardSongs.clear();
    auto told = std::make_shared<bool>(false); // one word for the whole of it
    for (const QString &c : cmds) {
        const QStringList w = OvcpLine::split(c);
        const QString clip = w.size() > 2 ? w[2] : QString();
        if (!clip.isEmpty())
            m_heardSongs << clip;
        sent << c;
        const QString id = m_client->request(c, [this, told, clip](const OvcpMessage &m) {
            if (m.ok() || std::exchange(*told, true))
                return;
            const QString why = refusalReason(m.head);
            emit toast(m.code == 503                                       ? tr("This screen may not do that (pair it with the server)")
                       : m.code == 403 && clip.startsWith("spotify:")      ? tr("Headphones: Spotify is busy in the arena, and plays one song at a time")
                       : m.code == 404                                     ? tr("Headphones: that song is not in the music folder")
                                                                           : tr("Headphones: %1").arg(why.isEmpty() ? m.head : why));
        });
        if (id.isEmpty() && !std::exchange(*told, true))
            emit toast(tr("Headphones: not connected to the server"));
    }
}

QVariantMap OvcpGame::mixer() const {
    QVariantList strips;
    const double master = m_faderSet.value(0, m_master);
    bool muted = master == 0;
    for (const Group &g : groups(m_channels)) {
        const QJsonObject ch = m_channels.value(QString::number(g.ch)).toObject();
        const bool off = ch.value("muted").toBool();
        muted |= off; // of one that is not on the page too
        if (!showsBus(g.ch))
            continue;
        const QJsonObject layers = ch.value("layers").toObject();
        const bool blind = std::any_of(layers.begin(), layers.end(), [](const QJsonValue &l) {
            const QJsonObject f = l.toObject().value("foreground").toObject();
            return f.value("clip").toString().startsWith("spotify:") && !f.value("paused").toBool();
        });
        strips << QVariantMap{{"ch", g.ch}, {"name", g.name}, {"level", m_faderSet.value(g.ch, ch.value("mastervolume").toDouble(1))},
                              {"muted", off}, {"mutes", ch.contains("muted")}, {"unmeasured", blind}};
    }
    return {{"strips", strips}, {"master", std::max(0.0, master)}, {"masters", m_master >= 0}, {"muted", muted}};
}

void OvcpGame::setFader(int ch, double x) {
    m_faderSet[ch] = qRound(std::clamp(x, 0.0, 1.0) * 100) / 100.0;
    m_faderLeft << ch;
    if (!m_faderTimer.isActive()) {
        sendFaders();
        m_faderTimer.start();
    }
    emit changed();
}

void OvcpGame::sendFaders() {
    for (const int ch : std::exchange(m_faderLeft, {})) {
        const double to = m_faderSet.value(ch);
        const QString c = (ch ? QString("MIXER %1 MASTERVOLUME ").arg(ch) : QString("MIXER MASTER VOLUME ")) + QString::number(to, 'f', 2);
        sent << c;
        ++m_faderAsked;
        const QString id = m_client->request(c, [this, ch, to](const OvcpMessage &m) {
            if (!m.ok())
                emit toast(m.code == 503 ? tr("This screen may not do that (pair it with the server)") : tr("Mixer: %1").arg(m.head));
            else if (ch)
                setChannel(QString::number(ch), "mastervolume", to);
            else
                m_master = to;
            if (--m_faderAsked == 0 && m_faderLeft.isEmpty()) {
                m_faderSet.clear(); // the server's own values from here
                emit changed();
            }
        });
        if (id.isEmpty())
            --m_faderAsked;
    }
}

void OvcpGame::setMute(int ch, bool on) {
    const QString c = QString("MIXER %1 MUTE %2").arg(ch).arg(on ? "ON" : "OFF");
    sent << c;
    m_client->request(c, [this](const OvcpMessage &m) {
        if (!m.ok())
            emit toast(m.code == 503 ? tr("This screen may not do that (pair it with the server)") : tr("Mixer: %1").arg(m.head));
    });
}

void OvcpGame::setChannel(const QString &c, const QString &key, const QJsonValue &v) {
    if (!m_channels.contains(c))
        return;
    QJsonObject ch = m_channels.value(c).toObject();
    ch[key] = v;
    m_channels[c] = ch;
}

void OvcpGame::setEar(const QString &prop, double x) {
    if (ear().isEmpty())
        return;
    m_earSet[prop] = qRound(std::clamp(x, 0.0, 1.0) * 100) / 100.0;
    m_earLeft << prop;
    if (!m_earTimer.isActive()) {
        sendEar();
        m_earTimer.start();
    }
    emit changed();
}

void OvcpGame::sendEar() {
    for (const QString &prop : std::exchange(m_earLeft, {})) {
        const QString c = QString("MIXER %1 %2 %3").arg(ear(), prop, QString::number(m_earSet.value(prop), 'f', 2));
        sent << c;
        ++m_earAsked;
        const QString id = m_client->request(c, [this](const OvcpMessage &m) {
            if (!m.ok())
                emit toast(m.code == 503 ? tr("This screen may not do that (pair it with the server)") : tr("Headphones: %1").arg(m.head));
            if (--m_earAsked == 0 && m_earLeft.isEmpty())
                refresh(); // the server's own values from here
        });
        if (id.isEmpty())
            --m_earAsked;
    }
}

void OvcpGame::hear(const QString &addr, int place, qint64 ms) { hearAll(hearCommands(ear(), lane(addr), place, ms), addr); }

void OvcpGame::hearSong(const QString &clip, qint64 ms) {
    if (!ear().isEmpty() && !clip.isEmpty())
        hearAll({QString("PLAY %1 %2 SEEK %3").arg(ear(), OvcpLine::quote(clip)).arg(std::max<qint64>(0, ms))}, {});
}

void OvcpGame::hearPad(const QString &addr) {
    if (ear().isEmpty())
        return;
    if (headphones().value("from") == addr)
        return stopHearing();
    const QJsonObject l = lane(addr);
    const QList<LaneSong> songs = laneSongs(l);
    const QList<LaneMix> mixes = laneMixes(songs);
    for (const char *st : {"n", "p"}) // what is next; with nothing after it, what plays
        for (const LaneMix &m : mixes)
            if (m.st == st)
                return hear(addr, songs[m.first].place, -1);
    emit toast(tr("%1: nothing to listen to").arg(l.value("name").toString()));
}

void OvcpGame::hearJoin(const QString &addr, int place) {
    hearAll(hearJoinCommands(ear(), lane(addr), place, [this](const QString &c) { return m_client->clipLength(c); }), addr);
}

bool OvcpGame::canHearJoin(const QString &addr, int place) const {
    return !hearJoinCommands(ear(), lane(addr), place, [this](const QString &c) { return m_client->clipLength(c); }).isEmpty();
}

bool OvcpGame::hearPiece(const QString &clip, qint64 ms, qint64 length, const QString &lane, std::function<void(const OvcpMessage &)> done) {
    if (!m_up || clip.isEmpty() || !headphones().value("heard").toBool())
        return false;
    QString c = QString("PLAY %1 %2 SEEK %3 LENGTH %4").arg(ear(), OvcpLine::quote(clip)).arg(std::max<qint64>(0, ms)).arg(std::max<qint64>(1, length));
    if (!lane.isEmpty() && lane != ear())
        c += " LANE " + lane;
    // no lane is listened to by it: its line is where the wheel has it
    m_heardFrom.clear();
    m_heardSongs = {clip};
    sent << c;
    return !m_client->request(c, std::move(done)).isEmpty();
}

void OvcpGame::stopPiece() {
    if (ear().isEmpty())
        return;
    sent << "STOP " + ear();
    m_client->request(sent.last());
}

void OvcpGame::stopHearing() {
    if (!ear().isEmpty())
        hearAll({"CLEAR " + ear()}, {}); // with what would have followed
}

void OvcpGame::setListening(bool on) {
    if (on && ear().isEmpty())
        return;
    if (on && !headphones().value("heard").toBool()) {
        emit toast(tr("Nobody hears the headphones: see Setup › Sound"));
        return;
    }
    m_listen = on;
    emit changed();
}

bool OvcpGame::holdListening(bool down) {
    m_listenHeld = down && !ear().isEmpty();
    emit changed();
    return m_listenHeld;
}

void OvcpGame::setPfl(const QString &addr, bool on) {
    if (!ear().isEmpty())
        act(QString("MIXER %1 PFL %2").arg(addr, on ? "ON" : "OFF"), "PFL", {});
}

void OvcpGame::setBusPfl(int ch, bool on) { setPfl(QString::number(ch), on); }

bool OvcpGame::rowRead(const QString &key) const {
    if (key.startsWith("e:"))
        return m_eventById.value(key.mid(2)).value("read").toBool();
    return m_luRead.contains(key);
}

void OvcpGame::clickRow(const QString &key) {
    if (rowRead(key))
        return;
    if (key.startsWith("e:"))
        act("MATCH READ " + OvcpLine::quote(key.mid(2)), tr("Mark read"), {});
    else if (!key.startsWith("g:"))
        luMark(key, true);
}

void OvcpGame::undoRow(const QString &key) {
    if (!rowRead(key))
        return;
    if (key.startsWith("e:"))
        act("MATCH UNREAD " + OvcpLine::quote(key.mid(2)), tr("Undo"), {});
    else
        luMark(key, false);
}

void OvcpGame::selectTab(const QString &tab) {
    m_tab = tab;
    if (m_mode == "collapsed")
        m_mode = "open";
    if (tab == "events")
        m_badge = 0;
    saveSheet();
    rebuild();
}

void OvcpGame::setSheetMode(const QString &mode) {
    if (!QStringList({"open", "collapsed", "max"}).contains(mode))
        return;
    if (mode == "open")
        m_sheetH = 0; // the default size
    m_mode = mode;
    saveSheet();
    rebuild();
}

void OvcpGame::setSheetHeight(int h) {
    m_sheetH = h;
    saveSheet();
    rebuild();
}

int OvcpGame::sheetHeight(int stageH, int windowH) const {
    const int max = std::max(170, stageH - 230);
    return std::max(170, std::min(max, m_sheetH ? m_sheetH : sheetDefaultHeight(windowH)));
}

void OvcpGame::saveSheet() {
    m_store.setValue("ingame/sheet", m_mode);
    m_store.setValue("ingame/sheeth", m_sheetH);
    m_store.setValue("ingame/tab", m_tab);
}

// The channel the songs play on: the first group (#264).
QString OvcpGame::musicChannel() const { const QList<Group> all = groups(m_channels); return all.isEmpty() ? QString() : QString::number(all.first().ch); }

bool OvcpGame::loudnessOn() const {
    return m_channels.value(musicChannel()).toObject().value("loudness").isDouble();
}

int OvcpGame::loudness() const {
    const QJsonValue v = m_channels.value(musicChannel()).toObject().value("loudness");
    // Off: the one chosen last. At -18 nearly every song can be made as loud as the others without distorting.
    return v.isDouble() ? qRound(v.toDouble()) : m_store.value("setup/loudness", -18).toInt();
}

void OvcpGame::setLoudnessOn(bool on) {
    const QString c = musicChannel();
    if (!c.isEmpty() && on != loudnessOn())
        act(on ? QString("MIXER %1 LOUDNESS %2").arg(c).arg(loudness()) : QString("MIXER %1 LOUDNESS OFF").arg(c), tr("Equally loud songs"), "");
}

void OvcpGame::setLoudness(int lufs) {
    lufs = qBound(-30, lufs, -8);
    if (lufs == loudness())
        return;
    m_store.setValue("setup/loudness", lufs);
    if (loudnessOn()) {
        const QString c = musicChannel();
        QJsonObject ch = m_channels.value(c).toObject();
        ch["loudness"] = lufs;
        m_channels[c] = ch;
        act(QString("MIXER %1 LOUDNESS %2").arg(c).arg(lufs), tr("Equally loud songs"), "");
    }
    emit changed();
}

void OvcpGame::setDuck(int pct) {
    pct = qBound(0, pct, 60);
    if (pct == m_duckPct)
        return;
    m_duckPct = pct;
    m_store.setValue("ingame/duck", pct);
    emit duckChanged();
    rebuild();
}

void OvcpGame::setPadText(const QString &size) {
    const QString s = QStringList({"small", "medium", "large"}).contains(size) ? size : "medium";
    if (s == m_padText)
        return;
    m_padText = s;
    m_store.setValue("ingame/padtext", s);
    emit padTextChanged();
}

void OvcpGame::setStandbyMode(const QString &mode) {
    const QString m = mode == "auto" ? "auto" : "ask";
    if (m == m_standbyMode)
        return;
    m_standbyMode = m;
    m_store.setValue("ingame/standby", m);
    emit standbyModeChanged();
    rebuild();
}

// The commands one after the other (the standby is unmuted before the lost output is muted); stops at a refusal.
void OvcpGame::sendAll(const QStringList &cmds, const QString &what, const QString &key, std::function<void()> done) {
    if (cmds.isEmpty()) {
        if (done)
            done();
        return;
    }
    const QStringList rest = cmds.mid(1);
    act(cmds.first(), what, key, [this, rest, what, key, done](const OvcpMessage &m) {
        if (m.ok())
            sendAll(rest, what, key, done);
    });
}

void OvcpGame::standbyPress(const QString &which) {
    const StandbyPlan p = standbyPlan(m_channels);
    if (which == "back" && p.standby.back)
        sendAll(p.standby.cmds, tr("Switch back to %1").arg(p.standby.main), "standby-back");
    else if (which == "switch" && !p.lost.cmds.isEmpty())
        sendAll(p.lost.cmds, tr("Switch to standby"), "standby");
}

void OvcpGame::toggleScoreEditor() {
    if (!m_edit.isEmpty())
        m_edit.clear();
    else {
        const auto [h, a] = scoreOf(m_match);
        m_edit = {{"home", h}, {"away", a}};
    }
    rebuild();
}

void OvcpGame::closeScoreEditor() {
    m_edit.clear();
    rebuild();
}

void OvcpGame::scoreByHand() {
    act("MATCH GAMETIME OFF", tr("Score by hand"), "gametime:off");
}

void OvcpGame::runClock(bool on) { act(QString("MATCH SET RUN ") + (on ? "ON" : "OFF"), tr("The clock"), "clock"); }

void OvcpGame::editScore(const QString &side, int delta) {
    if (m_edit.isEmpty() || (side != "home" && side != "away"))
        return;
    const int n = std::max(0, m_edit.value(side).toInt() + delta);
    if (n == m_edit.value(side).toInt())
        return;
    m_edit[side] = n;
    rebuild();
    ++m_editing;
    act(QString("MATCH SET %1 %2").arg(side.toUpper()).arg(n), tr("Score"), QString("score:%1:%2").arg(side, delta > 0 ? "+" : "-"),
        [this](const OvcpMessage &m) {
            --m_editing;
            if (!m_edit.isEmpty() && !m_editing) {
                const auto [h, a] = scoreOf(m_match);
                m_edit = {{"home", h}, {"away", a}};
                rebuild();
            }
        });
}

// ---------- from the server ----------

void OvcpGame::onSubscribed(const QJsonObject &state) {
    m_duckOverride.clear();
    resetMatch();
    applyState(state);
    m_up = true;
    m_wasUp = true;
    loadLog();
    loadRoster();
    loadGames();
    rebuild();
    for (const Nd &r : std::exchange(m_resend, {}))
        if (nowMs() - r.at < RememberMs)
            m_client->request("REQ " + r.id + " " + r.cmd);
}

void OvcpGame::resetMatch() {
    m_match = {};
    m_matchAt = nowMs();
    m_ovr = {};
    m_eventOrder.clear();
    m_eventById.clear();
    m_seenAssists.clear();
    m_edit.clear();
}

QString OvcpGame::reading() const {
    if (m_reading.isEmpty())
        return {};
    const int of = m_reading.value("of").toInt();
    return of > 0 ? tr("Reading the music: %1 of %2").arg(m_reading.value("read").toInt()).arg(of) : tr("Reading the music …");
}

/// One warning, the same in every language.
static QString whichWarning(const QJsonObject &o, const char *text, const char *id, const char *values) {
    return o.contains(id) ? QString::fromUtf8(QJsonDocument(QJsonObject{{"id", o.value(id)}, {"values", o.value(values)}}).toJson(QJsonDocument::Compact)) : o.value(text).toString();
}

void OvcpGame::closeWarning() {
    m_warned = std::exchange(m_warningIs, {});
    m_warning.clear();
    emit changed();
}

void OvcpGame::applyState(const QJsonObject &st) {
    // from before this screen came; not one that was closed here
    if (const QString w = st.value("warning").toString(), is = whichWarning(st, "warning", "warning_id", "warning_values"); !w.isEmpty() && is != m_warned) {
        m_warning = w;
        m_warningIs = is;
    }
    if (st.contains("channels")) // the whole state: without it, all is read
        m_reading = st.value("reading").toObject();
    if (st.contains("loudness"))
        m_measured = st.value("loudness").toObject();
    if (st.contains("points"))
        m_points = st.value("points").toObject();
    if (st.contains("points")) // the whole state: without a sport, there is none
        m_sport = st.value("sport").toString();
    if (st.contains("transition"))
        m_transition = st.value("transition").toObject();
    if (st.contains("gains"))
        m_gains = st.value("gains").toObject();
    if (st.contains("sponsors"))
        m_sponsors = st.value("sponsors").toObject();
    if (st.contains("levels"))
        m_levels = st.value("levels").toObject();
    if (st.contains("channels")) {
        m_channels = st.value("channels").toObject();
        m_headphones = st.value("pfl").toObject();
        m_master = st.value("master").toObject().value("volume").toDouble(-1);
        if (m_faderAsked <= 0 && m_faderLeft.isEmpty())
            m_faderSet.clear();
        if (ear().isEmpty())
            m_listen = m_listenHeld = false;
        m_talking = st.value("talking").toObject().value("screen").toString();
        if (m_earAsked <= 0 && m_earLeft.isEmpty())
            m_earSet.clear();
        for (auto it = m_duckOverride.begin(); it != m_duckOverride.end(); ++it)
            if (m_channels.contains(it.key())) {
                QJsonObject ch = m_channels.value(it.key()).toObject();
                ch["duck"] = it.value();
                m_channels[it.key()] = ch;
            }
        const qint64 t = m_readAt = nowMs();
        m_pos.clear();
        QJsonObject all = m_channels;
        if (!ear().isEmpty())
            all[ear()] = QJsonObject{{"layers", QJsonObject{{"", m_headphones.value("player")}}}};
        for (auto c = all.constBegin(); c != all.constEnd(); ++c) {
            const QJsonObject layers = c->toObject().value("layers").toObject();
            for (auto l = layers.begin(); l != layers.end(); ++l) {
                const QJsonObject lane = l->toObject();
                const QJsonObject fg = lane.value("foreground").isObject() ? lane.value("foreground").toObject() : lane.value("suspended").toObject();
                const QString addr = c.key() == ear() ? ear() : c.key() + "-" + l.key();
                if (!fg.isEmpty())
                    m_pos.insert(addr, Pos{fg.value("position").toInteger(), std::max(t + fg.value("in").toInteger(), m_from.value(addr)), fg.value("length").toInteger(),
                                                             lane.value("foreground").isObject() && !fg.value("paused").toBool()});
            }
        }
    }
    if (st.contains("match"))
        applyMatch(st.value("match").toObject(), true);
    if (st.contains("session"))
        m_session = st.value("session").toObject();
}

void OvcpGame::applyMatch(const QJsonObject &m, bool full) {
    if (full)
        m_match = m;
    else
        for (auto it = m.begin(); it != m.end(); ++it)
            m_match[it.key()] = it.value();
    if (m.contains("clock"))
        m_matchAt = nowMs();
    const QJsonObject o = m.value("ovr").isObject() ? m.value("ovr").toObject() : m;
    for (const char *k : {"on", "game", "polling", "connected", "last_update"})
        if (o.contains(k))
            m_ovr[k] = o.value(k);
    if (!o.contains("connected") && m.value("ovr").isBool())
        m_ovr["connected"] = m.value("ovr");
    if (!o.contains("last_update") && m.contains("updated"))
        m_ovr["last_update"] = m.value("updated");
    if (m.value("events").isArray())
        setEvents(m.value("events").toArray());
    gameChanged();
}

void OvcpGame::setEvents(const QJsonArray &list) {
    m_eventOrder.clear();
    m_eventById.clear();
    for (const QJsonValue &v : list) {
        const QJsonObject e = v.toObject();
        if (e.value("removed").toBool())
            continue;
        const QString id = e.value("id").toString();
        if (!m_eventById.contains(id))
            m_eventOrder << id;
        m_eventById.insert(id, e);
        if (!m_seenAssists.contains(id))
            m_seenAssists.insert(id, assists(e));
    }
}

void OvcpGame::gameChanged() {
    const QString game = m_ovr.value("game").toString();
    if (game == m_lastGame)
        return;
    m_lastGame = game;
    m_roster = {};
    m_hasRoster = false;
    m_rosterAt = 0;
    m_badge = 0;
    if (m_up) {
        loadRoster();
        loadGames();
    }
}

void OvcpGame::loadLog() {
    m_client->request("MATCH LOG", [this](const OvcpMessage &m) {
        if (m.code != 200)
            return;
        QJsonArray list;
        for (const QString &l : m.body)
            if (const QJsonDocument d = QJsonDocument::fromJson(l.toUtf8()); d.isObject())
                list << d.object();
        setEvents(list);
        rebuild();
    });
}

void OvcpGame::loadRoster() {
    const QString game = m_ovr.value("game").toString();
    if (game.isEmpty()) {
        m_hasRoster = false;
        return;
    }
    m_client->request("MATCH ROSTER", [this, game](const OvcpMessage &m) {
        if (game != m_ovr.value("game").toString())
            return;
        m_hasRoster = m.code == 201;
        m_roster = m_hasRoster ? m.json() : QJsonObject();
        m_rosterAt = nowMs();
        rebuild();
    });
}

void OvcpGame::loadGames() {
    const QString game = m_ovr.value("game").toString();
    if (game.isEmpty() || m_gamesFor == game)
        return;
    m_gamesFor = game;
    m_client->request("MATCH GAMES", [this](const OvcpMessage &m) {
        if (m.code == 201) {
            m_games = QJsonDocument::fromJson(m.body.value(0).toUtf8()).array();
            rebuild();
        } else {
            m_gamesFor.clear();
        }
    });
}

// Not started again by the next event: in a stream of them it would never come.
void OvcpGame::refresh() {
    if (!m_refresh.isActive())
        m_refresh.start(int(std::max(qint64(40), m_rest)));
}

// What an event tells is shown soon, together with what the next ones tell, so that a stream of them never keeps a click
// waiting (#278): the first at once, those that follow after a rest.
void OvcpGame::soon() {
    if (m_soon.isActive())
        return;
    const qint64 wait = std::max(qint64(0), m_free - m_clock.elapsed());
    m_soonAt = m_clock.elapsed() + wait;
    m_soon.start(int(wait));
}

void OvcpGame::onEvent(const QString &name, const QJsonObject &b) {
    if (name == "TIME") {
        Pos &p = m_pos[b.value("layer").toString()];
        p.pos = b.value("position").toInteger();
        p.at = nowMs();
        p.running = true;
        return; // the tick draws it
    }
    if (name == "PLAY" || name == "RESUME") // the lanes are read again below
        m_from[b.value("layer").toString()] = nowMs() + b.value("in").toInteger();
    if (name == "END") {
        const QString addr = b.value("layer").toString();
        if (const int fade = b.value("fade").toInt(); fade > 0) {
            m_leaving[addr] = {b.value("clip").toString(), nowMs() + fade, fill(addr)};
            QTimer::singleShot(fade + 20, Qt::PreciseTimer, this, &OvcpGame::rebuild); // the usual one may come 5 % early, and the shortcut then said PLAYING on
        } else {
            m_leaving.remove(addr);
        }
    }
    if (name == "GAMETYPE") { // the sport was chosen (#441)
        m_sport = b.value("sport").toString();
        emit changed();
        return;
    }
    if (name == "TRANSITION") { // another is armed, or other shortcuts would meet the beat (#419)
        m_transition = b;
        rebuild();
        return;
    }
    if (name == "HUSH") { // what still fades is silent sooner than it said (#280)
        const qint64 until = nowMs() + b.value("fade").toInt();
        for (Leaving &l : m_leaving)
            l.until = qMin(l.until, until);
        QTimer::singleShot(b.value("fade").toInt() + 20, Qt::PreciseTimer, this, &OvcpGame::rebuild);
        return;
    }
    if (name == "MATCH") {
        const QString id = b.value("id").toString();
        if (b.value("removed").toBool()) {
            m_eventOrder.removeAll(id);
            m_eventById.remove(id);
        } else {
            if (!m_eventById.contains(id)) {
                m_eventOrder << id;
                if (m_tab != "events" || m_mode == "collapsed")
                    ++m_badge;
            }
            if (!m_seenAssists.contains(id))
                m_seenAssists.insert(id, assists(b));
            QJsonObject e = m_eventById.value(id);
            for (auto it = b.begin(); it != b.end(); ++it)
                e[it.key()] = it.value();
            m_eventById.insert(id, e);
        }
        soon();
        return;
    }
    if (name == "MATCHINFO") {
        applyMatch(b, false);
        if (!m_edit.isEmpty() && !m_editing) {
            const auto [h, a] = scoreOf(m_match);
            m_edit = {{"home", h}, {"away", a}};
        }
        soon();
        return;
    }
    if (name == "MATCHFORMATS") {
        m_match["formats"] = b.value("formats");
        emit changed();
        return;
    }
    if (name == "SESSION") {
        m_session = b;
        emit changed();
        return;
    }
    if (name == "STATE") { // after a new game or a session loaded
        m_duckOverride.clear();
        applyState(b);
        soon();
        return;
    }
    if (name == "MATCHGAME") { // another game is followed: drop the old one
        resetMatch();
        applyMatch(b, true);
        soon();
        return;
    }
    if (name == "OVR") {
        for (const char *k : {"on", "game", "polling", "connected", "last_update"})
            if (b.contains(k))
                m_ovr[k] = b.value(k);
        gameChanged();
        soon();
        return;
    }
    if (name == "WARNING") {
        const QString text = b.value("message").toString(), is = whichWarning(b, "message", "id", "values");
        if (b.value("id") == "pfl.ended" || text.startsWith("Listening ended")) { // the headphones are lost, and what was heard in them ended (#215)
            m_warned = is;
            emit toast(text);
        } else {
            m_warning = text;
            m_warningIs = is;
            emit changed();
        }
        return;
    }
    if (name == "MIXER" && b.value("property").toString() == "PFL") {
        const QString of = b.contains("layer") ? "lanes" : "channels"; // a lane, or the whole bus (#322)
        const QJsonValue what = b.value(b.contains("layer") ? "layer" : "channel");
        QJsonArray on;
        for (const QJsonValue &a : m_headphones.value(of).toArray())
            if (a != what)
                on << a;
        if (b.value("on").toBool())
            on << what;
        m_headphones[of] = on;
        emit changed();
        return;
    }
    if (name == "MIXER" && !b.contains("layer") && b.value("channel") == "MASTER") {
        m_master = b.value("level").toDouble();
        emit changed();
        return;
    }
    // the headphones are no channel of the arena: what is told of them never makes them one
    if (b.value("channel") == "PFL") {
        refresh();
        return;
    }
    if (name == "OUTPUT") {
        const QString c = QString::number(b.value("channel").toInt());
        QJsonObject ch = m_channels.value(c).toObject();
        ch["output"] = QJsonObject{{"state", b.value("output")}, {"error", b.value("error")}};
        if (b.value("outputs").isArray())
            ch["outputs"] = b.value("outputs");
        m_channels[c] = ch;
        soon();
        return;
    }
    if (name == "POINTS") {
        const QString clip = b.value("clip").toString();
        if (b.value("in").isNull() && b.value("out").isNull())
            m_points.remove(clip);
        else
            m_points[clip] = QJsonObject{{"in", b.value("in")}, {"out", b.value("out")}};
        emit changed();
        return;
    }
    if (name == "SPONSOR") {
        const QString clip = b.value("clip").toString();
        if (b.value("sponsor").isString())
            m_sponsors[clip] = b.value("sponsor");
        else
            m_sponsors.remove(clip);
        emit changed();
        return;
    }
    if (name == "GAIN") {
        const QString clip = b.value("clip").toString();
        const double db = b.value("db").toDouble();
        if (db == 0)
            m_gains.remove(clip);
        else
            m_gains[clip] = db;
        emit changed();
        return;
    }
    if (name == "LEVELS") {
        const QString clip = b.value("clip").toString();
        const QJsonArray all = b.value("levels").toArray();
        if (all.isEmpty())
            m_levels.remove(clip);
        else
            m_levels[clip] = all;
        emit changed();
        return;
    }
    if (name == "TALK") {
        m_talking = b.value("screen").toString();
        soon();
        return;
    }
    if (name == "READING") {
        m_reading = b.value("read").isDouble() ? b : QJsonObject();
        emit changed();
        return;
    }
    if (name == "LOUDNESS") {
        m_measured = b;
        emit changed();
        return;
    }
    if (name == "MIXER" && b.value("property").toString() == "LOUDNESS") {
        const QString c = QString::number(b.value("channel").toInt());
        QJsonObject ch = m_channels.value(c).toObject();
        ch["loudness"] = b.value("target");
        m_channels[c] = ch;
        emit changed();
        return;
    }
    if (const QString p = b.value("property").toString(); name == "MIXER" && !b.contains("layer") && (p == "MASTERVOLUME" || p == "MUTE")) {
        setChannel(QString::number(b.value("channel").toInt()), p == "MUTE" ? "muted" : "mastervolume", b.value(p == "MUTE" ? "on" : "level"));
        emit changed();
        return;
    }
    if (name == "MIXER" && b.value("property").toString() == "DUCK" && !b.contains("layer")) {
        const QString c = QString::number(b.value("channel").toInt());
        m_duckOverride.insert(c, b.value("level").toDouble());
        QJsonObject ch = m_channels.value(c).toObject();
        ch["duck"] = b.value("level");
        m_channels[c] = ch;
        soon();
        return;
    }
    if (name == "MIXER" && b.value("property").toString() == "VOLUME" && b.contains("layer")) {
        // a fader sends many a second: the lanes are not read again for each (#273)
        const QString at = b.value("layer").toString(), c = at.section('-', 0, 0), l = at.section('-', 1, 1);
        QJsonObject ch = m_channels.value(c).toObject(), layers = ch.value("layers").toObject();
        if (layers.contains(l)) {
            QJsonObject lane = layers.value(l).toObject();
            lane["volume"] = b.value("level");
            layers[l] = lane;
            ch["layers"] = layers;
            m_channels[c] = ch;
            emit changed();
            return;
        }
    }
    refresh(); // PLAY, LOADBG, END, SUSPEND, RESUME, PAUSE, LANE, MEDIA…: read the lanes again
}

// ---------- what the screen shows ----------

QString OvcpGame::setupNote() const { return OvcpRules::setupNote(m_channels, m_up); }

QJsonObject OvcpGame::lane(const QString &addr) const {
    if (!addr.isEmpty() && addr == ear())
        return m_headphones.value("player").toObject();
    return m_channels.value(addr.section('-', 0, 0)).toObject().value("layers").toObject().value(addr.section('-', 1, 1)).toObject();
}

qint64 OvcpGame::posNow(const QString &addr) const {
    if (!m_pos.contains(addr))
        return 0;
    const Pos &p = m_pos[addr];
    return p.pos + (p.running ? std::max<qint64>(0, nowMs() - p.at) : 0);
}

qint64 OvcpGame::sinceRead() const { return nowMs() - m_readAt; }

qint64 OvcpGame::lenOf(const QString &addr, const QString &clip) const {
    const qint64 l = m_pos.value(addr).length;
    return l ? l : m_client->clipLength(clip);
}

qint64 OvcpGame::gameStart() const {
    const QString game = m_ovr.value("game").toString();
    for (const QJsonValue &g : m_games)
        if (g.toObject().value("id").toString() == game)
            return startOf(g.toObject().value("time").toString(), nowMs());
    return -1;
}

std::optional<qint64> OvcpGame::left(const QString &addr) const {
    const OvcpRules::Mix m = m_mix.value(addr);
    if (m.length <= 0)
        return std::nullopt;
    return std::max<qint64>(0, m.length - m.position(posNow(addr)));
}

QString OvcpGame::leftText(const QString &addr, const QString &label) const {
    const std::optional<qint64> l = left(addr);
    return l ? QString("%1 · %2").arg(label, mmss(*l)) : label;
}

QString OvcpGame::leaving(const QString &addr) const {
    const Leaving l = m_leaving.value(addr);
    return l.until > nowMs() && !lane(addr).value("foreground").isObject() ? l.clip : QString();
}

double OvcpGame::fill(const QString &addr) const {
    if (!leaving(addr).isEmpty())
        return m_leaving[addr].fill;
    const OvcpRules::Mix m = m_mix.value(addr);
    return m.length ? std::min(1.0, double(m.position(posNow(addr))) / m.length) : 0;
}

int OvcpGame::fadeIn(const QString &addr) const {
    const OvcpRules::Mix m = m_mix.value(addr);
    return m.now < m.parts.size() ? int(m.parts[m.now].fade) : 0;
}

void OvcpGame::buildMixes() {
    m_mix.clear();
    for (auto c = m_channels.begin(); c != m_channels.end(); ++c) {
        const QJsonObject layers = c->toObject().value("layers").toObject();
        for (auto l = layers.begin(); l != layers.end(); ++l) {
            const OvcpRules::Mix m = OvcpRules::mixOf(l->toObject(), [this](const QString &clip) { return m_client->clipLength(clip); });
            if (!m.parts.isEmpty())
                m_mix.insert(c.key() + "-" + l.key(), m);
        }
    }
}

QList<OvcpGame::LaneAt> OvcpGame::orderedLanes() const {
    struct Ref {
        LaneAt at;
        qsizetype own;
        int ch, layer;
    };
    QList<Ref> all;
    for (auto c = m_channels.begin(); c != m_channels.end(); ++c) {
        const QJsonObject layers = c->toObject().value("layers").toObject();
        for (auto l = layers.begin(); l != layers.end(); ++l) {
            const QString addr = c.key() + "-" + l.key();
            const qsizetype own = m_padOrder.indexOf(addr);
            // a pad the operator's order does not have comes after those it has
            all << Ref{{addr, l->toObject()}, own < 0 ? m_padOrder.size() : own, c.key().toInt(), l.key().toInt()};
        }
    }
    std::sort(all.begin(), all.end(), [](const Ref &a, const Ref &b) {
        if (a.ch != b.ch)
            return a.ch < b.ch;
        return a.own != b.own ? a.own < b.own : a.layer > b.layer;
    });
    QList<LaneAt> out;
    for (const Ref &r : all)
        out << r.at;
    return out;
}

QList<OvcpGame::LaneAt> OvcpGame::shortcuts() const {
    QList<LaneAt> all = orderedLanes();
    const auto place = [this](const LaneAt &l) {
        const qsizetype i = m_useOrder.indexOf(l.addr);
        return i < 0 ? m_useOrder.size() : i; // one it does not have comes after those it has
    };
    std::stable_sort(all.begin(), all.end(), [&](const LaneAt &a, const LaneAt &b) { return place(a) < place(b); });
    return all;
}

void OvcpGame::setPadView(const QStringList &order, const QStringList &hidden, const QStringList &use) {
    if (order == m_padOrder && hidden == m_hiddenPads && use == m_useOrder)
        return;
    m_padOrder = order;
    m_useOrder = use;
    m_hiddenPads = hidden;
    rebuild();
}

void OvcpGame::setBuses(const QList<int> &shown) {
    if (shown == m_buses)
        return;
    m_buses = shown;
    rebuild();
}

bool OvcpGame::showsBus(int ch) const {
    return m_buses.isEmpty() || m_buses.contains(ch) || !m_channels.value(QString::number(ch)).toObject().value("layers").toObject().isEmpty();
}

QVariantMap OvcpGame::padOf(const QString &addr) const {
    for (int i = 0; i < m_pads.count(); ++i)
        if (const QVariantMap row = m_pads.get(i); !addr.isEmpty() && row.value("addr").toString() == addr)
            return row;
    return {};
}

/// An automation's own name, else its script's, by its number.
QString OvcpGame::automationName(const QString &id) const {
    return m_automations ? m_automations(id.toInt()) : QString();
}

/// How a press of this lane would go over from what is heard on its bus now: "crossfade", "beat", or empty for a cut.
QString OvcpGame::howOver(const QString &addr) const {
    const QString kind = m_transition.value("kind").toString("cut"), st = laneView(lane(addr)).st;
    if (kind == "cut" || st == "playing" || st == "empty")
        return {};
    const QJsonObject on = m_channels.value(addr.section('-', 0, 0)).toObject().value("layers").toObject();
    const bool over = std::any_of(on.begin(), on.end(), [](const QJsonValue &l) {
        const QJsonObject fg = l.toObject().value("foreground").toObject();
        return !fg.isEmpty() && !fg.value("paused").toBool() && !fg.value("alongside").toBool();
    });
    if (!over)
        return {};
    return kind == "beat" && m_transition.value("lanes").toArray().contains(addr) ? "beat" : "crossfade";
}

void OvcpGame::buildPads() {
    QVariantList pads;
    const QList<LaneAt> all = shortcuts();
    // Space plays a cued song only when nothing sounds or is paused: that of the lane it stopped last
    const bool free = std::none_of(all.begin(), all.end(), [](const LaneAt &x) { return x.lane.value("foreground").isObject(); });
    const HandOver now = handsOver(m_channels);
    QVariantList buttons;
    const auto placed = [](QVariantMap row, const Shortcuts::Shortcut &is) {
        const QRect at = is.cells();
        row.insert({{"sid", is.id}, {"col", at.x() / 2.}, {"row", at.y() / 2.}, {"across", at.width() / 2.}, {"down", at.height() / 2.}});
        return row;
    };
    const Shortcuts::List list = shortcutList();
    for (const Shortcuts::Shortcut &is : list) {
        // what else it does than what it shows, as small signs
        QVariantList more;
        bool shows = false;
        const QString first = is.lane();
        for (const Shortcuts::Action &a : is.actions) {
            if (!shows && (first.isEmpty() || (a.kind == "play" && a.arg == first))) {
                shows = true;
                continue;
            }
            const auto [icon, color] = a.kind == "play" ? lookOf(lane(a.arg)) : std::pair<QString, QString>(Shortcuts::iconOf(a), "text");
            more << QVariantMap{{"icon", icon}, {"color", color}};
        }
        if (first.isEmpty()) {
            const Shortcuts::Action a = is.actions.value(0);
            QVariantMap row = placed({{"key", "pad:" + is.id}, {"kind", a.kind}, {"arg", a.arg}, {"name", is.name}, {"icon", is.icon}, {"color", is.color}, {"more", more}, {"small", is.size == 'X'}, {"below", Shortcuts::freeBelow(list, is)}, {"lit", false}}, is);
            if (a.kind != "run" || is.size == 'X') {
                if (a.kind == "arm") {
                    // the one in turn shows what is armed
                    row["lit"] = a.arg == "next" || armed(a.arg);
                    if (is.icon.isEmpty())
                        row["icon"] = Shortcuts::iconOf({"arm", a.arg == "next" ? m_transition.value("kind").toString("cut") : a.arg});
                } else if (is.icon.isEmpty() && a.kind == "run") {
                    row["icon"] = Shortcuts::iconOf(a);
                }
                if (is.name.isEmpty() && a.kind == "run")
                    row["name"] = automationName(a.arg);
                buttons << row;
                continue;
            }
            QVariantMap run = row;
            const QVariantMap none{{"addr", ""}, {"st", "run"}, {"then", ""}, {"thenIcon", ""}, {"thenColor", ""}, {"beat", false}, {"next", false}, {"label", tr("Automation").toUpper()}, {"gone", false}, {"song", ""}, {"title", automationName(a.arg)}, {"played", false}, {"how", ""}};
            run.insert(none);
            if (is.name.isEmpty())
                run["name"] = automationName(a.arg);
            if (is.icon.isEmpty())
                run["icon"] = Shortcuts::iconOf(a);
            if (is.color.isEmpty())
                run["color"] = "acc";
            pads << run;
            continue;
        }
        const LaneAt x{first, lane(first)};
        if (x.lane.isEmpty())
            continue; // its lane is gone: the list is mended soon
        LaneView v = laneView(x.lane);
        if (v.st == "cued" && !v.gone && !(free && x.addr == m_spaceLane))
            v.label.clear(); // on every shortcut the word tells nothing (#238)
        const QString out = leaving(x.addr);
        const LaneView shown = out.isEmpty() ? v : LaneView{"playing", out, tr("Playing")};
        auto [icon, color] = lookOf(x.lane);
        if (!is.icon.isEmpty())
            icon = is.icon;
        if (!is.color.isEmpty())
            color = is.color;
        const HandOver over = handOverOf(x.addr, m_channels);
        // the lane the song that plays goes over to: made ready, not heard yet
        const bool next = now.can && now.to == x.addr && shown.st != "playing";
        pads << placed({{"key", "pad:" + is.id}, {"kind", "play"}, {"arg", first}, {"more", more}, {"how", howOver(x.addr)}, {"addr", x.addr}, {"name", is.name.isEmpty() ? x.lane.value("name").toString(tr("Pad")) : is.name}, {"st", shown.st},
                            {"then", over.name}, {"thenIcon", over.icon}, {"thenColor", over.color}, {"beat", over.onBeat}, {"next", next}, {"label", (next && !shown.gone ? tr("Next") : shown.label).toUpper()}, {"gone", shown.gone}, {"song", shown.clip}, {"title", shown.clip.isEmpty() ? tr("Nothing cued") : titleOf(shown.clip)},
                            {"played", shown.st == "cued" && played(x.lane, shown.clip)}, {"icon", icon}, {"color", color}}, is);
        // a pad marked "not delivered" whose tap would now send something else: its state changed, the mark goes
        if (m_nd.contains("pad:" + is.id) && m_nd["pad:" + is.id].cmd != padCommand(v.st, x.addr)) {
            m_nd.remove("pad:" + is.id);
            emit undeliveredChanged();
        }
    }
    m_buttons.setRows(buttons);
    m_pads.setRows(pads);
}

void OvcpGame::buildNow() {
    // what covers the rest: by channel, the highest layer, whatever the pads' order on the screen; a playing song
    // before a paused one
    const QList<LaneAt> all = orderedLanes();
    const LaneAt *top = nullptr;
    auto rank = [](const LaneAt &x) {
        const QJsonObject fg = x.lane.value("foreground").toObject();
        return std::make_tuple(fg.value("paused").toBool(), x.addr.section('-', 0, 0).toInt(), -x.addr.section('-', 1, 1).toInt());
    };
    for (const LaneAt &x : all)
        if (x.lane.value("foreground").isObject() && (!top || rank(x) < rank(*top)))
            top = &x;
    if (!top) {
        m_now = {{"has", false}, {"title", tr("Nothing playing")}, {"clip", ""}};
        // what still fades out is heard yet: the bar at the bottom stays until it is silent (#419)
        for (const LaneAt &x : all)
            if (const QString clip = leaving(x.addr); !clip.isEmpty()) {
                m_now.insert({{"heard", true}, {"goes", titleOf(clip)}, {"goesClip", clip}, {"goesLane", x.lane.value("name").toString()}});
                break;
            }
        return;
    }
    const QJsonObject fg = top->lane.value("foreground").toObject();
    const QString clip = fg.value("clip").toString();
    // the whole mix as one (#98)
    const OvcpRules::Mix mix = m_mix.value(top->addr);
    const qint64 pos = mix.position(posNow(top->addr));
    const qint64 len = mix.length;
    const bool paused = fg.value("paused").toBool();
    m_now = {{"has", true},
             {"heard", true},
             {"name", top->lane.value("name").toString()},
             {"left", mmss(std::max<qint64>(0, len - pos))},
             {"color", lookOf(top->lane).second},
             {"title", titleOf(clip)},
             {"clip", clip},
             {"addr", top->addr},
             {"fade", fadeIn(top->addr)},
             {"lane", paused ? tr("%1 · Paused").arg(top->lane.value("name").toString()) : top->lane.value("name").toString()},
             {"time", QString("%1 / %2").arg(mmss(pos), mmss(len))},
             {"fraction", len ? std::min(1.0, double(pos) / len) : 0.0},
             {"paused", paused},
             {"cmd", QString("%1 %2").arg(paused ? "RESUME" : "PAUSE", top->addr)}};
}

void OvcpGame::buildScore() {
    const QJsonObject &m = m_match;
    const auto [h, a] = scoreOf(m);
    const QString home = teamCode(m.value("home")).isEmpty() ? QString("HOME") : teamCode(m.value("home"));
    const QString away = teamCode(m.value("away")).isEmpty() ? QString("AWAY") : teamCode(m.value("away"));
    const QJsonValue per = m.value("period");
    const qint64 st = gameStart();
    const bool final_ = m.value("final").toBool();
    const bool started = (per.isDouble() && per.toInt() > 0) || per.isString();
    const bool pre = !final_ && !started && m.value("clock").toString().isEmpty() && st >= 0;
    const QString perTxt = final_ ? tr("Final") : per.toString() == "OT" ? tr("Overtime") : started ? (m_sport == "handball" ? tr("Half %1") : m_sport == "basketball" ? tr("Quarter %1") : tr("Period %1")).arg(per.toInt()) : tr("Not started");
    // running penalties, counted down here between updates
    const bool stands = m.value("running").isBool() && !m.value("running").toBool();
    const double gone = stands ? 0 : (nowMs() - m_matchAt) / 1000.0;
    const int now = seconds(m.value("clock").toString());
    // a clock that is said to run goes on here, to the end of the period (#414)
    QString clock = m.value("clock").toString();
    if (now >= 0 && m.value("running").toBool()) {
        const int left = seconds(m.value("left").toString());
        const int is = now + (left < 0 ? int(gone) : std::min(int(gone), left));
        clock = QString("%1:%2").arg(is / 60, 2, 10, QChar('0')).arg(is % 60, 2, 10, QChar('0'));
    }
    QStringList pens[2];
    for (const QJsonValue &v : m.value("penalties").toArray()) {
        const QJsonObject p = v.toObject();
        const int end = seconds(p.value("end").toString());
        double left = end >= 0 && now >= 0 ? end - now : p.value("minutes").toInt(2) * 60;
        left -= gone;
        if (left <= 0)
            continue;
        const QString num = p.value("number").isString() ? p.value("number").toString()
                                                          : p.value("number").isDouble() ? QString::number(p.value("number").toInt()) : QString();
        pens[p.value("side").toString() == "away" ? 1 : 0] << QString("%1 · %2").arg(num.isEmpty() ? tr("Bench") : "#" + num, mmss(qint64(left * 1000)));
    }
    const Feed feed = feedOf(m, m_ovr, "gametime");
    // The match data's own score, only when it is another one: shown, never merged.
    QString record;
    if (m.value("mismatch").toBool()) {
        const QJsonObject r = m.value("matchdata").toObject().value("score").toObject();
        record = tr("OVR has %1–%2").arg(r.value("home").toInt()).arg(r.value("away").toInt());
    }
    m_score = {{"home", h},
               {"away", a},
               {"homeCode", home},
               {"awayCode", away},
               {"top", pre ? tr("Puck drop") : perTxt},
               {"clock", pre ? hhmm(st) : clockInPeriod(clock, per, m.value("format").toObject())},
               {"pre", pre},
               {"running", m.value("running").toBool()},
               {"penHome", pens[0]},
               {"penAway", pens[1]},
               {"ppHome", pens[0].size() < pens[1].size()},
               {"ppAway", pens[1].size() < pens[0].size()},
               {"ovr", feed.ovr()},
               {"source", feedText(feed)},
               {"warn", feed.ovr() && feed.state != "ok"},
               {"record", record}};
}

void OvcpGame::buildLive() {
    QString txt;
    const qint64 st = gameStart(), t = nowMs();
    bool pending = false;
    if (!m_match.value("period").toInt() && !m_match.value("final").toBool())
        for (const char *s : {"home", "away"})
            if (lineupState(m_roster.value(s).toObject(), st, t) != "ready")
                pending = true;
    const Feed feed = feedOf(m_match, m_ovr, "matchdata");
    const QDateTime u = QDateTime::fromString(m_ovr.value("last_update").toString(), "yyyy-MM-dd HH:mm:ss");
    const QString updated = u.isValid() ? tr("Updated %1").arg(OvcpRules::since(u, QDateTime::fromMSecsSinceEpoch(t))) : QString();
    if (m_ovr.value("game").toString().isEmpty())
        txt = "wait|" + tr("No game chosen");
    else if (feed.state == "stale")
        txt = "wait|" + feedText(feed) + (updated.isEmpty() ? QString() : " · " + updated.toLower());
    else if (feed.state != "ok")
        txt = "wait|" + feedText(feed);
    else if (pending)
        txt = "wait|" + tr("Line-ups pending");
    else
        txt = "ok|" + updated;
    m_live = txt;
}

QSet<QString> OvcpGame::luMarks() {
    const QString game = m_ovr.value("game").toString();
    if (game != m_luGame) {
        m_luGame = game;
        const QStringList l = m_store.value("ingame/lu/" + game).toStringList();
        m_luRead = QSet<QString>(l.begin(), l.end());
    }
    return m_luRead;
}

void OvcpGame::luMark(const QString &key, bool read) {
    luMarks();
    if (read)
        m_luRead.insert(key);
    else
        m_luRead.remove(key);
    m_store.setValue("ingame/lu/" + m_luGame, QStringList(m_luRead.begin(), m_luRead.end()));
    rebuild();
}

static QString typeName(const QString &type) {
    return type == "goal"      ? OvcpGame::tr("GOAL")
           : type == "penalty" ? OvcpGame::tr("PENALTY")
           : type == "timeout" ? OvcpGame::tr("TIMEOUT")
           : type == "gk_in"   ? OvcpGame::tr("GK IN")
           : type == "gk_out"  ? OvcpGame::tr("GK OUT")
           : type == "other"   ? OvcpGame::tr("OTHER")
                               : type.toUpper();
}

static QString player(const QJsonValue &v) {
    const QJsonObject p = v.toObject();
    if (p.isEmpty())
        return {};
    QStringList n;
    for (const char *k : {"first", "last"})
        if (!p.value(k).toString().isEmpty())
            n << p.value(k).toString();
    const QString num = p.value("number").isDouble() ? QString::number(p.value("number").toInt()) : p.value("number").toString();
    return "#" + num + " " + n.join(' ');
}

void OvcpGame::buildSheet() {
    const QString game = m_ovr.value("game").toString();
    // Every screen shows the Game sheet while OVR gives the match data (#40, #191).
    const bool show = feedOf(m_match, m_ovr, "matchdata").ovr();
    const QString tab = m_mode == "collapsed" ? QString() : m_tab;
    if (tab == "events")
        m_badge = 0;
    // Events
    QVariantList rows;
    QString first;
    int unread = 0;
    for (const QString &id : m_eventOrder)
        if (!m_eventById[id].value("read").toBool()) {
            if (first.isEmpty())
                first = id;
            ++unread;
        }
    for (const QString &id : m_eventOrder) {
        const QJsonObject e = m_eventById[id];
        const QJsonObject d = e.value("details").toObject();
        const QString type = e.value("type").toString();
        QString who, more, tag, change;
        if (type == "goal") {
            who = player(d.value("scorer"));
            QStringList as;
            for (const QJsonValue &p : d.value("assists").toArray())
                as << player(p);
            if (!as.isEmpty())
                more = tr("ass %1").arg(as.join(", "));
            if (!d.value("situation").toString().isEmpty() && d.value("situation").toString() != "EQ")
                tag = d.value("situation").toString();
        } else if (type == "penalty") {
            who = d.value("player").isObject() ? player(d.value("player")) : tr("Team penalty");
            QStringList m;
            const QString pen = d.value("penalty").toString().isEmpty() && d.value("minutes").toInt()
                                    ? tr("%1 min").arg(d.value("minutes").toInt())
                                    : d.value("penalty").toString();
            for (const QString &x : {pen, d.value("reason").toString()})
                if (!x.isEmpty())
                    m << x;
            more = m.join(", ");
        } else if (d.value("player").isObject()) {
            who = player(d.value("player"));
        } else if (type == "other") {
            more = d.value("text").toString();
        }
        if (e.value("changed").toBool())
            change = type == "goal" && assists(e) > m_seenAssists.value(id, assists(e)) ? tr("ASSIST ADDED") : tr("CHANGED");
        rows << QVariantMap{{"key", "e:" + id}, {"eid", id}, {"clock", e.value("clock").toString()}, {"type", typeName(type)},
                            {"team", e.value("team").toString()}, {"who", who}, {"more", more}, {"tag", tag}, {"change", change},
                            {"read", e.value("read").toBool()}, {"next", id == first}};
    }
    m_events.setRows(rows);
    // A line-up tab
    QVariantList lu;
    const QSet<QString> marks = luMarks();
    const qint64 st = gameStart(), t = nowMs();
    QVariantMap msg;
    int luUnread = 0;
    if (!tab.isEmpty() && tab != "events") {
        QList<LineupGroup> groups;
        if (tab == "officials") {
            LineupGroup r{tr("REFEREES"), {}}, l{tr("LINESMEN"), {}};
            const QJsonArray refs = m_roster.value("referees").toArray(), lines = m_roster.value("linesmen").toArray();
            for (int i = 0; i < refs.size(); ++i)
                r.rows << LineupRow{QString("r%1").arg(i), {}, personName(refs[i].toString()), tr("Referee")};
            for (int i = 0; i < lines.size(); ++i)
                l.rows << LineupRow{QString("l%1").arg(i), {}, personName(lines[i].toString()), tr("Linesman")};
            if (!r.rows.isEmpty())
                groups << r;
            if (!l.rows.isEmpty())
                groups << l;
        } else {
            groups = readoutOrder(m_roster.value(tab).toObject());
        }
        if (groups.isEmpty()) {
            const QString state = tab == "officials" ? QString("pending") : lineupState(m_roster.value(tab).toObject(), st, t);
            const QString code = teamCode(m_match.value(tab));
            QString name = teamName(m_match.value(tab));
            if (name.isEmpty())
                name = tab == "home" ? tr("The home team") : tr("The away team");
            if (state == "missing") {
                const qint64 mins = (st - t + 59999) / 60000;
                msg = {{"missing", true}, {"code", code},
                       {"title", mins > 0 ? tr("Line-up still missing · %1 min to start").arg(mins) : tr("Line-up still missing")},
                       {"text", (name.endsWith('s', Qt::CaseInsensitive)
                                     ? tr("%1 have not published the line-up in OVR yet. Both coaches sign it before puck drop; it shows here as soon as OVR has it.")
                                     : tr("%1 has not published the line-up in OVR yet. Both coaches sign it before puck drop; it shows here as soon as OVR has it."))
                                    .arg(name)}};
            } else {
                msg = {{"missing", false}, {"code", ""},
                       {"title", st >= 0 ? tr("Line-up not published yet · game starts %1").arg(hhmm(st)) : tr("Line-up not published yet")},
                       {"text", tab == "officials" ? tr("The referees and linesmen show here when OVR has them.") : tr("The players and coaches show here when OVR has them.")}};
            }
        } else {
            QString next;
            int total = 0;
            for (const LineupGroup &g : groups)
                for (const LineupRow &r : g.rows) {
                    ++total;
                    if (!marks.contains(tab + ":" + r.key)) {
                        ++luUnread;
                        if (next.isEmpty())
                            next = tab + ":" + r.key;
                    }
                }
            // maximized: two columns, split where the rows are about even
            int split = int(groups.size());
            if (m_mode == "max" && groups.size() > 1) {
                const double half = (total + groups.size()) / 2.0;
                double acc = 0, best = 1e9;
                for (int i = 0; i < groups.size() - 1; ++i) {
                    acc += groups[i].rows.size() + 1;
                    if (std::abs(acc - half) < best) {
                        best = std::abs(acc - half);
                        split = i + 1;
                    }
                }
            }
            for (int i = 0; i < groups.size(); ++i) {
                const int col = i < split ? 0 : 1;
                lu << QVariantMap{{"key", "g:" + tab + ":" + groups[i].label}, {"kind", "grp"}, {"label", groups[i].label}, {"col", col}};
                for (const LineupRow &r : groups[i].rows) {
                    const QString k = tab + ":" + r.key;
                    lu << QVariantMap{{"key", k}, {"kind", "row"}, {"number", r.number.isEmpty() ? QString() : "#" + r.number}, {"name", r.name},
                                      {"pos", r.pos}, {"read", marks.contains(k)}, {"next", k == next}, {"col", col}};
                }
            }
        }
    }
    m_lineup.setRows(lu);
    const auto dot = [&](const char *side) {
        return lineupState(m_roster.value(side).toObject(), st, t) != "ready" && !m_match.value("period").toInt();
    };
    m_sheet = {{"show", show},
               {"mode", m_mode},
               {"tab", tab},
               {"badge", m_badge},
               {"homeCode", teamCode(m_match.value("home"))},
               {"awayCode", teamCode(m_match.value("away"))},
               {"homeDot", dot("home")},
               {"awayDot", dot("away")},
               {"unread", unread},
               {"luUnread", luUnread},
               {"checked", m_rosterAt ? tr("Line-up from OVR · checked %1").arg(hhmm(m_rosterAt)) : tr("Line-up from OVR")},
               {"drop", st >= 0 ? tr("Puck drop %1").arg(hhmm(st)) : QString()},
               {"msg", msg},
               {"empty", game.isEmpty() ? tr("Pick a game in Setup to follow its events.") : tr("No events yet.")}};
}

QString OvcpGame::titleOf(const QString &clip) const {
    const QString t = m_client->trackTitle(clip);
    return t.isEmpty() ? title(clip) : t;
}

void OvcpGame::rebuild() {
    m_soon.stop();
    buildMixes();
    buildPads();
    buildSheet();
    // Announce and the sound output
    const bool on = anyDucked(m_channels);
    double duck = 1;
    QString bad, any;
    for (const QJsonValue &c : m_channels) {
        const QJsonObject ch = c.toObject();
        duck = std::min(duck, ch.value("duck").toDouble(1));
        const QJsonObject o = ch.value("output").toObject();
        if (o.isEmpty())
            continue;
        const QString s = o.value("state").toString();
        if (any.isEmpty())
            any = s;
        if ((s == "missing" || s == "lost") && bad.isEmpty())
            bad = (s == "lost" ? tr("Sound output lost") : tr("No sound output found")) +
                  (o.value("error").toString().isEmpty() ? " — " + tr("trying again") : " — " + o.value("error").toString()) + "|" + s;
    }
    // the speaker's voice (#158): who talks, this desk or another
    if (!m_talking.isEmpty() || m_holdsTalk)
        m_announce = {{"on", true},
                      {"talks", m_holdsTalk},
                      {"title", m_holdsTalk ? tr("Talking") : tr("%1 is talking").arg(m_talking)},
                      {"sub", QString(m_holdsTalk ? tr("Music at %1%. Let go to stop") : tr("Music at %1%")).arg(qRound(duck * 100))}};
    else if (talkReady() && !on)
        m_announce = {{"on", false}, {"title", tr("Hold to talk")}, {"sub", tr("Lowers music to %1%").arg(m_duckPct)}};
    else
        m_announce = {{"on", on},
                      {"title", on ? tr("Announcing") : tr("Announce")},
                      {"sub", on ? QString(m_announceHeld ? tr("Music at %1% while the deck's key is held") : tr("Music at %1%. Tap to bring it back")).arg(qRound(duck * 100)) : tr("Lowers music to %1%").arg(m_duckPct)}};
    // The standby output (#60): the lost banner offers it (or it is taken at once, as set); on standby a calm banner
    // says so and offers switching back once the main output is ok. Never back by itself.
    const StandbyPlan plan = standbyPlan(m_channels);
    QString banner = !bad.isEmpty() ? bad.section('|', 0, 0) : QString(), button, press, kind = "lost";
    if (plan.lost.any && !plan.lost.to.isEmpty()) {
        banner = (plan.lost.state == "lost" ? tr("Sound lost on %1 — switch to %2?") : tr("Sound not found: %1 — switch to %2?")).arg(plan.lost.from, plan.lost.to);
        button = tr("Switch to standby");
        press = "switch";
        if (m_up && m_standbyMode == "auto") {
            // The channels' OUTPUT events come one by one, so a later rebuild may see more of them: only the mutes
            // not sent yet go.
            QStringList cmds;
            const qint64 t = nowMs();
            for (const QString &c : plan.lost.cmds)
                if (t - m_autoAt.value(c, 0) >= 5000) {
                    cmds << c;
                    m_autoAt.insert(c, t);
                }
            if (!cmds.isEmpty()) {
                const QString from = plan.lost.from, to = plan.lost.to;
                sendAll(cmds, tr("Switch to standby"), QString(), [this, from, to] { emit toast(tr("Sound lost on %1 — switched to %2").arg(from, to)); });
            }
        }
    } else if (bad.isEmpty() && plan.standby.any) {
        kind = "standby";
        const QString why = plan.standby.mainState == "lost" ? tr("lost") : plan.standby.mainState == "missing" ? tr("not found") : plan.standby.mainState;
        banner = plan.standby.back ? tr("Sound on standby: %1. %2 is back.").arg(plan.standby.on, plan.standby.main)
                                   : tr("Sound on standby: %1 (%2 %3)").arg(plan.standby.on, plan.standby.main, why);
        if (plan.standby.back) {
            button = tr("Switch back to %1").arg(plan.standby.main);
            press = "back";
        }
    }
    m_sound = {{"banner", m_up ? banner : QString()},
               {"kind", kind},
               {"button", button},
               {"press", press},
               {"state", !bad.isEmpty() ? (bad.endsWith("lost") ? tr("Lost") : tr("Missing")) : plan.standby.any ? tr("Standby") : any == "ok" ? tr("Online") : any == "off" ? tr("Off") : QString("–")},
               {"bad", !bad.isEmpty()},
               {"standby", bad.isEmpty() && plan.standby.any},
               {"ok", bad.isEmpty() && !plan.standby.any && any == "ok"}};
    emit changed();
    onTick();
}

void OvcpGame::onTick() {
    ++m_tick;
    buildNow();
    buildScore();
    buildLive();
    emit ticked();
}
