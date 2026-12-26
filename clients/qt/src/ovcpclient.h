#pragma once
// The desktop app's one OVCP connection (DC-16): ovcp/README.md and ovcp/tests/sessions/*.ovcp are the protocol.
// TCP to the OVCP server (5270 by default); HELLO 0.1 with this computer's name, SUBSCRIBE, and a cache of what the
// server says: the state (lanes, match, session), the clips (CLS), the sessions (SESSION LIST) and the titles and
// artists of streaming tracks (STREAMING TRACKS, STREAMING LINK and CINF replies, #42). Every line sent
// carries a REQ id, so each reply finds its command; it reconnects by itself. The OVCP terminal (DC-17) is a view
// onto it: it shows sentLine and received, and sends through request.
// The server closes a connection that is silent for 15 s: a keepalive PING goes every 5 s, and a connection whose
// PING has no reply within 10 s is taken as dead (dropped, connected again, HELLO and SUBSCRIBE again).

#include "util.h"

#include <QHash>
#include <QSet>
#include <QJsonArray>
#include <QJsonObject>
#include <QObject>
#include <QStringList>
#include <QTcpSocket>
#include <QTimer>
#include <QVariantMap>
#include <functional>

/// One message from the server: a reply (with its REQ id when tagged) or an event.
struct OvcpMessage {
    enum Kind { Reply, Event, Stray };
    Kind kind = Stray;
    /// The REQ id of a tagged reply (`RES <id> …`), else empty.
    QString req;
    /// 101, 200, 201, 202, 4xx, 5xx; 0 for a line that is not a reply or an event.
    int code = 0;
    /// The first line without `RES <id>`, such as `201 PING OK` or `101 PLAY`.
    QString head;
    /// The event's name, or the command's in a reply (`PING`); empty for `400 ERROR`.
    QString name;
    /// The lines after the head: the JSON of an event, the one line of a 201, a 200's lines (without the empty end).
    QStringList body;
    /// Why it was refused, as the server's message ID (RP-147); empty from a server that gives words only.
    QString refusal;
    /// The reply to a keepalive PING (the terminal hides those by default).
    bool keepalive = false;

    bool ok() const { return code >= 100 && code < 300; }
    /// The first body line as a JSON object (an event, most 201 replies).
    QJsonObject json() const;
};

Q_DECLARE_METATYPE(OvcpMessage)

/// Lines to messages: 101 and 201 are followed by one line, 400 by the line echoed, 200 by lines up to an empty one.
class OvcpFramer {
public:
    /// Takes one line (without its line end). True when it completed a message, then in `out`.
    bool feed(const QString &line, OvcpMessage *out);
    void reset();

private:
    enum Want { Head, One, List };
    Want m_want = Head;
    OvcpMessage m_cur;
};

class OvcpClient : public QObject {
    Q_OBJECT
    Q_PROPERTY(QString address READ address NOTIFY addressChanged)
    Q_PROPERTY(QString name READ name NOTIFY addressChanged)
    Q_PROPERTY(bool connected READ connected NOTIFY connectedChanged)
    /// What the server lets this computer do (#208): "full", "readonly", "none" (it must be paired first), "" (not said yet).
    Q_PROPERTY(QString access READ access NOTIFY accessChanged)
    /// The server lets it see the list of what was played, and what else is for an admin (#232).
    Q_PROPERTY(bool admin READ admin NOTIFY accessChanged)
    /// This computer has a token for the server at `address`.
    Q_PROPERTY(bool paired READ paired NOTIFY accessChanged)
    /// Why the last PIN was not taken.
    Q_PROPERTY(QString pairError READ pairError NOTIFY accessChanged)
    /// The PIN for another screen, as asked for with askPin(): {pin, minutes}; an empty pin: closed for those minutes.
    Q_PROPERTY(QVariantMap pin READ pin NOTIFY pinChanged)
    Q_PROPERTY(QStringList clips READ clips NOTIFY clipsChanged)
    Q_PROPERTY(QStringList sessions READ sessions NOTIFY sessionsChanged)
    Q_PROPERTY(int tracksRev READ tracksRev NOTIFY tracksChanged)

public:
    static constexpr quint16 DefaultPort = Util::OvcpPort;
    static inline const QString Protocol = QStringLiteral("0.1");
    using Callback = std::function<void(const OvcpMessage &)>;

    explicit OvcpClient(QObject *parent = nullptr);
    ~OvcpClient() override;

    /// The HELLO name of this computer: "desktop-<hostname>", the same at every start.
    static QString defaultName();

