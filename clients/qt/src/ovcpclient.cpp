#include "ovcpclient.h"
#include "language.h"
#include "ovcpline.h"

#include <utility>
#include <QElapsedTimer>
#include <QDateTime>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QDeadlineTimer>
#include <QSignalBlocker>
#include <QHostInfo>
#include <QJsonArray>
#include <QJsonDocument>
#include <QRandomGenerator>
#include <QRegularExpression>
#include <QSaveFile>
#include <algorithm>

static bool isStreaming(const QString &clip) { return clip.startsWith("spotify:"); }

QJsonObject OvcpMessage::json() const {
    return body.isEmpty() ? QJsonObject() : QJsonDocument::fromJson(body.first().toUtf8()).object();
}

void OvcpFramer::reset() {
    m_want = Head;
    m_cur = OvcpMessage();
}

bool OvcpFramer::feed(const QString &line, OvcpMessage *out) {
    if (m_want == One || (m_want == List && !line.isEmpty())) {
        m_cur.body << line;
        if (m_want == List)
            return false;
    } else if (m_want == Head) {
        m_cur = OvcpMessage();
        QStringList w = line.split(' ', Qt::SkipEmptyParts);
        if (w.size() >= 3 && w[0] == "RES") {
            m_cur.req = w[1];
            w = w.mid(2);
        }
        m_cur.head = w.join(' ');
        bool isCode = false;
        const int code = w.isEmpty() || w[0].size() != 3 ? 0 : w[0].toInt(&isCode);
        if (!isCode) {
            m_cur.head = line;
            m_cur.req.clear();
            *out = m_cur;
            return true;
        }
        m_cur.code = code;
        m_cur.kind = code == 101 ? OvcpMessage::Event : OvcpMessage::Reply;
        const QString n = w.value(1);
        if (code == 101 || (n != "OK" && n != "ERROR" && n != "FAILED"))
            m_cur.name = n;
        m_want = code == 200 ? List : (code == 101 || code == 201 || code == 400) ? One : Head;
        if (m_want != Head)
            return false;
    }
    // a 200's empty end line, the one line of a 101/201/400, or a reply of one line
    m_want = Head;
    *out = m_cur;
    return true;
}

OvcpClient::OvcpClient(QObject *parent) : QObject(parent), m_name(defaultName()) {
    m_reqPrefix = QString::number(QDateTime::currentMSecsSinceEpoch(), 36) + QString::number(QRandomGenerator::global()->bounded(36 * 36), 36);
    setAddress(QString("127.0.0.1:%1").arg(DefaultPort));
    m_retry.setSingleShot(true);
    connect(&m_retry, &QTimer::timeout, this, &OvcpClient::open);
    m_ping.setInterval(5000);
    m_factsSoon.setSingleShot(true);
    m_factsSoon.setInterval(1000);
    connect(&m_factsSoon, &QTimer::timeout, this, &OvcpClient::factsChanged);
    connect(&m_ping, &QTimer::timeout, this, &OvcpClient::keepalive);
    connect(&m_socket, &QTcpSocket::connected, this, &OvcpClient::onConnected);
    connect(&m_socket, &QTcpSocket::disconnected, this, &OvcpClient::onLost);
    connect(&m_socket, &QTcpSocket::errorOccurred, this, [this] {
        if (m_socket.state() != QAbstractSocket::ConnectedState)
            onLost();
    });
    connect(&m_socket, &QTcpSocket::readyRead, this, &OvcpClient::onReadyRead);
    m_more.setSingleShot(true);
    connect(&m_more, &QTimer::timeout, this, &OvcpClient::onReadyRead);
}

OvcpClient::~OvcpClient() {
    // the socket goes last: it must not call back into what is already gone
    m_running = false;
    m_socket.disconnect(this);
    leave();
}

void OvcpClient::leave() {
    // The last command (the music up again after Announce, SD-20) reaches the server first: closing with answers unread, or
    // abort(), resets the connection, and Windows then throws away what the server has not read yet. So a last PING's answer
    // is waited for, as the server answers in order; not for long, as it may be gone. Nobody hears of what comes meanwhile.
    if (m_socket.state() == QAbstractSocket::ConnectedState && !m_pending.isEmpty()) {
        const QSignalBlocker quiet(m_socket);
        const QByteArray last = nextReq().toUtf8();
        m_socket.write("REQ " + last + " PING\r\n");
        QByteArray got;
        const QDeadlineTimer until(500);
        while (!got.contains("RES " + last + ' ') && m_socket.waitForReadyRead(int(until.remainingTime())))
            got += m_socket.readAll();
        m_socket.disconnectFromHost();
        if (m_socket.state() != QAbstractSocket::UnconnectedState)
            m_socket.waitForDisconnected(100);
    }
    m_socket.abort();
}

QString OvcpClient::defaultName() {
    QString host = QHostInfo::localHostName().section('.', 0, 0).toLower();
    host.removeIf([](QChar c) { return !(c.isLetterOrNumber() || c == '-' || c == '_'); });
    return "desktop-" + (host.isEmpty() ? QString("local") : host);
}

void OvcpClient::setAddress(const QString &address) {
    QString host;
    quint16 port;
    if (!Util::parseAddress(address, &host, &port))
        return;
    const QString a = QString("%1:%2").arg(host).arg(port);
    if (a == m_address)
        return;
    m_address = a;
    m_host = host;
    m_port = port;
    emit addressChanged();
    if (m_running) {
        m_socket.abort();
        onLost();
        m_retry.stop();
        open();
    }
}

void OvcpClient::setName(const QString &name) {
    if (name.isEmpty() || name == m_name)
        return;
    m_name = name;
    emit addressChanged();
}

void OvcpClient::start() {
    m_running = true;
    open();
}

void OvcpClient::stop() {
    m_running = false;
    m_retry.stop();
    leave();
    onLost();
}

void OvcpClient::open() {
    if (!m_running || m_socket.state() != QAbstractSocket::UnconnectedState)
        return;
    m_framer.reset();
    m_socket.connectToHost(m_host, m_port);
}

void OvcpClient::setKeepalive(int everyMs, int deadMs) {
    m_ping.setInterval(everyMs);
    m_deadMs = deadMs;
}

void OvcpClient::keepalive() {
    if (!m_connected)
        return;
    if (!m_pingReq.isEmpty()) {
        if (QDateTime::currentMSecsSinceEpoch() - m_pingSent >= m_deadMs) {
            // no reply: the server, or the way to it, is gone
            emit notice(tr("no reply from %1 for %2 s: connecting again").arg(m_address).arg(m_deadMs / 1000.0));
            m_socket.abort();
            onLost();
        }
        return;
    }
    m_pingSent = QDateTime::currentMSecsSinceEpoch();
    m_pingReq = send("PING", [this](const OvcpMessage &) { m_pingReq.clear(); }, true);
}

void OvcpClient::onConnected() {
    m_backoff = 500;
    m_connected = true;
    m_pingReq.clear();
    m_ping.start();
    emit notice(tr("connected to %1").arg(m_address));
    emit connectedChanged();
    m_begun = false;
    hello();
}

/// Says who this is, with the token this server gave; then begins, unless the PIN is asked for first.
void OvcpClient::hello() {
    const QJsonObject p = m_pairings.value(m_address).toObject();
    const QString token = p.value("token").toString();
    request("HELLO " + Protocol + " " + OvcpLine::quote(token.isEmpty() ? m_name : p.value("name").toString()) + (token.isEmpty() ? QString() : " TOKEN " + token),
            [this, token](const OvcpMessage &m) {
                if (m.code == 503 && !token.isEmpty()) {
                    // the server has forgotten this computer
                    setPairing({}, {});
                    hello();
                    return;
                }
                const QString a = m.ok() ? m.json().value("access").toString() : QString();
                m_soundPort = quint16(m.ok() ? m.json().value("sound").toInt() : 0);
                const bool admin = m.ok() && m.json().value("admin").toBool();
                setAccess(a.isEmpty() ? "full" : a);
                setAdmin(admin);
                if (m_access != "none")
                    begin();
            });
}