    QString address() const { return m_address; }
    /// Connects there (again); ignored when it is not an address.
    void setAddress(const QString &address);
    /// Read the whole state again, such as in another language (DC-110).
    void askState();
    QString name() const { return m_name; }
    void setName(const QString &name);
    bool connected() const { return m_connected; }
    QString access() const { return m_access; }
    bool admin() const { return m_admin; }
    /// The name it was paired under with the server at `address`; empty: it is not.
    QString pairedName() const { return m_pairings.value(m_address).toObject().value("name").toString(); }
    /// Where the server sends sound to desks (/sound, #90), 0: it does not. With the host of the address.
    quint16 soundPort() const { return m_soundPort; }
    QString host() const { return m_host; }
    bool paired() const { return m_pairings.contains(m_address); }
    QString pairError() const { return m_pairError; }
    QVariantMap pin() const { return m_pin; }
    /// The token for the server at `address`, empty without one; for what opens a connection of its own there.
    QString token() const { return m_pairings.value(m_address).toObject().value("token").toString(); }
    /// Where the tokens are kept: address → {name, token}, readable by this user only. Before start().
    void setPairingFile(const QString &path);
    /// Pairs this computer with the PIN the server shows. Spaces in it do not matter.
    Q_INVOKABLE void pair(const QString &pin);
    /// The server forgets this computer, and this computer its token.
    Q_INVOKABLE void unpair();
    /// The PIN for another screen, into `pin`; hidePin() puts it away.
    Q_INVOKABLE void askPin();
    Q_INVOKABLE void hidePin();
    void start();
    void stop();

    /// Sends one line with a new REQ id (or its own `REQ id`); the reply goes to `done`. The id, or empty when not
    /// connected (nothing is sent then).
    QString request(const QString &line, Callback done = {});
    /// Hands what was sent to the system now: for a last command before the connection is closed.
    void flush() { m_socket.flush(); }
    /// The same, from QML and the terminal.
    Q_INVOKABLE QString send(const QString &line) { return request(line); }
    /// The next REQ id: a prefix from the start time, so ids are not reused after a restart (the server remembers
    /// replies by name for 60 s and would answer a reused id without running the command).
    QString nextReq();
    /// The keepalive: a PING every `everyMs`, and the connection dropped when one has no reply within `deadMs`.
    void setKeepalive(int everyMs, int deadMs);
    /// Asks for what the channels sound like (`spectrum`), on this connection and those after it.
    void listen();

    /// The state from SUBSCRIBE, kept up to date by the events (without seq and rev).
    QJsonObject state() const { return m_state; }
    QStringList clips() const { return m_clips; }
    /// The venues' songs that are not in the music folder (#178): `venue:…`.
    QStringList venueClips() const { return m_venueClips; }
    static bool isVenue(const QString &clip) { return clip.startsWith("venue:"); }
    /// A clip's length in ms from CLS (or, for a streaming track, from what the server said of it), 0 when unknown.
    qint64 clipLength(const QString &clip) const { return m_clipLen.contains(clip) ? m_clipLen.value(clip) : isVenue(clip) ? m_facts.value(clip).length : m_tracks.value(clip).length; }
    /// A streaming track's title and artist when known (else an empty title).
    /// The streaming tracks known, in order of title.
    QStringList trackClips() const;
    QString trackTitle(const QString &clip) const { return isVenue(clip) ? m_facts.value(clip).title : m_tracks.value(clip).title; }
    QString trackArtist(const QString &clip) const { return isVenue(clip) ? m_facts.value(clip).artist : m_tracks.value(clip).artist; }
    /// A song's cover address: a streaming track's when the server gave one (#82); for a file `clip:<clip>`, which
    /// Covers asks the server for. Else empty.
    Q_INVOKABLE QString trackArt(const QString &clip) const;
    /// Goes up whenever titles or covers are learned, for bindings that use trackArt().
    int tracksRev() const { return m_tracksRev; }
    QStringList sessions() const { return m_sessions; }
    /// SESSION LIST as the server gave it, newest first: {name, saved, game, score, home, away, songs, lanes}.
    QJsonArray sessionList() const { return m_sessionList; }