void OvcpClient::setAccess(const QString &access, const QString &error) {
    if (access == m_access && error == m_pairError)
        return;
    m_access = access;
    m_pairError = error;
    emit accessChanged();
}

void OvcpClient::setAdmin(bool on) {
    if (std::exchange(m_admin, on) != on)
        emit accessChanged();
}

void OvcpClient::setPairingFile(const QString &path) {
    m_pairFile = path;
    QFile f(path);
    if (f.open(QIODevice::ReadOnly))
        m_pairings = QJsonDocument::fromJson(f.readAll()).object();
}

void OvcpClient::setPairing(const QString &name, const QString &token) {
    if (token.isEmpty())
        m_pairings.remove(m_address);
    else
        m_pairings[m_address] = QJsonObject{{"name", name}, {"token", token}};
    if (!m_pairFile.isEmpty()) {
        QDir().mkpath(QFileInfo(m_pairFile).path());
        QSaveFile f(m_pairFile);
        if (!f.open(QIODevice::WriteOnly) || !f.setPermissions(QFile::ReadOwner | QFile::WriteOwner) || f.write(QJsonDocument(m_pairings).toJson()) < 0 || !f.commit())
            emit notice(tr("the pairing could not be kept: %1").arg(f.errorString()));
    }
    emit accessChanged();
}

void OvcpClient::pair(const QString &pin) {
    static const QRegularExpression six("^[0-9]{6}$");
    const QString p = QString(pin).remove(' ');
    if (!six.match(p).hasMatch())
        return setAccess(m_access, tr("The PIN has 6 digits."));
    // the token in the reply is kept in handle(), so also after a PAIR from the terminal
    const QString id = request("PAIR " + p + " " + OvcpLine::quote(m_name), [this](const OvcpMessage &m) {
        if (m.code == 503)
            setAccess(m_access, tr("Too many wrong PINs. Wait for the next one, at most 5 minutes."));
        else if (!m.ok())
            setAccess(m_access, tr("Wrong PIN. It changes every 5 minutes and after each pairing."));
    });
    if (id.isEmpty())
        setAccess(m_access, tr("Not connected."));
}

void OvcpClient::unpair() {
    if (!paired())
        return;
    const QString name = m_pairings.value(m_address).toObject().value("name").toString();
    request("UNPAIR " + OvcpLine::quote(name));
    m_socket.flush();
    setPairing({}, {});
}

void OvcpClient::askPin() {
    request("PAIR", [this](const OvcpMessage &m) {
        if (!m.ok())
            return;
        m_pin = {{"pin", m.json().value("pin").toString()}, {"minutes", (m.json().value("seconds").toInt() + 59) / 60}};
        emit pinChanged();
    });
}

void OvcpClient::hidePin() {
    m_pin.clear();
    emit pinChanged();
}

/// The state, the clips and the sessions, once the server lets this computer have them.
void OvcpClient::begin() {
    if (std::exchange(m_begun, true))
        return;
    askState();
    refreshClips();
    refreshSessions();
    m_asked.clear();
    m_tracksAsking = false;
    refreshTracks();
    // refusals with their message's ID (#259); a server without it says 400, and goes on in words
    request("MESSAGES IDS");
}

void OvcpClient::askState() {
    if (!m_begun)
        return;
    request("SUBSCRIBE", [this](const OvcpMessage &m) {
        if (m.code != 201)
            return;
        m_state = m.json();
        m_state.remove("seq");
        m_state.remove("rev");
        emit stateChanged();
        emit subscribed(m_state);
        if (m_listen)
            request("SUBSCRIBE SPECTRUM"); // its reply is the state again, which is here already
    });
}

void OvcpClient::onLost() {
    m_ping.stop();
    m_pingReq.clear();
    m_pending.clear();
    m_framer.reset();
    if (m_connected) {
        m_connected = false;
        emit notice(tr("lost the connection to %1").arg(m_address));
        m_soundPort = 0;
        setAdmin(false);
        setAccess({});
        if (!m_pin.isEmpty())
            hidePin();
        emit connectedChanged();
    }
    if (m_running && !m_retry.isActive()) {
        m_retry.start(m_backoff);
        m_backoff = std::min(m_backoff * 2, 5000);
    }
}

void OvcpClient::listen() {
    if (!std::exchange(m_listen, true) && m_connected)
        request("SUBSCRIBE SPECTRUM");
}

QString OvcpClient::nextReq() { return QString("%1-%2").arg(m_reqPrefix).arg(++m_reqCount); }

QString OvcpClient::request(const QString &line, Callback done) { return send(line, std::move(done), false); }

QString OvcpClient::send(const QString &line, Callback done, bool keepalive) {
    const QString text = line.trimmed();
    if (text.isEmpty())
        return {};
    if (!m_connected) {
        emit notice(tr("not connected to %1: not sent").arg(m_address));
        return {};
    }
    QString req, rest = text;
    const QStringList w = text.split(' ', Qt::SkipEmptyParts);
    if (w.size() >= 3 && w[0].compare("REQ", Qt::CaseInsensitive) == 0 && OvcpLine::validReq(w[1])) {
        // the line's own tag: keep it
        req = w[1];
        rest = text.section(' ', 2, -1, QString::SectionSkipEmpty);
    } else {
        req = nextReq();
    }
    m_pending.insert(req, done ? done : Callback([](const OvcpMessage &) {}));
    m_socket.write(QString("REQ %1 %2\r\n").arg(req, rest).toUtf8());
    // a venue's list is hundreds of kB: the terminal shows its beginning
    static const QRegularExpression secret("^(HELLO .* TOKEN )\\S+$", QRegularExpression::CaseInsensitiveOption);
    if (const auto h = secret.match(rest); h.hasMatch())
        rest = h.captured(1) + "…"; // the token is for nobody to read
    emit sentLine(rest.size() > 20000 ? rest.left(200) + QString(" … (%1 characters)").arg(rest.size()) : rest, req, keepalive);
    return req;
}

void OvcpClient::onReadyRead() {
    QElapsedTimer t;
    t.start();
    while (m_socket.canReadLine()) {
        if (t.elapsed() >= 10) { // a click goes before the rest of them (#278)
            m_more.start(0);
            return;
        }
        QByteArray raw = m_socket.readLine();
        while (raw.endsWith('\n') || raw.endsWith('\r'))
            raw.chop(1);
        OvcpMessage m;
        if (m_framer.feed(QString::fromUtf8(raw), &m))
            handle(m);
    }
}

void OvcpClient::handle(OvcpMessage m) {
    if (m.code == 101 && m.name == "SPECTRUM") {
        const QJsonObject b = m.json();
        QList<int> bands;
        for (const QJsonValue &v : b.value("bands").toArray())
            bands << v.toInt();
        emit spectrum(b.value("channel").toInt(), bands);
        const auto num = [](const QJsonValue &v) { return v.isDouble() ? v.toDouble() : qQNaN(); };
        emit loudness(b.value("channel").toInt(), num(b.value("lufs")), num(b.value("peak")));
        return; // 25 a second: not for the terminal and the log
    }
    m.keepalive = !m.req.isEmpty() && m.req == m_pingReq;
    if (const QString token = m.name == "PAIR" && m.kind == OvcpMessage::Reply ? m.json().value("token").toString() : QString(); !token.isEmpty()) {
        QJsonObject shown = m.json();
        setPairing(shown.value("name").toString(), token);
        shown["token"] = "…";
        m.body = {QString::fromUtf8(QJsonDocument(shown).toJson(QJsonDocument::Compact))};
        setAccess(shown.value("readonly").toBool() ? "readonly" : "full");
        setAdmin(false); // pairing never makes an admin
        begin();
    }
    emit received(m);
    // from here on in the language chosen (#259); the terminal has it as it came
    if (const qsizetype at = m.head.indexOf(" ERROR {"); m.kind == OvcpMessage::Reply && !m.ok() && at > 0) {
        const QJsonObject why = QJsonDocument::fromJson(m.head.mid(at + 7).toUtf8()).object();
        if (!why.isEmpty()) {
            m.refusal = why.value("id").toString();
            m.head = m.head.left(at + 7) + Language::text(why);
        }
    } else if (m.ok() && (m.name == "SUBSCRIBE" || m.name == "INFO" || m.name == "STREAMING") && m.body.value(0).contains("_id\":")) {
        m.body[0] = QString::fromUtf8(QJsonDocument(Language::told(m.json())).toJson(QJsonDocument::Compact));
    }
    if (m.kind == OvcpMessage::Event) {
        QJsonObject body = Language::told(m.json());
        body.remove("seq");
        body.remove("rev");
        applyEvent(m.name, body);
        noteClips(body);
        emit event(m.name, body);
        return;
    }
    if (m.kind == OvcpMessage::Reply && !m.req.isEmpty()) {
        if (const Callback done = m_pending.take(m.req))
            done(m);
        // whoever asked (the terminal too): a link's tracks and a clip's info have titles to complete by
        learnTracks(m);
        // a session saved or deleted changes the list
        if (m.name == "SESSION" && m.code == 202)
            refreshSessions();
    }
}