    struct Lane {
        QString address;
        QString name;
    };
    /// A clip's title and artist, as the server gave them (STREAMING TRACKS, STREAMING LINK, CINF).
    struct Track {
        QString clip;
        QString title;
        QString artist;
        qint64 length = 0;
        QString art;
        qint64 added = 0;
        bool away = false;
    };
    /// What the server knows of a file (MEDIA LIST, #134); a Spotify track has only `added`.
    struct Facts {
        QString title, artist, style;
        int tempo = 0;
        qint64 added = 0;
        /// Not at the venue planned for (#178).
        bool away = false;
        /// The Spotify track confirmed for it, and for a venue's song its length.
        QString spotify = {};
        qint64 length = 0;
        /// Planned at home with a version of another length: its points are to be checked (#179).
        bool check = false;
    };
    Facts facts(const QString &clip) const {
        if (const auto t = m_tracks.constFind(clip); t != m_tracks.cend() && clip.startsWith("spotify:"))
            return {t->title, t->artist, {}, 0, t->added, t->away};
        return m_facts.value(clip);
    }
    /// Every clip whose title is known, by title.
    QList<Track> tracks() const;
    /// Learn titles from a reply: `201 STREAMING` with a link's tracks, `201 CINF`, `200 STREAMING` (the list).
    void learnTracks(const OvcpMessage &m);

    /// Every lane, in channel and layer order.
    QList<Lane> lanes() const;
    QStringList channels() const;
    /// The venue has headphones, the PFL bus (#215).
    bool hasPfl() const { return m_state.contains("pfl"); }
    /// The match's events, oldest first: id and type.
    QList<QPair<QString, QString>> matchEvents() const;

signals:
    void addressChanged();
    void connectedChanged();
    void accessChanged();
    void pinChanged();
    void stateChanged();
    void clipsChanged();
    void sessionsChanged();
    void tracksChanged();
    /// Styles, tempos and the like of the files are known, or news; tempos being measured come together, once a second.
    void factsChanged();
    /// A line written, without its REQ tag; `req` is the tag's id; `keepalive` for the keepalive PING.
    void sentLine(const QString &line, const QString &req, bool keepalive);
    /// A whole message read.
    void received(const OvcpMessage &message);
    /// Something about the connection, in words: connecting, connected, lost.
    void notice(const QString &text);
    void event(const QString &name, const QJsonObject &body);
    /// What a channel sounds like now (topic SPECTRUM): band levels 0 to 99, 25 times a second. Not among the events.
    void spectrum(int channel, const QList<int> &bands);
    /// How loud a channel is (#109): short-term LUFS and the peak in dBFS, NaN when nothing measured sounds.
    void loudness(int channel, double lufs, double peak);
    /// The SUBSCRIBE reply's state (without seq and rev): after every (re)connect.
    void subscribed(const QJsonObject &state);

private:
    void open();
    void onConnected();
    void hello();
    void begin();

    void setAccess(const QString &access, const QString &error = {});
    void setAdmin(bool on);
    void setPairing(const QString &name, const QString &token);
    /// Close the connection, with what was sent last on its way.
    void leave();
    void onLost();
    void onReadyRead();
    void handle(OvcpMessage m);
    void applyEvent(const QString &name, QJsonObject body);
    void refreshClips();
    void refreshFacts();
    void refreshSessions();
    void refreshTracks();
    /// Ask for the tracks again when an event names a streaming track not known yet (once per track).
    void noteClips(const QJsonObject &body);
    void setOfLane(const QString &layer, const QString &key, const QJsonValue &v);
    void keepalive();
    QString send(const QString &line, Callback done, bool keepalive);

    QTcpSocket m_socket;
    QTimer m_retry;
    QTimer m_ping;
    int m_deadMs = 10000;
    /// The keepalive PING waiting for its reply, and since when.
    QString m_pingReq;
    qint64 m_pingSent = 0;
    int m_backoff = 500;
    bool m_running = false;
    bool m_listen = false;
    bool m_connected = false;
    QString m_address, m_host, m_name;
    QString m_access, m_pairError;
    bool m_admin = false;
    quint16 m_soundPort = 0;
    bool m_begun = false; // SUBSCRIBE is sent on this connection
    QVariantMap m_pin;
    QString m_pairFile;
    QJsonObject m_pairings;
    quint16 m_port = DefaultPort;
    OvcpFramer m_framer;
    QString m_reqPrefix;
    quint64 m_reqCount = 0;
    QHash<QString, Callback> m_pending;
    QJsonObject m_state;
    QStringList m_clips, m_venueClips, m_sessions;
    QJsonArray m_sessionList;
    QHash<QString, qint64> m_clipLen;
    QHash<QString, Track> m_tracks;
    QHash<QString, Facts> m_facts;
    QTimer m_factsSoon, m_more;
    int m_tracksRev = 0;
    /// Streaming tracks an event named before they were known: asked about once.
    QSet<QString> m_asked;
    bool m_tracksAsking = false;
};