void OvcpClient::setOfLane(const QString &layer, const QString &key, const QJsonValue &v) {
    const QString ch = layer.section('-', 0, 0), l = layer.section('-', 1, 1);
    QJsonObject chans = m_state["channels"].toObject();
    QJsonObject chan = chans[ch].toObject();
    QJsonObject layers = chan["layers"].toObject();
    QJsonObject lane = layers[l].toObject();
    if (!v.isNull() && !v.isUndefined())
        lane[key] = v;
    else if (lane.contains(key))
        lane.remove(key);
    else
        return;
    layers[l] = lane;
    chan["layers"] = layers;
    chans[ch] = chan;
    m_state["channels"] = chans;
}

static QJsonObject merged(QJsonObject into, const QJsonObject &from) {
    for (auto it = from.begin(); it != from.end(); ++it)
        into[it.key()] = it.value();
    return into;
}

void OvcpClient::applyEvent(const QString &name, QJsonObject body) {
    if (name == "STATE") {
        m_state = merged(m_state, body);
    } else if (name == "LANE") {
        const QString layer = body.take("layer").toString();
        const QString ch = layer.section('-', 0, 0), l = layer.section('-', 1, 1);
        QJsonObject chans = m_state["channels"].toObject();
        QJsonObject chan = chans[ch].toObject();
        QJsonObject layers = chan["layers"].toObject();
        if (body.value("removed").toBool())
            layers.remove(l);
        else
            layers[l] = merged(layers[l].toObject(), body);
        chan["layers"] = layers;
        chans[ch] = chan;
        m_state["channels"] = chans;
    } else if (name == "DELAY") {
        // The pause before a song (#98): it can be stopped as a song can.
        setOfLane(body.value("layer").toString(), "delay", body.value("delay"));
    } else if (name == "COMING") {
        // A Spotify song that starts when it sounds (#418).
        setOfLane(body.value("layer").toString(), "coming", body.value("clip"));
    } else if (name == "SESSION") {
        m_state["session"] = body;
        refreshSessions();
    } else if (name == "ADMIN" && !pairedName().isEmpty() && body.value("name") == pairedName()) {
        // On the server's own machine it is one whatever is said of its name: the server knows.
        request("PLAYLOG", [this](const OvcpMessage &m) { setAdmin(m.ok()); });
    } else if (name == "MATCH") {
        QJsonObject match = m_state["match"].toObject();
        QJsonArray events = match["events"].toArray();
        const QString id = body.value("id").toString();
        qsizetype at = -1;
        for (qsizetype i = 0; i < events.size(); ++i)
            if (events[i].toObject().value("id").toString() == id)
                at = i;
        if (body.value("removed").toBool()) {
            if (at >= 0)
                events.removeAt(at);
        } else if (at >= 0) {
            events[at] = body;
        } else {
            events.append(body);
        }
        match["events"] = events;
        m_state["match"] = match;
    } else if (name == "AUTOMATION") {
        m_state["automation"] = body.value("instances");
    } else if (name == "ALERT") {
        // one that is new, is changed or is over (#414)
        QJsonArray now;
        for (const QJsonValue &a : m_state.value("alerts").toArray())
            if (a.toObject().value("id") != body.value("id"))
                now << a;
        if (!body.value("over").toBool())
            now << body;
        m_state["alerts"] = now;
    } else if (name == "STREAMING") {
        // A streaming service's status (#39), kept under its name as the state has it.
        QJsonObject streaming = m_state["streaming"].toObject();
        streaming[body.value("service").toString()] = body;
        m_state["streaming"] = streaming;
    } else if (name == "MATCHINFO" || name == "OVR") {
        m_state["match"] = merged(m_state["match"].toObject(), body);
    } else if (name == "VENUE") {
        // The venues' lists, or the one planned for (#178): the songs, and which are not there, are others.
        m_state["venues"] = body.value("venues");
        refreshFacts();
        refreshTracks();
    } else if (name == "MEDIA") {
        refreshClips();
        // a streaming track among them: its cover was found later (#82)
        for (const QJsonValue &v : body.value("added").toArray())
            if (isStreaming(v.toString())) {
                refreshTracks();
                break;
            }
        return;
    } else if (name == "TEMPO") {
        m_facts[body.value("clip").toString()].tempo = body.value("tempo").toInt();
        if (!m_factsSoon.isActive())
            m_factsSoon.start();
        return;
    } else {
        return;
    }
    emit stateChanged();
}

void OvcpClient::refreshFacts() {
    request("MEDIA LIST", [this](const OvcpMessage &m) {
        if (m.code != 200)
            return; // a server from before #134
        m_facts.clear();
        m_venueClips.clear();
        for (const QString &l : m.body) {
            const QJsonObject o = QJsonDocument::fromJson(l.toUtf8()).object();
            const QString clip = o.value("clip").toString();
            m_facts.insert(clip, {o.value("title").toString(), o.value("artist").toString(), o.value("style").toString(), o.value("tempo").toInt(),
                                  o.value("added").toInteger(), o.value("away").toBool(), o.value("spotify").toString(), o.value("length").toInteger(), o.value("check").toBool()});
            if (isVenue(clip))
                m_venueClips << clip;
        }
        emit factsChanged();
    });
}

void OvcpClient::refreshClips() {
    request("CLS", [this](const OvcpMessage &m) {
        if (m.code != 200)
            return;
        QStringList clips;
        m_clipLen.clear();
        for (const QString &l : m.body)
            if (const QStringList p = OvcpLine::split(l); !p.isEmpty()) {
                clips << p.first();
                m_clipLen.insert(p.first(), p.value(1).toLongLong());
            }
        m_clips = clips;
        emit clipsChanged();
        ++m_tracksRev; // the files are known now, and with them where their covers are
        emit tracksChanged();
    });
    refreshFacts();
}

void OvcpClient::refreshSessions() {
    request("SESSION LIST", [this](const OvcpMessage &m) {
        if (m.code != 200)
            return;
        QStringList names;
        QJsonArray list;
        for (const QString &l : m.body) {
            const QJsonObject o = QJsonDocument::fromJson(l.toUtf8()).object();
            if (const QString n = o.value("name").toString(); !n.isEmpty()) {
                names << n;
                list << o;
            }
        }
        m_sessions = names;
        m_sessionList = list;
        emit sessionsChanged();
    });
}

void OvcpClient::refreshTracks() {
    if (m_tracksAsking)
        return;
    // learnTracks takes the list as the reply passes by; this only notes that it came
    m_tracksAsking = !request("STREAMING TRACKS", [this](const OvcpMessage &) { m_tracksAsking = false; }).isEmpty();
}

void OvcpClient::learnTracks(const OvcpMessage &m) {
    if (!m.ok() || (m.name != "STREAMING" && m.name != "CINF"))
        return;
    QList<QJsonObject> found;
    if (m.code == 200) {
        // STREAMING TRACKS: one track a line
        for (const QString &l : m.body)
            found << QJsonDocument::fromJson(l.toUtf8()).object();
    } else if (m.code == 201 && !m.body.isEmpty()) {
        const QJsonDocument d = QJsonDocument::fromJson(m.body.first().toUtf8());
        if (d.isArray()) // STREAMING LINK
            for (const QJsonValue &v : d.array()) {
                if (v.toObject().contains("by"))
                    return; // STREAMING FIND: only suggestions
                found << v.toObject();
            }
        else if (m.name == "CINF")
            found << d.object();
    }
    bool changed = false;
    for (const QJsonObject &o : found) {
        const Track t{o.value("clip").toString(),      o.value("title").toString(), o.value("artist").toString(),
                      o.value("length").toInteger(), o.value("art").toString(),   o.value("added").toInteger(), o.value("away").toBool()};
        if (t.clip.isEmpty() || t.title.isEmpty())
            continue;
        const auto it = m_tracks.constFind(t.clip);
        if (it == m_tracks.cend() || it->title != t.title || it->artist != t.artist || it->length != t.length || it->art != t.art || (t.added && it->added != t.added) || (m.code == 200 && it->away != t.away)) {
            m_tracks.insert(t.clip, t);
            changed = true;
        }
    }
    if (changed) {
        ++m_tracksRev;
        emit tracksChanged();
    }
}

void OvcpClient::noteClips(const QJsonObject &body) {
    QStringList clips{body.value("clip").toString()};
    for (const char *list : {"waiting", "played"})
        for (const QJsonValue &v : body.value(QLatin1String(list)).toArray())
            clips << v.toObject().value("clip").toString();
    bool ask = false;
    for (const QString &c : clips)
        if (isStreaming(c) && !m_tracks.contains(c) && !m_asked.contains(c)) {
            m_asked.insert(c);
            ask = true;
        }
    if (ask)
        refreshTracks();
}

QList<OvcpClient::Track> OvcpClient::tracks() const {
    QList<Track> out = m_tracks.values();
    std::sort(out.begin(), out.end(), [](const Track &a, const Track &b) {
        const int t = a.title.compare(b.title, Qt::CaseInsensitive);
        return t != 0 ? t < 0 : a.clip < b.clip;
    });
    return out;
}

QStringList OvcpClient::trackClips() const {
    QStringList out;
    for (const Track &t : tracks())
        out << t.clip;
    return out;
}

QList<OvcpClient::Lane> OvcpClient::lanes() const {
    QList<Lane> out;
    const QJsonObject chans = m_state["channels"].toObject();
    QStringList cs = chans.keys();
    std::sort(cs.begin(), cs.end(), [](const QString &a, const QString &b) { return a.toInt() < b.toInt(); });
    for (const QString &c : cs) {
        const QJsonObject layers = chans[c].toObject()["layers"].toObject();
        QStringList ls = layers.keys();
        std::sort(ls.begin(), ls.end(), [](const QString &a, const QString &b) { return a.toInt() < b.toInt(); });
        for (const QString &l : ls)
            out << Lane{c + "-" + l, layers[l].toObject().value("name").toString()};
    }
    return out;
}

QStringList OvcpClient::channels() const {
    QStringList cs = m_state["channels"].toObject().keys();
    std::sort(cs.begin(), cs.end(), [](const QString &a, const QString &b) { return a.toInt() < b.toInt(); });
    return cs;
}

QList<QPair<QString, QString>> OvcpClient::matchEvents() const {
    QList<QPair<QString, QString>> out;
    for (const QJsonValue &e : m_state["match"].toObject()["events"].toArray())
        out << qMakePair(e.toObject().value("id").toString(), e.toObject().value("type").toString());
    return out;
}

QString OvcpClient::trackArt(const QString &clip) const {
    return m_clipLen.contains(clip) && !isStreaming(clip) ? "clip:" + clip : m_tracks.value(clip).art;
}
