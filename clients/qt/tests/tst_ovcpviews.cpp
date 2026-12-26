// The other views on OVCP (#23) and Game type (#49, #65, #88) against a fake OVCP server: what Planning, Tracks,
// Sessions and Settings show from the server's state, and what their presses send.
#include "ovcpclient.h"
#include "ovcpgame.h"
#include "ovcpgametypes.h"
#include "ovcpvenues.h"
#include "ovcpviews.h"
#include "controls.h"
#include "settings.h"
#include "util.h"

#include <QDir>
#include <QFile>
#include <QJsonArray>
#include <QJsonDocument>
#include <QSettings>
#include <QSignalSpy>
#include <QTcpServer>
#include <QTcpSocket>
#include <QTemporaryDir>
#include <QTest>

// invented names only
static const char *Channels = R"({
 "1":{"duck":1.0,"output":{"state":"ok","error":null},"layers":{
   "20":{"name":"Break music","auto":true,"color":"#a99cf0","icon":"pause","foreground":null,"suspended":null,"background":{"clip":"pause/breathe"},
         "waiting":[{"clip":"pause/organ"},{"clip":"pause/skate"},{"clip":"spotify:track:abc"}],"played":[{"clip":"pause/intro"}],"starts":{"pause/breathe":12000},"ends":{"pause/breathe":150000}},
   "60":{"name":"Home goal","foreground":{"clip":"goals/rock-the-rink","position":86000,"length":198000,"paused":false},"suspended":null,"background":null,"waiting":[],"played":[]}}},
 "2":{"duck":1.0,"output":{"state":"ok","error":null},"layers":{
   "20":{"name":"Goal horn","foreground":null,"suspended":null,"background":{"clip":"sfx/goal-horn"},"waiting":[],"played":[]}}}})";

class FakeServer : public QObject {
public:
    QTcpServer server;
    QList<QTcpSocket *> sockets;
    QStringList lines;
    QJsonObject channels = QJsonDocument::fromJson(Channels).object();
    QString session = R"({"name":"Saturday","modified":false})";
    QJsonObject headphones; // as the state has them; empty: none
    bool gamesRefused = false;
    bool stillReading = false;
    QByteArray venueSong; // a venue's song in MEDIA LIST
    FakeServer() {
        connect(&server, &QTcpServer::newConnection, this, [this] {
            while (QTcpSocket *s = server.nextPendingConnection()) {
                sockets << s;
                connect(s, &QTcpSocket::readyRead, this, [this, s] {
                    while (s->canReadLine())
                        come(s, QString::fromUtf8(s->readLine()).trimmed());
                });
            }
        });
        server.listen(QHostAddress::LocalHost);
    }
    ~FakeServer() override {
        for (QTcpSocket *s : std::exchange(sockets, {})) {
            s->disconnect(this);
            s->abort();
            delete s;
        }
    }
    // a slow server: from the `slowFrom`th LOADBG on nothing is answered until `goOn` (0: never slow)
    int slowFrom = 0, loads = 0;
    QList<std::pair<QTcpSocket *, QString>> waiting;
    void come(QTcpSocket *s, const QString &line) {
        const QString cmd = line.section(' ', 2);
        if (!waiting.isEmpty() || (cmd.startsWith("LOADBG ") && slowFrom && ++loads == slowFrom)) {
            waiting << std::pair(s, line);
            return;
        }
        if (slowFrom && cmd.startsWith("LOADBG 2-20 ")) { // the part, into the state
            const QStringList w = cmd.split(' ');
            QJsonObject song{{"clip", w[2]}};
            if (const qsizetype i = w.indexOf("SEEK"), n = w.indexOf("LENGTH"); i > 0 && n > 0) {
                song["seek"] = w[i + 1].toInt();
                song["end"] = w[i + 1].toInt() + w[n + 1].toInt();
            }
            QJsonObject ch = channels["2"].toObject(), layers = ch["layers"].toObject(), l = layers["20"].toObject();
            l["background"] = song;
            layers["20"] = l;
            ch["layers"] = layers;
            channels["2"] = ch;
        }
        answer(s, line);
    }
    void goOn() {
        slowFrom = 1000; // the state still follows
        for (const auto &[s, line] : std::exchange(waiting, {}))
            come(s, line);
    }
    QString address() const { return QString("127.0.0.1:%1").arg(server.serverPort()); }
    QStringList commands() const {
        QStringList out;
        for (const QString &l : lines)
            out << (l.startsWith("REQ ") ? l.section(' ', 2) : l);
        return out;
    }
    void answer(QTcpSocket *s, const QString &line) {
        lines << line;
        const QString req = line.section(' ', 1, 1), cmd = line.section(' ', 2);
        const QString res = "RES " + req + " ";
        const QString name = cmd.section(' ', 0, 0);
        const QString chans = QJsonDocument(headphones.isEmpty() ? QJsonObject{{"channels", channels}} : QJsonObject{{"channels", channels}, {"pfl", headphones}}).toJson(QJsonDocument::Compact);
        QString out;
        if (name == "HELLO")
            out = res + "201 HELLO OK\r\n{\"server\":\"OV DJ 0.1\",\"protocol\":\"0.1\",\"access\":\"full\"}\r\n";
        else if (name == "SUBSCRIBE")
            out = res + "201 SUBSCRIBE OK\r\n" + chans.chopped(1) + ",\"seq\":0,\"rev\":1,\"session\":" + session +
                  ",\"match\":{\"home\":{\"name\":\"Norrtuna HC\",\"code\":\"NOR\"},\"away\":null,\"score\":{\"home\":2,\"away\":1},\"period\":2},"
                  "\"streaming\":{\"spotify\":{\"service\":\"spotify\",\"state\":\"out\"}}}\r\n";
        else if (name == "INFO")
            out = res + "201 INFO OK\r\n" + chans + "\r\n";
        else if (name == "CLS")
            out = res + "200 CLS OK\r\ngoals/rock-the-rink 198000\r\npause/breathe 180000\r\n\"own/Lioness – Lejoninnorna\" 208800\r\nown/horn 60000\r\n\r\n";
        else if (cmd == "STREAMING TRACKS")
            out = res + "200 STREAMING OK\r\n{\"clip\":\"spotify:track:abc\",\"title\":\"Skate On\",\"artist\":\"The Blades\",\"length\":200000}\r\n\r\n";
        else if (cmd == "MEDIA LIST")
            out = res + "200 MEDIA OK\r\n"
                        "{\"clip\":\"goals/rock-the-rink\",\"title\":\"Rock the Rink\",\"artist\":\"The Zambonis\",\"length\":198000,\"style\":\"Rock\",\"tempo\":142,\"added\":300}\r\n"
                        "{\"clip\":\"own/horn\",\"title\":\"horn\",\"artist\":null,\"length\":60000,\"style\":\"rock\",\"tempo\":96,\"added\":100}\r\n"
                        "{\"clip\":\"pause/breathe\",\"title\":\"breathe\",\"artist\":null,\"length\":200000,\"style\":\"Electronic\",\"added\":200,\"away\":true}\r\n" + venueSong + "\r\n";
        else if (cmd.startsWith("STREAMING FIND"))
            out = res + "201 STREAMING OK\r\n[{\"clip\":\"spotify:track:v1\",\"title\":\"Horn\",\"artist\":\"The Rink\",\"length\":8200,\"by\":\"isrc\",\"longer\":200}]\r\n";
        else if (cmd.startsWith("MEDIA EXPORT"))
            out = res + (stillReading ? QString("503 MEDIA FAILED\r\n")
                                      : "201 MEDIA OK\r\n{\"format\":\"ovdj-songs\",\"version\":1,\"venue\":" + cmd.section(' ', 2) +
                                            ",\"made\":1766400000,\"songs\":[{\"clip\":\"goals/a\",\"title\":\"Å\",\"length\":1000,\"mark\":\"m1\"}]}\r\n");
        else if (cmd == "SESSION LIST")
            out = res + "200 SESSION OK\r\n{\"name\":\"Saturday\",\"saved\":1766230000,\"game\":\"1198283\",\"score\":{\"home\":2,\"away\":1},"
                        "\"home\":{\"name\":\"Norrtuna HC\",\"code\":\"NOR\"},\"away\":null,\"songs\":12,\"lanes\":7}\r\n"
                        "{\"name\":\"Final 3\",\"saved\":1766130000,\"game\":null,\"score\":{\"home\":0,\"away\":0}}\r\n\r\n";
        else if ((cmd.startsWith("SESSION SAVE \"Final 3\"") && !cmd.endsWith("OVERWRITE")) || cmd == "SESSION SAVE ..." || cmd == "SESSION SAVE Norrby")
            out = res + "403 SESSION ERROR\r\n";
        else if (cmd.startsWith("STREAMING LINK"))
            out = res + "201 STREAMING OK\r\n[{\"clip\":\"spotify:track:t1\",\"title\":\"One\",\"artist\":\"A\",\"length\":1000},{\"clip\":\"spotify:track:t2\",\"title\":\"Two\",\"artist\":\"A\",\"length\":1000}]\r\n";
        else if (cmd == "STREAMING SPOTIFY LOGIN")
            out = res + "201 STREAMING OK\r\nhttps://accounts.example/authorize?x=1\r\n";
        else if (cmd.startsWith("GAMETYPE CHECK"))
            out = res + "201 GAMETYPE OK\r\n{\"name\":\"Normal match\",\"description\":\"An example\",\"added\":[],\"replaced\":[],\"removed\":[{\"lane\":\"1-60\",\"name\":\"Home goal\"}],"
                        "\"missing\":[{\"lane\":\"1-20\",\"clip\":\"pause/organ-loop\"}],\"playing\":[]}\r\n";
        else if (cmd.startsWith("GAMETYPE LOAD"))
            out = res + "201 GAMETYPE OK\r\n{\"name\":\"" + QJsonDocument::fromJson(cmd.section(' ', 2).toUtf8())["name"].toString() + "\",\"lanes\":9,\"missing\":[{\"lane\":\"1-20\",\"clip\":\"pause/organ-loop\"}]}\r\n";
        else if (cmd.startsWith("GAMETYPE GET"))
            out = res + "201 GAMETYPE OK\r\n{\"format\":\"rinkdj-game-type\",\"version\":1,\"name\":\"Saturday\",\"lanes\":[{\"lane\":\"1-20\",\"name\":\"Break music\"}]}\r\n";
        else if (cmd == "MATCH GAMES")
            out = res + (gamesRefused ? QString("501 MATCH FAILED\r\n")
                                      : QString("201 MATCH OK\r\n[{\"id\":\"1195846\",\"time\":\"10:30\",\"home\":\"Testby HC\",\"away\":\"Provstads IF\","
                                                "\"league\":\"U14 Grupp B\",\"arena\":\"Testhallen\",\"status\":\"later\"}]\r\n"));
        else if (cmd.startsWith("GAIN locked/"))
            out = res + "403 GAIN ERROR\r\n";
        else if (cmd.startsWith("PLAY PFL spotify:"))
            out = res + "403 PLAY ERROR\r\n";
        else if (name == "PING")
            out = res + "201 PING OK\r\nPONG\r\n";
        else
            out = res + "202 " + name + " OK\r\n";
        s->write(out.toUtf8());
    }
};

class TestOvcpViews : public QObject {
    Q_OBJECT
    QTemporaryDir dir;
    FakeServer *fake = nullptr;
    OvcpClient *client = nullptr;
    OvcpGame *game = nullptr;
    OvcpViews *views = nullptr;
    OvcpGameTypes *types = nullptr;

    bool gotCommand(const QString &c, int ms = 2000) {
        return QTest::qWaitFor([&] { return fake->commands().contains(c); }, ms);
    }
    QVariantMap laneOf(const QString &addr) {
        for (const QVariant &v : views->lanes())
            if (v.toMap().value("addr") == addr)
                return v.toMap();
        return {};
    }

    QString presets() const { return dir.path() + "/presets"; }
    QString writeFile(const QString &name, const QByteArray &text) {
        QDir().mkpath(presets());
        QFile f(presets() + "/" + name);
        return f.open(QIODevice::WriteOnly) && f.write(text) == text.size() ? f.fileName() : QString();
    }
    QJsonObject readFile(const QString &path) {
        QFile f(path);
        return f.open(QIODevice::ReadOnly) ? QJsonDocument::fromJson(f.readAll()).object() : QJsonObject();
    }
    QStringList addrs() const {
        QStringList out;
        for (const OvcpGame::LaneAt &l : game->orderedLanes())
            out << l.addr;
        return out;
    }
    void push(const QString &name, const QString &json) {
        for (QTcpSocket *s : fake->sockets)
            s->write(QString("101 %1\r\n%2\r\n").arg(name, json).toUtf8());
    }

private slots:
    void initTestCase() { QSettings::setPath(QSettings::IniFormat, QSettings::UserScope, dir.path()); }
    void init() {
        QFile::remove(dir.path() + "/ovdj-desktop/desktop.ini");
        QDir(presets()).removeRecursively();
        qputenv("OVDJ_PRESETS", presets().toUtf8());
        fake = new FakeServer;
        client = new OvcpClient;
        client->setName("desktop-test");
        client->setAddress(fake->address());
        game = new OvcpGame(client);
        views = new OvcpViews(client, game);
        types = new OvcpGameTypes(client, game);
        client->start();
        QVERIFY(QTest::qWaitFor([&] { return game->up() && views->lanes().size() == 3 && views->sessions().size() == 2; }, 3000));
    }
    void cleanup() {
        delete types;
        delete views;
        delete game;
        delete client;
        delete fake;
    }

    // an edit made before the undo is answered made the client forget all that was done (#342)
    void anEditBeforeTheUndoIsAnswered() {
        const auto end = [&] { return fake->channels["2"].toObject()["layers"].toObject()["20"].toObject()["background"].toObject()["end"].toInt(); };
        fake->slowFrom = 2;
        views->setPart("2-20", 1, 0, 10);
        QTRY_COMPARE(views->undoes(), QString("Trim"));
        QCOMPARE(end(), 10000);
        views->undo();
        QTRY_COMPARE(fake->waiting.size(), 2); // the undo, and how the lane is after it
        views->setPart("2-20", 1, 0, 20);
        QTRY_VERIFY(fake->waiting.size() >= 5);
        fake->goOn();
        QTRY_COMPARE(end(), 20000);
        QTRY_COMPARE(views->undoes(), QString("Trim"));
        views->undo();
        QTRY_COMPARE(end(), 0); // as it was after the first undo
        QTRY_COMPARE(views->undoes(), QString());
        QCOMPARE(views->redoes(), QString("Trim"));
    }

    // what the headphones play, as the server tells it
    void phones(const QString &clip = {}, qint64 position = 0) {
        QJsonObject lane{{"name", "Headphones"}, {"foreground", QJsonValue::Null}, {"suspended", QJsonValue::Null}, {"background", QJsonValue::Null}, {"waiting", QJsonArray()}, {"played", QJsonArray()}};
        if (!clip.isEmpty())
            lane["foreground"] = QJsonObject{{"clip", clip}, {"position", position}, {"length", 180000}, {"paused", false}, {"preview", true}};
        fake->headphones = {{"output", QJsonObject{{"state", "ok"}}}, {"player", lane}};
        push("LANE", R"({"seq":1,"layer":"1-20"})"); // the lanes are read again
    }
    QStringList after(const std::function<void()> &press, int n) {
        const qsizetype from = fake->commands().size();
        press();
        QStringList got;
        (void)QTest::qWaitFor([&] {
            got = fake->commands().mid(from).filter("PFL");
            return got.size() >= n;
        }, 2000);
        return got;
    }

    /// DC-102 (#218): what the server warns of stays until it is closed.
    void theServersWarnings() {
        push("WARNING", R"({"seq":4,"message":"Break music stopped: none of its songs can be played"})");
        QTRY_COMPARE(game->warning(), "Break music stopped: none of its songs can be played");
        game->closeWarning();
        QVERIFY(game->warning().isEmpty());
        push("LANE", R"({"seq":5,"layer":"1-20"})"); // the state is read again
        QTest::qWait(300);
        QVERIFY(game->warning().isEmpty());
        push("WARNING", R"({"seq":6,"message":"Break music stopped: none of its songs can be played"})"); // it did so again
        QTRY_VERIFY(!game->warning().isEmpty());
        game->closeWarning();
    }

    /// DC-86: with headphones all listening is theirs, and no command goes to a lane of the arena.
    void listeningInTheHeadphones() {
        QVERIFY(game->headphones().isEmpty());
        game->hearPad("1-20"); // none: nothing is sent
        phones();
        QTRY_COMPARE(game->headphones().value("lane").toString(), QString("PFL"));
        QCOMPARE(game->channels().keys(), QStringList({"1", "2"})); // no channel of the arena
        QCOMPARE(views->lanes().size(), 3);

        // Break music plays on by itself: what follows is heard too, up to the one on Spotify (#227)
        QCOMPARE(after([&] { game->hearPad("1-20"); }, 5), QStringList({"CLEAR PFL", "LOADBG PFL pause/breathe SEEK 12000 LENGTH 138000", "LOADBG PFL pause/organ SEEK 0 AUTO MIX 0",
                                                                        "LOADBG PFL pause/skate SEEK 0 AUTO MIX 0", "PLAY PFL"}));
        phones("pause/breathe", 20000);
        QTRY_COMPARE(game->headphones().value("from").toString(), QString("1-20"));
        QTRY_COMPARE(laneOf("1-20").value("preview").toString(), QString("pause/breathe"));
        QVERIFY(!laneOf("1-20").value("sounds").toBool()); // nothing for the arena
        const double at = views->playhead("1-20", "pause/breathe");
        QVERIFY2(at >= 20 && at < 25, qPrintable(QString::number(at)));
        // again: silence, and so is Stop on the Set list
        QCOMPARE(after([&] { game->hearPad("1-20"); }, 1), QStringList({"CLEAR PFL"}));
        QCOMPARE(after([&] { game->hearPad("1-20"); }, 5).size(), 5);
        QCOMPARE(after([&] { views->stopPreview("1-20"); }, 1), QStringList({"CLEAR PFL"}));

        // the Set list's Play while the headphones button is on (#215), and Media's always
        game->setListening(true);
        QVERIFY(game->listening());
        QCOMPARE(after([&] { views->listen("1-20", 3, 4.5); }, 4), QStringList({"CLEAR PFL", "LOADBG PFL pause/organ SEEK 4500", "LOADBG PFL pause/skate SEEK 0 AUTO MIX 0", "PLAY PFL"}));
        QCOMPARE(after([&] { views->playFrom("PFL", "own/horn", 2); }, 1), QStringList({"PLAY PFL own/horn SEEK 2000"}));
        // a pad that plays and has nothing after it: that song. A sound effect is no other
        QCOMPARE(after([&] { game->hearPad("1-60"); }, 3)[1], "LOADBG PFL goals/rock-the-rink SEEK 0");
        QCOMPARE(after([&] { game->hearPad("2-20"); }, 3)[1], "LOADBG PFL sfx/goal-horn SEEK 0");

        // a shortcut pressed, by hand or by its F key, and Space: never the arena
        QCOMPARE(after([&] { game->tapPad("2-20"); }, 3)[1], "LOADBG PFL sfx/goal-horn SEEK 0");
        QCOMPARE(after([&] { game->tapPad("1-60"); }, 3)[1], "LOADBG PFL goals/rock-the-rink SEEK 0");
        QCOMPARE(after([&] { game->space(); }, 1).first(), "CLEAR PFL");
        game->setListening(false);

        // the songs of a lane that goes on by itself
        QVERIFY(game->canHearJoin("1-20", 3) && !game->canHearJoin("1-20", 5));
        QCOMPARE(after([&] { game->hearJoin("1-20", 3); }, 4), QStringList({"CLEAR PFL", "LOADBG PFL pause/breathe SEEK 144000 LENGTH 6000", "LOADBG PFL pause/organ SEEK 0 LENGTH 8000 AUTO MIX 0", "PLAY PFL"}));

        // Spotify is busy in the arena: said once, in words
        QSignalSpy said(game, &OvcpGame::toast);
        game->hearSong("spotify:track:abc", 0);
        QTRY_COMPARE(said.size(), 1);
        QVERIFY(said[0][0].toString().contains("Spotify is busy"));
        // what the server tells of their channel makes them no channel of the arena
        push("MIXER", R"({"seq":2,"channel":"PFL","property":"DUCK","level":1.0,"duration":0})");
        push("OUTPUT", R"({"seq":3,"channel":"PFL","state":"ok","error":null})");
        QTest::qWait(150);
        QCOMPARE(game->channels().keys(), QStringList({"1", "2"}));
        for (const QString &c : fake->commands())
            QVERIFY2(!c.startsWith("PLAY 1-") && !c.startsWith("LOADBG 1-") && !c.startsWith("CLEAR 1-") && !c.startsWith("STOP"), qPrintable(c));
    }

    /// DC-86, DC-96: with the button off a press plays for the arena, headphones or not; PFL is the server's to say, and
    /// without headphones there is neither.
    void theHeadphonesButtonAndPfl() {
        game->setListening(true);
        QVERIFY(!game->listening()); // none
        phones();
        QTRY_VERIFY(!game->headphones().isEmpty());
        game->setPfl("1-20", true);
        QVERIFY(gotCommand("MIXER 1-20 PFL ON"));
        push("MIXER", R"({"seq":2,"channel":1,"layer":"1-20","property":"PFL","on":true})");
        QTRY_COMPARE(game->headphones().value("lanes").toStringList(), QStringList("1-20"));
        push("MIXER", R"({"seq":3,"channel":1,"layer":"1-20","property":"PFL","on":false})");
        QTRY_VERIFY(game->headphones().value("lanes").toStringList().isEmpty());
        // a song in the headphones, the button off: its line moved keeps it there
        game->hearPad("1-20");
        phones("pause/breathe", 20000);
        QTRY_COMPARE(game->headphones().value("from").toString(), QString("1-20"));
        QVERIFY(!game->listening());
        views->listen("1-20", 3, 4.5);
        QVERIFY(gotCommand("LOADBG PFL pause/organ SEEK 4500"));
        QVERIFY(fake->commands().filter("PLAY 1-20").isEmpty());
        phones();
        QTRY_VERIFY(game->headphones().value("clip").toString().isEmpty());
        views->listen("1-20", 3, 4.5);
        QVERIFY(gotCommand("PLAY 1-20 PREVIEW PLAN 3 SEEK 4500")); // the arena hears it (DC-75)
        game->setListening(true);
        QVERIFY(game->listening());
        QSignalSpy said(game, &OvcpGame::toast);
        push("WARNING", R"({"seq":4,"message":"Listening ended: nobody hears the headphones: no output of theirs is there"})");
        QTRY_COMPARE(said.size(), 1); // said, also when nothing was pressed
        QVERIFY(said[0][0].toString().contains("nobody hears the headphones"));
        QVERIFY(game->warning().isEmpty()); // told once is enough
        fake->headphones = {}; // the server came back without
        push("LANE", R"({"seq":4,"layer":"1-20"})");
        QTRY_VERIFY(!game->listening());
    }

    /// DC-89: the headphones' level and the arena in them; a slider that moves sends the last place it had, not every one.
    // DC-125: a fader sends at most every 50 ms and shows where the hand is at once; a server from before has no master and no mute.
    void theMixersFaders() {
        const auto strip = [&](int i) { return game->mixer().value("strips").toList()[i].toMap(); };
        QCOMPARE(game->mixer().value("strips").toList().size(), 2);
        QCOMPARE(strip(0).value("level").toDouble(), 1.0);
        QVERIFY(!strip(0).value("mutes").toBool() && !game->mixer().value("masters").toBool() && !game->mixer().value("muted").toBool());
        const qsizetype from = fake->commands().size();
        for (int i = 100; i >= 40; --i)
            game->setFader(1, i / 100.0);
        QCOMPARE(strip(0).value("level").toDouble(), 0.4);
        QVERIFY(gotCommand("MIXER 1 MASTERVOLUME 0.40"));
        QVERIFY(fake->commands().mid(from).filter("MASTERVOLUME").size() <= 3);
        game->setFader(1, 1.7);
        QVERIFY(gotCommand("MIXER 1 MASTERVOLUME 1.00"));
        push("MIXER", R"({"seq":1,"channel":2,"property":"MUTE","on":true})");
        QTRY_VERIFY(strip(1).value("muted").toBool() && game->mixer().value("muted").toBool());
        push("MIXER", R"({"seq":2,"channel":"MASTER","property":"VOLUME","level":0.5,"duration":0})");
        QTRY_COMPARE(game->mixer().value("master").toDouble(), 0.5);
        QCOMPARE(game->mixer().value("strips").toList().size(), 2); // it is no channel
        game->setFader(0, 0.25);
        QVERIFY(gotCommand("MIXER MASTER VOLUME 0.25"));
        game->setMute(2, false);
        QVERIFY(gotCommand("MIXER 2 MUTE OFF"));
    }

    void theHeadphonesSound() {
        phones();
        QTRY_VERIFY(!game->headphones().isEmpty());
        QCOMPARE(game->headphones().value("level").toDouble(), 1.0);
        QCOMPARE(game->headphones().value("blend").toDouble(), 0.0);
        const qsizetype from = fake->commands().size();
        for (int i = 1; i <= 40; ++i)
            game->setEarBlend(i / 100.0);
        QCOMPARE(game->headphones().value("blend").toDouble(), 0.4); // at once, before the server has said it
        QVERIFY(gotCommand("MIXER PFL BLEND 0.40"));
        QVERIFY(fake->commands().mid(from).filter("BLEND").size() <= 3);
        game->setEarLevel(1.7);
        QVERIFY(gotCommand("MIXER PFL MASTERVOLUME 1.00"));
        // from then on what the server says
        QTRY_COMPARE(game->headphones().value("blend").toDouble(), 0.0);
    }

    /// DC-87: two songs, or two places in one, one after the other in the headphones; the one kept gets its in point there.
    void choosingBetweenTwo() {
        phones();
        QTRY_VERIFY(!game->headphones().isEmpty());
        views->abSwitch(); // nothing to choose between
        QCOMPARE(views->abKeep(), QString());
        views->abSet("a", "own/horn", 2);
        views->abSwitch();
        QCOMPARE(views->ab().value("on").toString(), QString());
        views->abSet("b", "goals/rock-the-rink", 30.5);
        QCOMPARE(after([&] { views->abSwitch(); }, 1), QStringList({"PLAY PFL own/horn SEEK 2000"}));
        QCOMPARE(after([&] { views->abSwitch(); }, 1), QStringList({"PLAY PFL goals/rock-the-rink SEEK 30500"}));
        QCOMPARE(views->ab().value("on").toString(), QString("b"));
        QCOMPARE(views->abKeep(), QString("goals/rock-the-rink"));
        QVERIFY(gotCommand("POINTS goals/rock-the-rink IN 30500"));
        QVERIFY(gotCommand("CLEAR PFL"));
        QVERIFY(views->ab().value("a").toMap().isEmpty() && views->ab().value("on").toString().isEmpty());
    }

    void lanesAsInGameShowsThem() {
        QStringList names;
        for (const QVariant &v : views->lanes())
            names << v.toMap().value("name").toString();
        // the slot pads, the highest layer first; the sound effects last
        QCOMPARE(names, QStringList({"Home goal", "Break music", "Goal horn"}));
        const QVariantMap brk = laneOf("1-20");
        QCOMPARE(brk.value("color").toString(), "#a99cf0");
        QCOMPARE(brk.value("icon").toString(), "pause");
        QVERIFY(brk.value("auto").toBool());
        QCOMPARE(brk.value("played").toInt(), 1);
        QCOMPARE(brk.value("total").toInt(), 5);
        const QVariantList songs = brk.value("songs").toList();
        QCOMPARE(songs[0].toMap().value("st").toString(), "x");
        QCOMPARE(songs[1].toMap().value("title").toString(), "Breathe");
        QCOMPARE(songs[1].toMap().value("st").toString(), "n");
        QCOMPARE(songs[1].toMap().value("start").toDouble(), 12.0);
        QCOMPARE(songs[1].toMap().value("end").toDouble(), 150.0);
        QCOMPARE(songs[2].toMap().value("end").toDouble(), 0.0);
        QCOMPARE(songs[1].toMap().value("length").toDouble(), 180.0);
        QVERIFY(QTest::qWaitFor([&] { return laneOf("1-20").value("songs").toList()[4].toMap().value("title") == "Skate On"; }, 2000));
        QCOMPARE(laneOf("1-20").value("songs").toList()[4].toMap().value("artist").toString(), "The Blades");
        QCOMPARE(laneOf("1-20").value("songs").toList()[4].toMap().value("src").toString(), "spotify");
        // the groups (#264)
        QCOMPARE(views->groups().size(), 2);
        QCOMPARE(views->groups()[0].toMap().value("lanes").toStringList(), QStringList({"1-60", "1-20"}));
        QCOMPARE(views->groups()[1].toMap().value("name").toString(), "Bus 2");
        QVERIFY(views->playing());
        QCOMPARE(views->session().value("name").toString(), "Saturday");
        QCOMPARE(views->teams().value("home").toString(), "Norrtuna HC");
        QCOMPARE(views->spotify().value("state").toString(), "out");
        QCOMPARE(views->sessions()[0].toMap().value("game").toString(), "1198283");
        QCOMPARE(views->sessions()[1].toMap().value("game").toString(), "");
        // the teams shown when it was saved, and its songs (#77); an older server says neither
        QCOMPARE(views->sessions()[0].toMap().value("homeTeam").toString(), "Norrtuna HC");
        QCOMPARE(views->sessions()[0].toMap().value("awayTeam").toString(), "");
        QCOMPARE(views->sessions()[0].toMap().value("songs").toInt(), 12);
        QCOMPARE(views->sessions()[1].toMap().value("songs").toInt(), -1);
    }

    // Requirements: DC-60. A mix is moved, cued again and taken off as one.
    void aMixMovesAsOne() {
        const char *lane = R"({"name":"Home goal","played":[{"clip":"goals/b","auto":true,"mix":1000,"seek":0,"end":5000},{"clip":"goals/a","seek":1000,"end":9000}],)"
                             R"("background":{"clip":"goals/a","seek":0},"waiting":[{"clip":"goals/b","auto":true,"seek":0},{"clip":"goals/c","seek":0}]})";
        // the server has it so when the app comes back
        QJsonObject ch = fake->channels["1"].toObject(), layers = ch["layers"].toObject();
        layers["60"] = QJsonDocument::fromJson(lane).object();
        ch["layers"] = layers;
        fake->channels["1"] = ch;
        for (QTcpSocket *k : fake->sockets)
            k->disconnectFromHost();
        QVERIFY(QTest::qWaitFor([&] { return laneOf("1-60").value("mixes").toList().size() == 3; }, 6000));
        const QVariantList m = laneOf("1-60").value("mixes").toList();
        QCOMPARE(m[1].toMap().value("name").toString(), QStringLiteral("A → B"));
        QCOMPARE(m[1].toMap().value("st").toString(), "n");
        QCOMPARE(m[1].toMap().value("songs").toList().size(), 2);
        const auto does = [&](auto what) {
            const qsizetype n = views->sent.size();
            what();
            return views->sent.mid(n).join(" | ");
        };
        // a click: the order stays
        QCOMPARE(does([&] { views->makeMixNext("1-60", 2); }), "CUE 1-60 5");
        QCOMPARE(does([&] { views->makeMixNext("1-60", 0); }), "CUE 1-60 1");
        QCOMPARE(does([&] { views->makeMixNext("1-60", 1); }), ""); // next already
        QCOMPARE(does([&] { views->moveMix("1-60", 1, "1-60", 3); }), "MOVE 1-60 PLAN 3 4 COUNT 2");
        QCOMPARE(does([&] { views->moveMix("1-60", 1, "1-20", 99); }), "MOVE 1-60 PLAN 3 6 COUNT 2 TO 1-20");
        QCOMPARE(does([&] { views->removeMix("1-60", 1); }), "CLEAR 1-60 PLAN 3 COUNT 2");
        // one that has played is as any other
        QCOMPARE(does([&] { views->removeMix("1-60", 0); }), "CLEAR 1-60 PLAN 1 COUNT 2");
        QCOMPARE(does([&] { views->moveMix("1-60", 0, "1-60", 3); }), "MOVE 1-60 PLAN 1 4 COUNT 2");
        QCOMPARE(does([&] { views->moveMix("1-60", 2, "1-60", 0); }), "MOVE 1-60 PLAN 5 1");
        QCOMPARE(does([&] { views->moveMix("1-60", 0, "1-20", 99); }), "MOVE 1-60 PLAN 1 6 COUNT 2 TO 1-20");
        QCOMPARE(does([&] { views->dropSong("goals/a", "1-60", 0); }), "LOADBG 1-60 goals/a PLAN 1");
        QCOMPARE(does([&] { views->dropSong("goals/a", "1-60", 2); }), "LOADBG 1-60 goals/a PLAN 5");
        QCOMPARE(does([&] { views->moveMix("1-60", 1, "1-60", 1); }), ""); // where it is
        QCOMPARE(does([&] { views->moveMix("1-60", 1, "1-60", 2); }), ""); // where it is, seen from the other side
        QCOMPARE(does([&] { views->moveMix("1-60", 0, "1-60", 1); }), "");
        QCOMPARE(does([&] { views->moveMix("1-60", 9, "1-20", 0); }), "");
        // the timeline (DC-62): each song keeps its part, and waits for a press of its own
        QCOMPARE(does([&] { views->unmix("1-60", 1); }), "LOADBG 1-60 goals/b PLAN 4 REPLACE");
        QCOMPARE(does([&] { views->unmix("1-60", 0); }), "LOADBG 1-60 goals/b SEEK 0 LENGTH 5000 PLAN 2 REPLACE");
        QCOMPARE(does([&] { views->unmix("1-60", 2); }), "");
        QCOMPARE(does([&] { views->setJoin("1-60", 5, "mix", 2); }), "LOADBG 1-60 goals/c AUTO MIX 2000 PLAN 5 REPLACE");
        QCOMPARE(does([&] { views->setPart("1-60", 2, 1, 4); }), "LOADBG 1-60 goals/b SEEK 1000 LENGTH 3000 AUTO MIX 1000 PLAN 2 REPLACE");
        QCOMPARE(does([&] { views->setFade("1-60", 2, 0); }), "LOADBG 1-60 goals/b SEEK 0 LENGTH 5000 AUTO MIX 1000 FADE 200 PLAN 2 REPLACE"); // never a pop
        QCOMPARE(does([&] { views->removeAlone("1-60", 1); }), "CLEAR 1-60 PLAN 1 | LOADBG 1-60 goals/b SEEK 0 LENGTH 5000 PLAN 1 REPLACE");
        // cut in two: the first part has its way in, the second follows at once and has the end
        QCOMPARE(does([&] { views->cutSong("1-60", 2, 0, 2, 5); }), "LOADBG 1-60 goals/b SEEK 2000 LENGTH 3000 AUTO PLAN 3 | LOADBG 1-60 goals/b SEEK 0 LENGTH 2000 AUTO MIX 1000 PLAN 2 REPLACE");
        QCOMPARE(does([&] { views->cutSong("1-60", 2, 0, .2, 5); }), "");
        QCOMPARE(does([&] { views->listen("1-60", 2, 3.5); }), "PLAY 1-60 PREVIEW PLAN 2 SEEK 3500");
    }
    void theSongsToDragIn() {
        const QVariantList all = views->library("");
        QVERIFY(all.size() >= client->clips().size());
        QVERIFY(QTest::qWaitFor([&] { return views->library("blades").size() == 1; }, 2000)); // a Spotify track, by its artist
        QCOMPARE(views->library("blades")[0].toMap().value("title").toString(), "Skate On");
        QVERIFY(views->library("no such song").isEmpty());
    }

    // #134: the clips the list shows, by their last word, in its order
    QString listed(const QString &sort = {}, bool down = false, const QString &text = {}) {
        QStringList out;
        for (const QVariant &v : views->library(text, sort, down))
            out << v.toMap().value("clip").toString().section(QRegularExpression("[/:]"), -1);
        return out.join(' ');
    }
    void theSongListIsSorted() {
        QVERIFY(QTest::qWaitFor([&] { return listed("tempo").startsWith("horn rock-the-rink "); }, 2000));
        QVERIFY(listed("tempo", true).startsWith("rock-the-rink horn ")); // those without a tempo stay last
        QVERIFY(listed("added", true).startsWith("rock-the-rink breathe horn "));
        QVERIFY(QTest::qWaitFor([&] { return listed().contains("abc"); }, 2000));
        const QStringList byArtist = listed("artist").split(' ');
        QVERIFY(byArtist.indexOf("abc") < byArtist.indexOf("rock-the-rink")); // The Blades, The Zambonis
        const QVariantMap s = views->library("zambonis")[0].toMap(); // found by the artist in its tag
        QCOMPARE(s.value("name").toString() + "|" + s.value("artist").toString() + "|" + s.value("more").toString(), "Rock the Rink|The Zambonis|The Zambonis");
        QCOMPARE(s.value("style").toString(), "Rock");
        QCOMPARE(s.value("tempo").toInt(), 142);
        QVERIFY(!s.value("spotify").toBool());
    }
    void theSongListIsFiltered() {
        QVERIFY(QTest::qWaitFor([&] { return listed("tempo").startsWith("horn rock-the-rink ") && listed().contains("abc"); }, 2000));
        const QVariantList styles = views->styles();
        QCOMPARE(styles[0].toMap().value("name").toString(), "Rock"); // "rock" is the same
        QCOMPARE(styles[0].toMap().value("count").toInt(), 2);
        QCOMPARE(styles.last().toMap().value("name").toString(), "");
        views->setSongFilter("styles", QVariantList{"Rock"});
        QCOMPARE(listed("tempo"), "horn rock-the-rink");
        views->setSongFilter("tempoFrom", 120);
        QCOMPARE(listed("tempo"), "rock-the-rink");
        views->setSongFilter("styles", QVariantList());
        views->setSongFilter("tempoFrom", 0);
        QVERIFY(views->songFilter().isEmpty());
        views->setSongFilter("tempoTo", 100);
        QCOMPARE(listed(), "horn"); // no tempo known: out
        views->clearSongFilter();
        views->setSongFilter("from", "spotify");
        QCOMPARE(listed(), "abc");
        // a link gives what it gives
        views->lookUp("https://open.spotify.com/album/x");
        QVERIFY(QTest::qWaitFor([&] { return listed({}, false, "https://open.spotify.com/album/x") == "t1 t2"; }, 2000));
        views->setSongFilter("from", "file");
        QCOMPARE(listed({}, false, "https://open.spotify.com/album/x"), "t1 t2");
        views->clearSongFilter();
        views->setSongFilter("used", "in");
        QVERIFY(listed().contains("breathe") && listed().contains("abc") && !listed().contains("horn"));
        views->setSongFilter("used", "out");
        QVERIFY(!listed().contains("breathe") && listed().contains("horn") && listed().contains("t1"));
        views->clearSongFilter();
        // a tempo measured now
        const int rev = views->songsRev();
        push("TEMPO", R"({"seq":9,"rev":2,"clip":"pause/breathe","tempo":84})");
        QVERIFY(QTest::qWaitFor([&] { return views->songsRev() > rev; }, 3000));
        QVERIFY(listed("tempo").startsWith("breathe horn rock-the-rink"));
    }

    void planningPresses() {
        views->moveSong("1-20", 2, 3);
        QVERIFY(gotCommand("MOVE 1-20 PLAN 2 3"));
        views->removeSong("1-20", 4);
        QVERIFY(gotCommand("CLEAR 1-20 4"));
        // a song plays on 1-60: said before the question
        QSignalSpy said(views, &OvcpViews::toast);
        QVERIFY(views->newGameWaits());
        QCOMPARE(said.last()[0].toString(), "Stop the music first: a new game starts only while nothing plays");
        QVERIFY(!fake->commands().contains("SESSION RESTART"));
        views->newGame();
        QVERIFY(gotCommand("SESSION RESTART"));
    }


    void tracksPresses() {
        QVERIFY(views->add("1-20", "pause/breathe"));
        QVERIFY(gotCommand("LOADBG 1-20 pause/breathe"));
        QVERIFY(!views->add("1-20", "no/such-song"));
        QVERIFY(views->add("1-20", "https://open.spotify.com/album/x"));
        QVERIFY(gotCommand("LOADBG 1-20 spotify:track:t2"));
        QVERIFY(fake->commands().indexOf("LOADBG 1-20 spotify:track:t1") < fake->commands().indexOf("LOADBG 1-20 spotify:track:t2"));
        views->nudgeStart("1-20", "pause/breathe", 0.5);
        QVERIFY(gotCommand("START 1-20 pause/breathe 12500"));
        views->nudgeStart("1-20", "pause/organ", -0.5); // at 0 already: nothing
        QVERIFY(!views->sent.contains("START 1-20 pause/organ 0"));
        // Start = playhead: only for the song playing on that lane
        QCOMPARE(views->playhead("1-20", "pause/breathe"), -1.0);
        QVERIFY(views->playhead("1-60", "goals/rock-the-rink") >= 86.0);
        views->startAtPlayhead("1-60", "goals/rock-the-rink");
        QVERIFY(QTest::qWaitFor([&] { return fake->commands().filter(QRegularExpression("^START 1-60 goals/rock-the-rink 8\\d{4}$")).size() == 1; }, 2000));
    }

    // A song's own level (#92): set, nudged from what the server said, 0 is NONE, held between −20 and +10.
    // Requirements: DC-66
    void aSongHasItsOwnLevel() {
        views->setGain("pause/organ", -3.54);
        QVERIFY(gotCommand("GAIN pause/organ -3.5"));
        push("GAIN", R"({"seq":40,"clip":"pause/organ","db":-3.5})");
        QVERIFY(QTest::qWaitFor([&] { return views->gains().value("pause/organ").toDouble() == -3.5; }, 2000));
        views->nudgeGain("pause/organ", 1);
        QVERIFY(gotCommand("GAIN pause/organ -2.5"));
        views->setGain("spotify:track:4uLU6hMCjMI75M1A2tKUQC", 14);
        QVERIFY(gotCommand("GAIN spotify:track:4uLU6hMCjMI75M1A2tKUQC 10.0"));
        views->setGain("pause/organ", 0);
        QVERIFY(gotCommand("GAIN pause/organ NONE"));
        push("GAIN", R"({"seq":41,"clip":"pause/organ","db":0})");
        QVERIFY(QTest::qWaitFor([&] { return !views->gains().contains("pause/organ"); }, 2000));
    }

    // The points between which a song's level moves (#133): all of them in one command, and as the server tells them.
    // Requirements: DC-107
    void aSongsLevelHasPoints() {
        views->setLevels("pause/organ", {QVariantList{0, 0.0}, QVariantList{12000.4, -6.54}});
        QVERIFY(gotCommand("LEVELS pause/organ 0 0.0 12000 -6.5"));
        push("LEVELS", R"({"seq":40,"clip":"pause/organ","levels":[[0,0],[12000,-6.5]]})");
        QVERIFY(QTest::qWaitFor([&] { return views->levels().value("pause/organ").toList().size() == 2; }, 2000));
        const QVariantList all = views->levels().value("pause/organ").toList();
        QCOMPARE(all[1].toList()[1].toDouble(), -6.5);
        // half way between them, on top of its own level; before the first and after the last as they are; never out of −20 to +10
        QCOMPARE(Util::levelAt(all, 0, 6000), -3.25);
        QCOMPARE(Util::levelAt(all, 2, 6000), -1.25);
        QCOMPARE(Util::levelAt(all, 1, 90000), -5.5);
        QCOMPARE(Util::levelAt(all, -18, 90000), -20.0);
        QCOMPARE(Util::levelAt({}, -3, 5), -3.0);
        views->setLevels("pause/organ", {});
        QVERIFY(gotCommand("LEVELS pause/organ NONE"));
        push("LEVELS", R"({"seq":41,"clip":"pause/organ","levels":[]})");
        QVERIFY(QTest::qWaitFor([&] { return !views->levels().contains("pause/organ"); }, 2000));
    }

    // Quick steps on a level all count (#180): each goes on from the last level asked for, until the server has told what it is.
    // Requirements: DC-66
    void quickStepsOnALevelAllCount() {
        const auto answered = [&](const QString &c) {
            // a command sent after it has come back: so has its answer
            return gotCommand(c) && [&] {
                bool back = false;
                client->request("PING", [&](const OvcpMessage &) { back = true; });
                return QTest::qWaitFor([&] { return back; }, 2000);
            }();
        };
        views->nudgeGain("pause/organ", -1);
        views->nudgeGain("pause/organ", -1);
        views->nudgeGain("pause/organ", -0.1);
        QVERIFY(answered("GAIN pause/organ -2.1"));
        QVERIFY(fake->commands().contains("GAIN pause/organ -1.0") && fake->commands().contains("GAIN pause/organ -2.0"));
        // answered, but not told yet: still from what was asked for
        views->nudgeGain("pause/organ", -1);
        QVERIFY(answered("GAIN pause/organ -3.1"));
        push("GAIN", R"({"seq":40,"clip":"pause/organ","db":-3.1})");
        QVERIFY(QTest::qWaitFor([&] { return views->gains().value("pause/organ").toDouble() == -3.1; }, 2000));
        // another screen changes it: from there
        push("GAIN", R"({"seq":41,"clip":"pause/organ","db":4})");
        QVERIFY(QTest::qWaitFor([&] { return views->gains().value("pause/organ").toDouble() == 4; }, 2000));
        views->nudgeGain("pause/organ", 1);
        QVERIFY(gotCommand("GAIN pause/organ 5.0"));
        // refused: from what it was
        views->nudgeGain("locked/song", -1);
        QVERIFY(answered("GAIN locked/song -1.0"));
        fake->lines.clear();
        views->nudgeGain("locked/song", -1);
        QVERIFY(gotCommand("GAIN locked/song -1.0"));
    }

    // Requirements: DC-55
    void theLineSendsWhatItsHandlesAndClicksSay() {
        views->setStart("1-20", "pause/organ", 7.25);
        QVERIFY(gotCommand("START 1-20 pause/organ 7250"));
        views->setEnd("1-20", "pause/breathe", 90);
        QVERIFY(gotCommand("ENDPOINT 1-20 pause/breathe 90000"));
        views->setEnd("1-20", "pause/breathe", 1000); // past its length: to its end
        QVERIFY(gotCommand("ENDPOINT 1-20 pause/breathe NONE"));
        // playing on the pad it goes on from there; else it is previewed from there
        views->playFrom("1-60", "goals/rock-the-rink", 20);
        QVERIFY(gotCommand("CALL 1-60 SEEK 20000"));
        views->playFrom("1-20", "pause/organ", 3);
        QVERIFY(gotCommand("PLAY 1-20 pause/organ SEEK 3000 PREVIEW"));
        // the waveform: a piece of the song is asked for once, and never for Spotify
        QCOMPARE(views->wavePart("pause/organ", 0, 30, 10).size(), 10);
        views->wavePart("pause/organ", 5, 40, 10);
        QVERIFY(views->wavePart("spotify:track:t1", 0, 30, 10).isEmpty());
        QVERIFY(gotCommand("WAVEFORM pause/organ SEEK 0 LENGTH 60000"));
        QCOMPARE(fake->commands().filter("WAVEFORM").size(), 1);
        // the music folder changed: the file may be another one
        QSignalSpy again(views, &OvcpViews::waveformsChanged);
        push("MEDIA", R"({"seq":50})");
        QVERIFY(QTest::qWaitFor([&] { return again.count() > 0; }, 2000));
        QTRY_VERIFY((views->wavePart("pause/organ", 0, 30, 10), fake->commands().filter("WAVEFORM").size() == 2));
    }

    // Requirements: DC-44, DC-45
    // how long a lane is and what is left (#135), in the server's numbers
    void laneTimes() {
        const auto lane = [&](const QString &time, const QString &fg, const QString &waiting = "") {
            fake->channels = QJsonDocument::fromJson(QString(R"({"1":{"layers":{"60":{"name":"Home goal","foreground":%2,"suspended":null,"background":{"clip":"goals/b"},
                "waiting":[%3],"played":[{"clip":"goals/a"}],"time":%1}}}})").arg(time, fg, waiting).toUtf8()).object();
            push("LANE", R"({"seq":2,"layer":"1-60","name":"Home goal"})");
        };
        const auto note = [&](const QString &want, bool brief = false) {
            return QTest::qWaitFor([&] { return views->laneNote("1-60", brief).replace(QChar::Nbsp, ' ') == want; }, 2000) ? QString("ok") : views->laneNote("1-60", brief);
        };
        QCOMPARE(views->laneNote("1-20", false), "5 songs"); // a server from before says no time
        QCOMPARE(views->laneLeft("1-20"), "");
        lane(R"({"total":340000,"left":135000})", "null");
        QCOMPARE(note("2 songs · 5:40"), "ok"); // what is left is told only while it plays (#266)
        QCOMPARE(note("2 songs · 5:40", true), "ok");
        lane(R"({"total":340000,"left":340000})", "null");
        QCOMPARE(note("2 songs · 5:40"), "ok"); // all of it: said once
        QCOMPARE(note("2 songs · 5:40", true), "ok");
        lane(R"({"total":340000,"left":null,"about":true})", "null", R"({"clip":"goals/c","auto":true})");
        QCOMPARE(note("2 mixes · ≈ 5:40 · loops"), "ok");
        QCOMPARE(views->laneLeft("1-60"), "");
        // while it plays what is left is told apart, and goes down; paused it stands
        lane(R"({"total":340000,"left":135400})", R"({"clip":"goals/x","position":0,"length":60000,"paused":true})");
        QCOMPARE(note("3 songs · 5:40"), "ok");
        QCOMPARE(views->laneLeft("1-60"), "2:15 left");
        QTest::qWait(1200);
        QCOMPARE(views->laneLeft("1-60"), "2:15 left");
        lane(R"({"total":340000,"left":135400})", R"({"clip":"goals/x","position":0,"length":60000})");
        QTRY_COMPARE_WITH_TIMEOUT(views->laneLeft("1-60"), "2:14 left", 3000);
    }
    // the lane whose song the arena hears, or would without a pause (#138): not one we alone listen to, nor one covered
    void soundsForTheArena() {
        const auto home = [&](const QString &fg, const QString &sus) {
            fake->channels = QJsonDocument::fromJson(QString(R"({"1":{"layers":{"60":{"name":"Home goal","foreground":%1,"suspended":%2,"background":null,"waiting":[],"played":[]}}}})").arg(fg, sus).toUtf8()).object();
            push("LANE", R"({"seq":2,"layer":"1-60","name":"Home goal"})"); // it reads the lanes again
        };
        const auto sounds = [&](bool on) { return QTest::qWaitFor([&] { return laneOf("1-60").value("sounds").toBool() == on; }, 2000); };
        QVERIFY(laneOf("1-60").value("sounds").toBool());
        QVERIFY(!laneOf("1-20").value("sounds").toBool());
        home(R"({"clip":"goals/rock-the-rink","preview":true})", "null");
        QVERIFY(sounds(false));
        home(R"({"clip":"goals/rock-the-rink","paused":true})", "null");
        QVERIFY(sounds(true));
        home("null", R"({"clip":"goals/rock-the-rink"})");
        QVERIFY(sounds(false));
    }
    void previewAndEndPoints() {
        views->preview("1-20", "pause/organ");
        QVERIFY(gotCommand("PLAY 1-20 pause/organ PREVIEW"));
        // the end point moves by half a second; from the song's end when it has none; back at the end it is none
        views->nudgeEnd("1-20", "pause/breathe", -0.5);
        QVERIFY(gotCommand("ENDPOINT 1-20 pause/breathe 149500"));
        views->nudgeEnd("1-60", "goals/rock-the-rink", -0.5);
        QVERIFY(gotCommand("ENDPOINT 1-60 goals/rock-the-rink 197500"));
        views->nudgeEnd("1-60", "goals/rock-the-rink", 0.5); // at the end already: nothing
        QVERIFY(!views->sent.contains("ENDPOINT 1-60 goals/rock-the-rink NONE"));
        views->clearEnd("1-20", "pause/breathe");
        QVERIFY(gotCommand("ENDPOINT 1-20 pause/breathe NONE"));
        // End = playhead: only for the song playing on that lane
        views->endAtPlayhead("1-20", "pause/breathe");
        views->endAtPlayhead("1-60", "goals/rock-the-rink");
        QVERIFY(QTest::qWaitFor([&] { return fake->commands().filter(QRegularExpression("^ENDPOINT 1-60 goals/rock-the-rink 8\\d{4}$")).size() == 1; }, 2000));
        QVERIFY(fake->commands().filter(QRegularExpression("^ENDPOINT 1-20 pause/breathe \\d")).size() == 1);
        // a start point stays a second before the end point
        views->nudgeStart("1-20", "pause/breathe", 200);
        QVERIFY(gotCommand("START 1-20 pause/breathe 149000"));
    }

    // A song's own in and out points (#122): from the server's events, and what Media sends.
    // Requirements: DC-64
    void mediaSetsTheSongsOwnPoints() {
        QVERIFY(views->points().isEmpty());
        push("POINTS", R"({"seq":1,"rev":2,"clip":"pause/breathe","in":12000,"out":150000})");
        QVERIFY(QTest::qWaitFor([&] { return views->points().contains("pause/breathe"); }, 2000));
        QCOMPARE(views->points().value("pause/breathe").toMap().value("in").toDouble(), 12.0);
        QCOMPARE(views->points().value("pause/breathe").toMap().value("out").toDouble(), 150.0);
        views->setIn("pause/breathe", 7.25);
        QVERIFY(gotCommand("POINTS pause/breathe IN 7250"));
        views->setIn("pause/breathe", 0); // at the start: none
        QVERIFY(gotCommand("POINTS pause/breathe IN NONE"));
        views->setOut("pause/breathe", 179.99); // at the end: none
        QVERIFY(gotCommand("POINTS pause/breathe OUT NONE"));
        views->nudgeOut("pause/breathe", -0.5);
        QVERIFY(gotCommand("POINTS pause/breathe OUT 149500"));
        views->nudgeIn("pause/breathe", 0.5);
        QVERIFY(gotCommand("POINTS pause/breathe IN 12500"));
        // both at once (#132): one command, so that neither is refused for the other's old place
        views->setPoints("pause/breathe", 21.5, 39);
        QVERIFY(gotCommand("POINTS pause/breathe IN 21500 OUT 39000"));
        views->setPoints("pause/breathe", 21.5, 0); // no out: to its end
        QVERIFY(gotCommand("POINTS pause/breathe IN 21500 OUT NONE"));
        views->setPoints("pause/breathe", 0, 179.99);
        QVERIFY(gotCommand("POINTS pause/breathe IN NONE OUT NONE"));
        // a song without: the out point moves from its end
        views->nudgeOut("goals/rock-the-rink", -1);
        QVERIFY(gotCommand("POINTS goals/rock-the-rink OUT 197000"));
        push("POINTS", R"({"seq":2,"rev":3,"clip":"pause/breathe","in":null,"out":null})");
        QVERIFY(QTest::qWaitFor([&] { return views->points().isEmpty(); }, 2000));
    }

    // Requirements: DC-46, DC-48
    void teamsByHandAndTheGameOnOvr() {
        views->setTeams("Testby HC", "TBY", "Provstads IF", "");
        QVERIFY(gotCommand(R"(MATCH SET HOMENAME "Testby HC" HOMECODE TBY AWAYNAME "Provstads IF")"));
        QSignalSpy games(views, &OvcpViews::gamesChanged);
        views->loadGames();
        QVERIFY(QTest::qWaitFor([&] { return views->games().size() == 1; }, 2000));
        const QVariantMap g = views->games()[0].toMap();
        QCOMPARE(g.value("home").toString(), "Testby HC");
        QVERIFY(!g.value("current").toBool());
        QCOMPARE(views->gamesNote(), "");
        views->chooseGame("1195846");
        QVERIFY(gotCommand("MATCH GAME 1195846"));
        views->setFeed("matchdata", "ovr");
        QVERIFY(gotCommand("MATCH MATCHDATA OVR"));
        views->setFeed("gametime", "off");
        QVERIFY(gotCommand("MATCH GAMETIME OFF"));
        push("MATCHINFO", R"({"seq":2,"gametime":{"adapter":null,"state":null},"matchdata":{"adapter":"ovr","state":"stale","score":null}})");
        QVERIFY(QTest::qWaitFor([&] { return views->ovr().value("matchdata") == "ovr"; }, 2000));
        QCOMPARE(views->ovr().value("matchdataText").toString(), "No answer from OVR");
        QVERIFY(views->ovr().value("matchdataWarn").toBool());
        QCOMPARE(views->ovr().value("gametime").toString(), "off");
        QCOMPARE(views->ovr().value("gametimeText").toString(), "");
        QCOMPARE(views->ovr().value("text").toString(), "No game chosen");
        fake->gamesRefused = true;
        views->loadGames();
        QVERIFY(QTest::qWaitFor([&] { return views->gamesNote().contains("built without OVR"); }, 2000));
        QVERIFY(views->games().isEmpty());
    }

    void sessionsPresses() {
        QSignalSpy taken(views, &OvcpViews::nameTaken);
        views->sessionSave("Final 3", false);
        QVERIFY(taken.wait(2000));
        QCOMPARE(taken.first().first().toString(), "Final 3");
        views->sessionSave("Final 3", true);
        QVERIFY(gotCommand("SESSION SAVE \"Final 3\" OVERWRITE"));
        views->sessionSave("", false);
        QVERIFY(gotCommand("SESSION SAVE"));
        // #373: a name that is none, and one that is taken before the list here has it (a double click on Save as)
        QSignalSpy said(views, &OvcpViews::toast);
        views->sessionSave("...", false);
        QTRY_VERIFY(!said.isEmpty() && said.last().first().toString().startsWith("A name has 1 to 60"));
        QCOMPARE(taken.size(), 1);
        views->sessionSave("Norrby", false);
        QTRY_COMPARE(taken.size(), 2);
        QCOMPARE(taken.last().first().toString(), "Norrby");
        // music plays: it stops at once first, then the session loads
        views->sessionLoad("Final 3", true);
        QVERIFY(gotCommand("SESSION LOAD \"Final 3\" FRESH"));
        QVERIFY(fake->commands().indexOf("STOP 1-60 MIX 0") < fake->commands().indexOf("SESSION LOAD \"Final 3\" FRESH"));
        QVERIFY(fake->commands().contains("STOP 1-60 MIX 0"));
        views->sessionDelete("Final 3");
        QVERIFY(gotCommand("SESSION DELETE \"Final 3\""));
    }

    void spotifyAndScore() {
        QSignalSpy open(views, &OvcpViews::openLogin);
        views->spotifyLogin();
        QVERIFY(open.wait(2000));
        QCOMPARE(open.first().first().toString(), "https://accounts.example/authorize?x=1");
        views->spotifyCode("http://127.0.0.1:8898/login?code=a&state=b");
        QVERIFY(gotCommand("STREAMING SPOTIFY CODE http://127.0.0.1:8898/login?code=a&state=b"));
        views->spotifyLogout();
        QVERIFY(gotCommand("STREAMING SPOTIFY LOGOUT"));
        views->changeScore("home", 1);
        QVERIFY(gotCommand("MATCH SET HOME 3"));
        views->changeScore("away", -1);
        QVERIFY(gotCommand("MATCH SET AWAY 0"));
        views->periodNext();
        QVERIFY(gotCommand("MATCH SET PERIOD 3"));
    }

    /// DC-42, DC-53, DC-152: those that come with the program, which stay as they are, and the files of a folder.
    void thePresetsOfTheFolder() {
        const auto names = [&] {
            QStringList out;
            for (const QVariant &v : types->presets())
                out << v.toMap().value("name").toString();
            return out;
        };
        const QStringList theirs{"Hockey", "Normal match", "F10 poolspel", "Professional wrestling", "Handball", "Basketball"};
        types->readPresets();
        QCOMPARE(names(), theirs);
        const QVariantMap hockey = types->presets()[0].toMap();
        QVERIFY(hockey.value("comes").toBool());
        QCOMPARE(hockey.value("lanes").toInt(), 7);
        QCOMPARE(hockey.value("shortcuts").toInt(), 7);
        // a copy a version from before put in the folder is not told twice; a file that is no game type is not listed
        QFile::copy(":/gametypes/standard.json", presets() + "/Standard.json");
        writeFile("notes.json", "{}");
        const QString mine = writeFile("Mine.json", R"({"format":"rinkdj-game-type","version":1,"name":"Mine","lanes":[{"lane":"1-20","name":"A"}],"automation":[{"script":"alert"}]})");
        types->readPresets();
        QCOMPARE(names(), theirs + QStringList{"Mine"});
        QCOMPARE(types->presets()[6].toMap().value("automations").toInt(), 1);
        // theirs are never written over, renamed or deleted; a name taken is refused
        QVERIFY(types->comes(" hockey "));
        QVERIFY(!types->saveAs("Hockey", true));
        QVERIFY(!types->renameFile(mine, "Hockey") && !types->renameFile(hockey["file"].toString(), "Other"));
        types->deleteFile(hockey["file"].toString());
        writeFile("Taken.json", R"({"format":"rinkdj-game-type","version":1,"name":"Taken","lanes":[]})");
        QVERIFY(!types->renameFile(mine, "Taken"));
        QVERIFY(types->renameFile(mine, "Ours"));
        QVERIFY(!QFile::exists(mine));
        QCOMPARE(readFile(presets() + "/Ours.json").value("name").toString(), "Ours");
        types->deleteFile(presets() + "/Taken.json");
        QCOMPARE(names(), theirs + QStringList{"Ours"});
        // to a stick, as it is
        QTemporaryDir stick;
        types->copyFile(hockey["file"].toString(), stick.path());
        QCOMPARE(readFile(stick.path() + "/Hockey.json").value("lanes").toArray().size(), 7);
    }

    /// DC-157: those with names in the language used now have them, in the list, for the server and in a copy.
    void aGameTypeSpeaksTheLanguage() {
        const auto reset = qScopeGuard([] { QLocale::setDefault(QLocale("en_GB")); });
        QLocale::setDefault(QLocale("sv_SE"));
        types->readPresets();
        const QVariantMap is = types->presets()[3].toMap();
        QCOMPARE(is.value("name").toString(), "Wrestling");
        QCOMPARE(types->presets()[0].toMap().value("name").toString(), "Hockey"); // one that has none
        QVERIFY(types->comes("wrestling") && types->comes("Professional wrestling"));
        types->loadFile(is.value("file").toString());
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "preview"; }, 2000));
        QVERIFY(fake->commands().last().startsWith("GAMETYPE CHECK {"));
        QVERIFY(fake->commands().last().contains("Wrestlare 1") && !fake->commands().last().contains("Wrestler 1"));
        QVERIFY(!fake->commands().last().contains("\"sv\""));
        types->confirm();
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "done"; }, 2000));
        types->cancel();
        // laid out as it was made: the wrestlers first, and the intermission last
        QCOMPARE(game->useOrder().first(), "1-20");
        QCOMPARE(game->useOrder().last(), "1-10");
        QTemporaryDir stick;
        types->copyFile(is.value("file").toString(), stick.path());
        QCOMPARE(readFile(stick.path() + "/Wrestling.json").value("lanes").toArray()[1].toObject().value("name").toString(), "Wrestlare 1");
        // the automations with a name of their own too (#455)
        types->copyFile(types->presets()[5].toMap().value("file").toString(), stick.path());
        const QJsonArray own = readFile(stick.path() + "/Basket.json").value("automation").toArray();
        QCOMPARE(own.size(), 4);
        QCOMPARE(own[0].toObject().value("name").toString() + own[1].toObject().value("name").toString(), "KorglåtarTrepoängslåtar");
        QVERIFY(!own[2].toObject().contains("name"));
    }

    /// DC-133: In-game has an order for use, apart from the lanes' own, which says what covers what.
    void inGameHasAnOrderOfItsOwn() {
        const auto use = [&] {
            QStringList out;
            for (const OvcpGame::LaneAt &l : game->shortcuts())
                out << l.addr;
            return out;
        };
        const auto loaded = [&](const QString &path) {
            types->loadFile(path);
            QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "preview"; }, 2000));
            types->confirm();
            QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "done"; }, 2000));
            types->cancel();
        };
        const auto file = [](const QByteArray &client) {
            return QByteArray(R"({"format":"rinkdj-game-type","version":1,"name":"Mine","lanes":[{"lane":"1-20","name":"A"},{"lane":"2-20","name":"B"},{"lane":"1-60","name":"C"}])") + client + "}";
        };
        QCOMPARE(use(), addrs()); // without one, as the lanes
        types->readPresets();
        loaded(":/gametypes/f10-poolspel.json"); // as that is laid out
        QCOMPARE(game->useOrder(), QStringList({"1-10", "1-20", "1-30", "1-40", "1-50"}));
        loaded(writeFile("mine.json", file(""))); // one a person wrote: as written
        QCOMPARE(use(), QStringList({"1-20", "2-20", "1-60"}));
        QCOMPARE(addrs(), QStringList({"1-60", "1-20", "2-20"}));
        // a lane moved among the lanes moves in In-game too, beside the same one, and no other does
        types->placeLane("1-20", 1, 0);
        QCOMPARE(addrs(), QStringList({"1-20", "1-60", "2-20"}));
        QCOMPARE(use(), QStringList({"2-20", "1-20", "1-60"}));
        // saved with it, and read again
        QVERIFY(types->saveAs("Kept", true));
        QVERIFY(QTest::qWaitFor([&] { return types->name() == "Kept"; }, 2000));
        QCOMPARE(readFile(presets() + "/Kept.json")["client"].toObject()["order"].toArray(), QJsonArray({"2-20", "1-20", "1-60"}));
        loaded(writeFile("own.json", file(R"(,"client":{"order":["1-60","1-20"]})")));
        QCOMPARE(use(), QStringList({"1-60", "1-20", "2-20"})); // one it does not know comes last
        // from before: with the lanes' order only, that counts here too
        loaded(writeFile("old.json", file(R"(,"client":{"pads":[{"lane":"1-20"},{"lane":"1-60"},{"lane":"2-20"}]})")));
        QCOMPARE(use(), QStringList({"1-20", "1-60", "2-20"}));
    }

    void aPresetIsPreviewedThenLoaded() {
        QCOMPARE(types->nowText(), "3 shortcuts");
        types->readPresets();
        types->loadFile(":/gametypes/normal-match.json");
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "preview"; }, 2000));
        QVERIFY(fake->commands().last().startsWith("GAMETYPE CHECK {"));
        QCOMPARE(types->preview().value("name").toString(), "Normal match");
        QCOMPARE(types->preview().value("gone").toList().size(), 1);
        QCOMPARE(types->preview().value("gone").toList()[0].toMap().value("name").toString(), "Home goal");
        QCOMPARE(types->preview().value("missing").toStringList(), QStringList({"Break music: pause/organ-loop"}));
        QVERIFY(!types->preview().value("after").toList().isEmpty());
        QVERIFY(!fake->commands().join("\n").contains("GAMETYPE LOAD"));
        types->confirm();
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "done"; }, 2000));
        QCOMPARE(types->preview().value("missing").toStringList(), QStringList({"pause/organ-loop"}));
        QCOMPARE(types->name(), "Normal match");
        QCOMPARE(types->file(), QString()); // it comes with the program: none to save over
        types->cancel();
        QVERIFY(types->preview().isEmpty());
        // not a game type file
        types->loadFile(QUrl::fromLocalFile(writeFile("bad.json", "{nope")).toString());
        QCOMPARE(types->preview().value("kind").toString(), "error");
        QVERIFY(types->preview().value("error").toString().startsWith("Not a game type file"));
    }

    /// DC-53: the app's own part of a preset (the pads' order, those hidden) never goes to the server, and comes back
    /// after a restart.
    void theAppsPartOfAPresetStaysHere() {
        const QString path = writeFile("mine.json", R"({"format":"rinkdj-game-type","version":1,"name":"Mine","lanes":[{"lane":"1-20","name":"Break music"}],
            "client":{"pads":[{"lane":"1-20"},{"lane":"1-60","show":false}],"deck":{"later":1}}})");
        types->loadFile(path);
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "preview"; }, 2000));
        QVERIFY(game->hiddenPads().isEmpty()); // only once loaded
        types->confirm();
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "done"; }, 2000));
        QVERIFY(!fake->commands().join("\n").contains("client"));
        QCOMPARE(game->hiddenPads(), QStringList({"1-60"}));
        QCOMPARE(addrs(), QStringList({"1-20", "1-60", "2-20"}));
        QVERIFY(!laneOf("1-60").value("show").toBool());
        delete types;
        game->setPadView({}, {}, {});
        types = new OvcpGameTypes(client, game);
        QCOMPARE(game->hiddenPads(), QStringList({"1-60"}));
        QCOMPARE(types->name(), "Mine");
        // saved: the pads as they are now, and what a later version put there
        QSignalSpy saved(types, &OvcpGameTypes::savedTo);
        types->setShow("1-60", true);
        QSignalSpy says(types, &OvcpGameTypes::toast);
        types->movePad("1-60", -1); // it plays (#316)
        QCOMPARE(says.value(0).value(0).toString(), "Home goal plays: stop it before you move it");
        QCOMPARE(addrs(), QStringList({"1-20", "1-60", "2-20"}));
        types->movePad("1-20", 1);
        types->save();
        QVERIFY(saved.wait(2000));
        const QJsonObject own = readFile(path).value("client").toObject();
        QCOMPARE(own.value("deck").toObject().value("later").toInt(), 1);
        QCOMPARE(QJsonDocument(own.value("pads").toArray()).toJson(QJsonDocument::Compact), R"([{"lane":"1-60"},{"lane":"1-20"},{"lane":"2-20"}])");
    }

    // DC-124: the buses shown are the preset's; one with lanes stays, and so does the last.
    void theBusesShown() {
        QCOMPARE(views->groups().size(), 2);
        QVERIFY(views->busesLeft().isEmpty());
        QSignalSpy told(types, &OvcpGameTypes::toast);
        types->removeBus(2);
        QCOMPARE(told.takeLast()[0].toString(), "Bus 2 has a lane: move or remove it first");
        QCOMPARE(views->groups().size(), 2);
        const QString path = writeFile("one.json", R"({"format":"rinkdj-game-type","version":1,"name":"One","lanes":[{"lane":"1-20","name":"Break music"}],"client":{"buses":[1]}})");
        types->loadFile(path);
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "preview"; }, 2000));
        types->confirm();
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "done"; }, 2000));
        QTest::qWait(600); // settled
        // it has a lane yet: shown all the same
        QCOMPARE(views->groups().size(), 2);
        QJsonObject two = fake->channels["2"].toObject();
        two["layers"] = QJsonObject();
        fake->channels["2"] = two;
        push("LANE", R"({"seq":2,"layer":"2-20","removed":true})");
        QVERIFY(QTest::qWaitFor([&] { return views->groups().size() == 1; }, 2000));
        QCOMPARE(views->busesLeft(), QVariantList({QVariantMap{{"ch", 2}, {"name", "Bus 2"}}}));
        QTest::qWait(600);
        types->save();
        QTest::qWait(300);
        QVERIFY(!types->dirty());
        types->removeBus(1);
        QVERIFY(told.takeLast()[0].toString().startsWith("Bus 1 has "));
        types->addBus(2);
        QCOMPARE(views->groups().size(), 2);
        QVERIFY(views->busesLeft().isEmpty());
        QVERIFY(types->dirty());
        types->removeBus(2);
        QCOMPARE(views->groups().size(), 1);
        QVERIFY(!types->dirty()); // as it was saved
        QCOMPARE(readFile(path).value("client").toObject().value("buses").toArray(), QJsonArray({1}));
    }

    static QVariantMap block(const QVariantList &all, const QString &id) {
        for (const QVariant &v : all)
            if (v.toMap().value("id").toString() == id)
                return v.toMap();
        return {};
    }

    // DC-150, DC-151: the shortcuts are the game type's: they come with it, stay over a restart, and a change is one to save.
    void theShortcutsAreEdited() {
        const QString path = writeFile("mine.json", R"({"format":"rinkdj-game-type","version":1,"name":"Mine","lanes":[{"lane":"1-20","name":"Break music"}]})");
        types->loadFile(path);
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "preview"; }, 2000));
        types->confirm();
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "done"; }, 2000));
        QTest::qWait(600); // settled
        const Shortcuts::List came = game->shortcutList();
        QVERIFY(Shortcuts::valid(came) && !types->dirty());

        types->sizeBlock("cut", "S"); // not while it is locked
        QCOMPARE(game->shortcutList(), came);
        types->edit();
        QVERIFY(types->editing());
        types->sizeBlock("1-20", "L");
        QCOMPARE(block(types->blocks(), "1-20").value("size").toString(), "L");
        QCOMPARE(game->shortcutList(), came); // a draft: the keys and the deck have what was
        types->editDone(false);               // Cancel
        QVERIFY(!types->editing() && game->shortcutList() == came && !types->dirty());
        types->edit();
        types->editDone(true); // nothing changed
        QVERIFY(!types->dirty());

        // one more, with two things to do
        types->edit();
        const QVariantMap play{{"kind", "play"}, {"arg", "1-60"}}, stop{{"kind", "stop"}, {"arg", ""}};
        QCOMPARE(types->setBlock("", {{"name", "Both"}, {"icon", "horn"}, {"color", "#f0a050"}, {"size", "S"}, {"actions", QVariantList{play, stop}}}), QString());
        QVERIFY(!types->setBlock("", {{"actions", QVariantList()}}).isEmpty());
        types->removeBlock("beat");
        types->editDone(true);
        QVERIFY(types->dirty());
        const Shortcuts::List mine = game->shortcutList();
        QCOMPARE(mine.size(), came.size()); // one came, one went
        QVERIFY(std::any_of(mine.begin(), mine.end(), [](const auto &s) { return s.name == "Both"; }));
        QSignalSpy saved(types, &OvcpGameTypes::savedTo);
        types->save();
        QVERIFY(saved.wait(2000));
        QVERIFY(!types->dirty());
        QCOMPARE(Shortcuts::read(readFile(path).value("client").toObject().value("shortcuts").toArray()), mine);

        delete types;
        game->setShortcuts({});
        types = new OvcpGameTypes(client, game);
        QCOMPARE(game->shortcutList(), mine);
        // a lane without a shortcut is still a lane, and gets one again from the Set list
        types->setShow("1-20", false);
        QVERIFY(!game->hasShortcut("1-20") && game->hasShortcut("1-60"));
        types->setShow("1-20", true);
        QVERIFY(game->hasShortcut("1-20"));
        // DC-163: an XS in halves of a cell; one that plays a lane becomes an S
        types->edit();
        QCOMPARE(block(types->blocks(), "cut").value("size").toString(), "XS");
        QCOMPARE(block(types->blocks(), "cut").value("w").toDouble(), .5);
        types->moveBlock("cut", 3.4, 2.6);
        QCOMPARE(block(types->blocks(), "cut").value("x").toDouble(), 3.5);
        QCOMPARE(block(types->blocks(), "cut").value("y").toDouble(), 2.5);
        QVERIFY(!block(types->blocks(), "1-60").value("sizes").toMap().value("XS").toBool());
        QCOMPARE(types->setBlock("cut", {{"size", "XS"}, {"actions", QVariantList{play}}}), QString());
        QCOMPARE(block(types->blocks(), "cut").value("size").toString(), "S");
        types->asItCame();
        types->editDone(true);
        QCOMPARE(game->shortcutList(), came);
        QVERIFY(types->dirty());
    }

    // DC-150: the free sizes of #123 in a file from before come over to the nearest of S, M and L.
    void aLayoutFromBeforeComesOver() {
        const QString path = writeFile("before.json", R"({"format":"rinkdj-game-type","version":1,"name":"Before","lanes":[{"lane":"1-20","name":"Break music"}],
            "client":{"ingame":{"1-20":[0,0,16,12],"announce":[24,0,8,12],"handover":[24,12,8,4],"stop":[24,16,8,4],"stopnow":[24,20,8,4]}}})");
        types->loadFile(path);
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "preview"; }, 2000));
        types->confirm();
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "done"; }, 2000));
        QTest::qWait(600);
        const Shortcuts::List l = game->shortcutList();
        QVERIFY(Shortcuts::valid(l) && !types->dirty());
        const auto is = std::find_if(l.begin(), l.end(), [](const auto &s) { return s.id == "1-20"; });
        QVERIFY(is != l.end() && is->size == 'L' && is->at == QPoint(0, 0));
    }

    // SD-31: the deck's keys go with the preset; one without any leaves them as they are.
    void theDecksKeysAreThePresets() {
        qputenv("OVDJ_DECK_DEVICE", "fake");
        qputenv("OVDJ_MIDI_DEVICE", "fake");
        qputenv("OVDJ_SHUTTLE_DEVICE", "fake");
        Settings settings;
        settings.setControllers({});
        Controls controls(client, game, &settings);
        controls.start();
        controls.setLooking(true);
        QVERIFY(controls.add("deck", "FAKE-DECK-1"));
        Control &deck = *controls.control("deck");
        const QJsonObject keys{{"0,0", QJsonObject{{"key", "stop-music"}}}};
        types->setDecks(&controls);
        const QString with = writeFile("with.json", R"({"format":"rinkdj-game-type","version":1,"name":"With","lanes":[{"lane":"1-20","name":"Break music"}],
            "client":{"deck":{"size":"5x3","keys":{"0,0":{"key":"stop-music"}},"later":1}}})");
        const QString without = writeFile("without.json", R"({"format":"rinkdj-game-type","version":1,"name":"Without","lanes":[{"lane":"1-20","name":"Break music"}]})");
        auto load = [&](const QString &p, bool said) {
            types->loadFile(p);
            QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "preview"; }, 2000));
            QCOMPARE(types->preview().value("deck").toBool(), said);
            types->confirm();
            QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "done"; }, 2000));
            QTest::qWait(600);
            QVERIFY(!types->dirty());
        };
        load(with, true); // the preview says that the keys change
        QCOMPARE(deck.keys(), keys);
        QCOMPARE(deck.size(), QSize(5, 3));
        load(without, false);
        QCOMPARE(deck.keys(), keys);
        // a key changed is a change of the preset
        deck.setKeys({{"0,0", QJsonObject{{"key", "announce"}}}});
        QVERIFY(types->dirty());
        QSignalSpy saved(types, &OvcpGameTypes::savedTo);
        types->save();
        QVERIFY(saved.wait(2000));
        QCOMPARE(readFile(without).value("client").toObject().value("deck").toObject().value("keys").toObject(), deck.keys());
        // SD-35: a second deck has its own, by its serial number; the first one's are where they were
        const QJsonObject first = deck.keys(), second{{"0,0", QJsonObject{{"key", "pause"}}}};
        FakeBus::bus().plug({"deck", "FAKE-DECK-2", "Stream Deck Mini", "mini"});
        QVERIFY(controls.add("deck", "FAKE-DECK-2"));
        QTest::qWait(600);
        QVERIFY(controls.control("deck", 1)->keys().isEmpty());
        controls.control("deck", 1)->setKeys(second);
        QVERIFY(types->dirty());
        saved.clear();
        types->save();
        QVERIFY(saved.wait(2000));
        const QJsonObject own = readFile(without).value("client").toObject();
        QCOMPARE(own.value("deck").toObject().value("keys").toObject(), first);
        QCOMPARE(own.value("decks").toObject().value("FAKE-DECK-2").toObject().value("keys").toObject(), second);
        QTest::qWait(600);
        // taken off the list its keys stay in the preset, and it gets them when it is added again
        controls.remove(controls.control("deck", 1)->id());
        QVERIFY(!types->dirty());
        QVERIFY(controls.add("deck", "FAKE-DECK-2"));
        QCOMPARE(controls.control("deck", 1)->keys(), second);
        QVERIFY(!types->dirty());
        // the other preset has keys for one deck only: the second one's stay
        load(with, true);
        QCOMPARE(deck.keys(), keys);
        QCOMPARE(controls.control("deck", 1)->keys(), second);
        FakeBus::bus().pull("deck", "FAKE-DECK-2");
        delete types; // before the controllers it follows
        types = nullptr;
    }

    void saveAsNeverReplacesUnasked() {
        QSignalSpy saved(types, &OvcpGameTypes::savedTo);
        QVERIFY(types->saveAs("F14 - Göta", false));
        QVERIFY(saved.wait(2000));
        QVERIFY(gotCommand("GAMETYPE GET \"F14 - Göta\""));
        QCOMPARE(saved.first().first().toString(), presets() + "/F14 - Göta.json");
        QCOMPARE(readFile(presets() + "/F14 - Göta.json").value("format").toString(), "rinkdj-game-type");
        QCOMPARE(types->file(), "F14 - Göta.json");
        // another preset's name: asked first
        writeFile("Ours.json", R"({"format":"rinkdj-game-type","version":1,"name":"Ours","lanes":[]})");
        QVERIFY(!types->saveAs("Ours", false));
        QVERIFY(!readFile(presets() + "/Ours.json").contains("client"));
        QVERIFY(types->saveAs("Ours", true));
        QVERIFY(saved.wait(2000));
        QVERIFY(readFile(presets() + "/Ours.json").contains("client"));
    }

    /// DC-82: the songs of the venue go to a USB stick under the venue's name and the day, and the name is remembered.
    void theVenuesSongsAreSavedToAStick() {
        QTemporaryDir plugged;
        QVERIFY(QDir(plugged.path()).mkdir("DJ STICK"));
        qputenv("OVDJ_STICKS", plugged.path().toUtf8());
        const QString stick = plugged.path() + "/DJ STICK";
        {
            OvcpVenues venues(client);
            QSignalSpy saved(&venues, &OvcpVenues::saved), said(&venues, &OvcpVenues::toast);
            QVERIFY(venues.sticks().isEmpty()); // looks only while it is asked to
            venues.setLooking(true);
            QCOMPARE(venues.sticks().size(), 1);
            QCOMPARE(venues.sticks()[0].toMap().value("name").toString(), "DJ STICK");
            venues.save("  ", stick);
            QCOMPARE(said.size(), 1);
            venues.save(" Rink 1/2 ", stick);
            QVERIFY(saved.wait(2000));
            QVERIFY(gotCommand("MEDIA EXPORT \"Rink 1/2\""));
            const QString file = stick + "/Rink 1 2 songs " + QDate::currentDate().toString(Qt::ISODate) + ".json";
            QCOMPARE(saved.first(), QVariantList({file, 1}));
            const QJsonObject list = readFile(file);
            QCOMPARE(list.value("venue").toString(), "Rink 1/2");
            QCOMPARE(list.value("songs").toArray()[0].toObject().value("title").toString(), "Å");
            // to a file of one's own, as the dialog gives it
            venues.save("Rink 1/2", QUrl::fromLocalFile(plugged.path() + "/my list.json").toString());
            QVERIFY(saved.wait(2000));
            QVERIFY(QFile::exists(plugged.path() + "/my list.json"));
            // not saved, and said
            said.clear();
            venues.save("Rink 1/2", plugged.path() + "/gone/list.json");
            QVERIFY(said.wait(2000));
            QVERIFY(said.first().first().toString().startsWith("Cannot write"));
            fake->stillReading = true;
            venues.save("Rink 1/2", stick);
            QVERIFY(said.wait(2000));
            QVERIFY(said.last().first().toString().contains("still reading"));
            QCOMPARE(saved.size(), 2);
        }
        QCOMPARE(OvcpVenues(client).venue(), "Rink 1/2");
        qunsetenv("OVDJ_STICKS");
    }

    /// DC-83: a venue's songs are among the songs, what it lacks is marked, and the DJ picks the track a song is heard by.
    void aVenuesSongsArePlannedWith() {
        const auto song = [&](const QString &clip) {
            for (const QVariant &s : views->library({}))
                if (s.toMap().value("clip") == clip)
                    return s.toMap();
            return QVariantMap();
        };
        OvcpVenues venues(client);
        QVERIFY(venues.planned().isEmpty());
        fake->venueSong = R"({"clip":"venue:m1","title":"Horn","artist":"The Rink","length":8000})" "\r\n";
        push("VENUE", R"({"seq":1,"venues":[{"venue":"Rink","made":1000,"songs":1,"using":true},{"venue":"Other","made":2000,"songs":3}]})");
        QTRY_COMPARE(song("venue:m1").value("title").toString(), "Horn");
        QCOMPARE(song("venue:m1").value("length").toDouble(), 8.0);
        QVERIFY(song("venue:m1").value("venue").toBool() && !song("venue:m1").value("away").toBool());
        QVERIFY(song("pause/breathe").value("away").toBool() && !song("own/horn").value("away").toBool());
        QCOMPARE(venues.planned().value("venue").toString(), "Rink");
        QVERIFY(venues.planned().value("old").toBool());
        views->setSongFilter("from", "venue");
        QCOMPARE(views->library({}).size(), 1);
        views->clearSongFilter();
        QVERIFY(views->add("1-60", "venue:m1"));
        QVERIFY(gotCommand("LOADBG 1-60 venue:m1"));
        // what Spotify suggests is not among the songs; the one confirmed is the venue's song
        const int before = views->librarySize();
        venues.find("venue:m1");
        QCOMPARE(venues.search().value("state").toString(), "asking");
        QTRY_COMPARE(venues.search().value("state").toString(), "found");
        QCOMPARE(venues.search().value("tracks").toList()[0].toMap().value("longer").toDouble(), 0.2);
        QCOMPARE(views->librarySize(), before);
        venues.match("venue:m1", "spotify:track:v1");
        QVERIFY(gotCommand("STREAMING MATCH venue:m1 spotify:track:v1"));
        venues.match("venue:m1", "");
        QVERIFY(gotCommand("STREAMING MATCH venue:m1 NONE"));
        fake->venueSong = R"({"clip":"venue:m1","title":"Horn","length":8000,"spotify":"spotify:track:abc"})" "\r\n";
        push("MEDIA", R"({"seq":2,"added":["venue:m1"],"removed":[],"renamed":[]})");
        QTRY_COMPARE(views->librarySize(), before - 1); // Skate On is that song now
        venues.use("Other");
        QVERIFY(gotCommand("VENUE USE Other"));
        venues.use("");
        QVERIFY(gotCommand("VENUE USE NONE"));
        venues.remove("Rink");
        QVERIFY(gotCommand("VENUE REMOVE Rink"));
    }

    /// DC-84: a plan goes to a stick as a copy, and one from there is no file of this computer.
    void aPlanGoesByAStick() {
        QTemporaryDir plugged;
        QVERIFY(QDir(plugged.path()).mkdir("S"));
        qputenv("OVDJ_STICKS", plugged.path().toUtf8());
        const QString was = types->file();
        types->saveCopy("Final: 3", plugged.path() + "/S");
        const QString path = plugged.path() + "/S/Final 3.json";
        QTRY_VERIFY(QFile::exists(path));
        QCOMPARE(types->file(), was);
        OvcpVenues venues(client);
        // the two views that want the sticks: one opens before the other closes
        venues.setLooking(true);
        venues.setLooking(true);
        venues.setLooking(false);
        QVERIFY(venues.looking());
        QCOMPARE(venues.plans().size(), 1);
        QVERIFY(venues.files().isEmpty());
        types->loadCopy(path);
        QTRY_COMPARE(types->preview().value("kind").toString(), "preview");
        types->confirm();
        QTRY_COMPARE(types->preview().value("kind").toString(), "done");
        QVERIFY(types->file().isEmpty());
        types->cancel();
        venues.checked("own/horn");
        QVERIFY(gotCommand("POINTS own/horn CHECKED"));
        qunsetenv("OVDJ_STICKS");
    }

    /// DC-83: the lists on a stick are found by what they say they are.
    void aVenuesListIsReadFromAStick() {
        QTemporaryDir plugged;
        QVERIFY(QDir(plugged.path()).mkdir("S"));
        qputenv("OVDJ_STICKS", plugged.path().toUtf8());
        const auto put = [&](const QString &name, const QByteArray &text) {
            QFile f(plugged.path() + "/S/" + name);
            QVERIFY(f.open(QIODevice::WriteOnly));
            f.write(text);
        };
        put("Rink songs.json", "{\n    \"format\": \"ovdj-songs\",\n    \"version\": 1\n}\n");
        put("other.json", "{}");
        OvcpVenues venues(client);
        QSignalSpy said(&venues, &OvcpVenues::toast);
        venues.setLooking(true);
        QCOMPARE(venues.files().size(), 1);
        QCOMPARE(venues.files()[0].toMap().value("name").toString(), "Rink songs");
        venues.read(venues.files()[0].toMap().value("path").toString());
        QVERIFY(gotCommand(R"(VENUE IMPORT {"format":"ovdj-songs","version":1})"));
        venues.read(plugged.path() + "/S/other.json");
        QCOMPARE(said.size(), 1);
        QVERIFY(said.first().first().toString().contains("not a venue's list"));
        const QDateTime now(QDate(2026, 12, 22), QTime(1, 0));
        QCOMPARE(OvcpVenues::age(now.toSecsSinceEpoch() - 60, now), "made today");
        QCOMPARE(OvcpVenues::age(now.addSecs(-2 * 3600).toSecsSinceEpoch(), now), "made yesterday");
        QCOMPARE(OvcpVenues::age(now.addDays(-3).toSecsSinceEpoch(), now), "made 3 days ago");
        qunsetenv("OVDJ_STICKS");
    }

    /// DC-54: changed since it was saved, and saved again.
    void unsavedChanges() {
        QSignalSpy saved(types, &OvcpGameTypes::savedTo);
        QVERIFY(!types->dirty()); // nothing to compare with yet
        types->saveAs("Mine", false);
        QVERIFY(saved.wait(2000));
        QTest::qWait(600);
        QVERIFY(!types->dirty());
        // a song that plays, or has played, is no change
        push("PLAY", R"({"seq":1,"layer":"1-20","clip":"pause/breathe","length":180000,"position":0})");
        QTest::qWait(50);
        QVERIFY(!types->dirty());
        types->setShow("1-20", false);
        QVERIFY(types->dirty());
        types->setShow("1-20", true);
        QVERIFY(!types->dirty());
        // (the client asks for the state again after an event: the server has the name too)
        QJsonObject ch = fake->channels["1"].toObject(), layers = ch["layers"].toObject(), goal = layers["60"].toObject();
        goal["name"] = "Goal!";
        layers["60"] = goal;
        ch["layers"] = layers;
        fake->channels["1"] = ch;
        push("LANE", R"({"seq":2,"layer":"1-60","name":"Goal!"})");
        QVERIFY(QTest::qWaitFor([&] { return types->dirty(); }, 2000));
        types->loadFile(":/gametypes/standard.json");
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("unsaved") == "Mine"; }, 2000));
        types->cancel();
        types->save();
        QVERIFY(saved.wait(2000));
        QTest::qWait(600);
        QVERIFY(!types->dirty());
    }

    /// DC-54: what the pad editor sends.
    void thePadsAreEdited() {
        QSignalSpy added(types, &OvcpGameTypes::added);
        types->addLane(1, {{"name", "New shortcut"}});
        QVERIFY(added.wait(2000));
        QVERIFY(gotCommand("LANE ADD 1-70 \"New shortcut\""));
        QCOMPARE(added.last().first().toString(), "1-70");
        // in the dialog (#313): what is not standard is sent with it, and of a lane that is there what was changed
        types->addLane(2, {{"name", "Horn"}, {"color", "#2aa198"}, {"icon", "horn"}, {"mix", 0}, {"cut", false}, {"resume", false}, {"then", QVariantMap()}, {"with", QVariantList()}});
        QVERIFY(gotCommand("LANE ADD 2-30 Horn LOOP ON COLOR #2aa198 ICON horn"));
        const QVariantMap was{{"name", "Home goal"}, {"color", "#cb4b16"}, {"icon", "net"}, {"mix", 0}, {"cut", false}, {"resume", false}, {"then", QVariantMap()}, {"with", QStringList()}};
        QVariantMap now = was;
        fake->lines.clear();
        types->setLane("1-60", was, now);
        now["name"] = " Mål hemma ";
        now["mix"] = 2000;
        now["cut"] = true;
        now["resume"] = true;
        now["then"] = QVariantMap{{"to", "1-20"}, {"n", 4000}, {"beat", false}};
        now["with"] = QVariantList{"2-20"};
        types->setLane("1-60", was, now);
        QVERIFY(gotCommand("LANE SET 1-60 NAME \"Mål hemma\" RESUME ON MIX 2000 CUT THEN 1-20 MIX 4000 WITH 2-20"));
        for (const QString &c : fake->commands())
            QVERIFY2(!c.contains("LANE SET") || c.contains("NAME"), qPrintable(c));
        types->setLane("1-60", now, was);
        QVERIFY(gotCommand("LANE SET 1-60 NAME \"Home goal\" RESUME OFF MIX 0 SMOOTH THEN OFF WITH OFF"));
        types->rename("1-60", " Mål hemma ");
        QVERIFY(gotCommand("LANE SET 1-60 NAME \"Mål hemma\""));
        types->setFlag("1-60", "AUTO", true);
        QVERIFY(gotCommand("LANE SET 1-60 AUTO ON"));
        // DC-98: the hand-over and the shortcuts that start with it
        types->setThen("1-60", "1-20", 4000, false);
        QVERIFY(gotCommand("LANE SET 1-60 THEN 1-20 MIX 4000"));
        types->setThen("1-60", "1-20", 16, true);
        QVERIFY(gotCommand("LANE SET 1-60 THEN 1-20 BEAT 16"));
        types->setThen("1-60", "", 0, false);
        QVERIFY(gotCommand("LANE SET 1-60 THEN OFF"));
        types->setWith("1-60", "2-20", true);
        QVERIFY(gotCommand("LANE SET 1-60 WITH 2-20"));
        types->setWith("1-60", "2-20", false);
        QVERIFY(gotCommand("LANE SET 1-60 WITH OFF"));
        // to another group (#264): over the lane it was let go above, and under it
        QSignalSpy moved(types, &OvcpGameTypes::moved);
        types->placeLane("1-20", 2, 0);
        QVERIFY(moved.wait(2000));
        QVERIFY(gotCommand("LANE MOVE 1-20 2-30"));
        QCOMPARE(moved.last().at(1).toString(), "2-30");
        types->placeLane("1-20", 2, 1);
        QVERIFY(gotCommand("LANE MOVE 1-20 2-10"));
        // in its own group the order on the screen alone
        fake->lines.clear();
        types->placeLane("1-20", 1, 0);
        QCOMPARE(game->orderedLanes().first().addr, "1-20");
        QTest::qWait(50);
        for (const QString &c : fake->commands())
            QVERIFY2(!c.contains("LANE MOVE"), qPrintable(c));
        types->removePad("1-60");
        QVERIFY(gotCommand("LANE REMOVE 1-60"));
        const QVariantList found = views->findSongs("rock rink", 5);
        QCOMPARE(found.size(), 1);
        QCOMPARE(found[0].toMap().value("clip").toString(), "goals/rock-the-rink");
        // as people type it: any dash or none, any case, a letter's accent or not
        for (const char *t : {"Lioness", "lioness - lejoninnorna", "Lioness – Lejoninnorna", "own/lioness", "lejónin"})
            QCOMPARE(views->findSongs(QString::fromUtf8(t), 5).value(0).toMap().value("clip").toString(), QString::fromUtf8("own/Lioness – Lejoninnorna"));
        QVERIFY(views->findSongs("lioness rock", 5).isEmpty());
    }

    /// DC-98: what the set-up shows of a lane's hand-over, and that a change of it is a change to save.
    void theChosenLaneFollowsWhatIsHeard() { // #265
        const auto set = [this](const QString &n, const QJsonObject &with) {
            QJsonObject one = fake->channels["1"].toObject(), layers = one["layers"].toObject(), lane = layers[n].toObject();
            lane["foreground"] = lane["suspended"] = QJsonValue::Null;
            lane.remove("delay");
            for (auto i = with.begin(); i != with.end(); ++i)
                lane[i.key()] = i.value();
            layers[n] = lane;
            one["layers"] = layers;
            fake->channels["1"] = one;
        };
        const auto seen = [this](const QString &addr) {
            QSignalSpy spy(game, &OvcpGame::changed);
            push("LANE", R"({"layer":"1-20"})");
            spy.wait(500);
            return QTest::qWaitFor([&] { return views->chosenLane() == addr; }, 1000);
        };
        const QJsonObject song{{"clip", "pause/organ"}, {"position", 0}, {"length", 60000}, {"paused", false}};
        QCOMPARE(views->chosenLane(), "1-60"); // it plays
        // the goal song ends and the break music, covered until now, is back
        set("20", {{"suspended", song}});
        QVERIFY(seen("1-60"));
        set("60", {});
        set("20", {{"foreground", song}});
        QVERIFY(seen("1-20"));
        // one clicked stays, through the pause between two songs and through a cover that ends
        views->chooseLane("1-60");
        set("20", {{"delay", 2000}});
        QVERIFY(seen("1-60"));
        set("20", {{"foreground", song}});
        QVERIFY(seen("1-60"));
        set("20", {{"suspended", song}});
        QVERIFY(seen("1-60"));
        set("20", {{"foreground", song}});
        QVERIFY(seen("1-60"));
        // until a lane starts
        set("20", {});
        QVERIFY(seen("1-60"));
        set("20", {{"foreground", song}});
        QVERIFY(seen("1-20"));
    }

    void theHandOverOfALane() {
        QCOMPARE(laneOf("1-60").value("then").toMap(), QVariantMap());
        QJsonObject one = fake->channels["1"].toObject(), layers = one["layers"].toObject(), home = layers["60"].toObject();
        home["then"] = QJsonObject{{"lane", "1-20"}, {"beat", 16}};
        home["match"] = "TEMPO";
        home["with"] = QJsonArray{"2-20"};
        home["auto"] = true;
        layers["60"] = home;
        one["layers"] = layers;
        fake->channels["1"] = one;
        push("LANE", R"({"layer":"1-60"})");
        QVERIFY(QTest::qWaitFor([&] { return laneOf("1-60").value("then").toMap().value("to") == "1-20"; }, 2000));
        const QVariantMap t = laneOf("1-60").value("then").toMap();
        QCOMPARE(t.value("name").toString(), laneOf("1-20").value("name").toString());
        QCOMPARE(t.value("icon"), laneOf("1-20").value("icon"));
        QCOMPARE(t.value("color"), laneOf("1-20").value("color"));
        QCOMPARE(t.value("beat").toBool(), true);
        QCOMPARE(t.value("onBeat").toBool(), false);
        QCOMPARE(t.value("n").toInt(), 16);
        QVERIFY(t.value("says").toString().endsWith("a crossfade: tempos too far apart"));
        QCOMPARE(laneOf("1-60").value("with").toStringList(), QStringList{"2-20"});
        // AUTO is on, but the other one comes when a song ends
        QVERIFY(laneOf("1-60").value("auto").toBool() && !laneOf("1-60").value("goesOn").toBool());
        // one more is added to those there
        types->setWith("1-60", "1-20", true);
        QVERIFY(gotCommand("LANE SET 1-60 WITH 2-20 1-20"));
    }

    void theStandardOneAtOnceOnAnEmptyServer() {
        // with pads: through the preview
        types->loadStandard();
        QVERIFY(QTest::qWaitFor([&] { return types->preview().value("kind") == "preview"; }, 2000));
        types->cancel();
        // a server with no lanes: loaded at once, no preview
        fake->channels = QJsonDocument::fromJson(R"({"1":{"layers":{}},"2":{"layers":{}}})").object();
        fake->lines.clear();
        for (QTcpSocket *s : fake->sockets)
            s->write("101 LANE\r\n{\"layer\":\"1-60\",\"removed\":true}\r\n");
        QVERIFY(QTest::qWaitFor([&] { return game->setupNote() == "No shortcuts set up yet"; }, 2000));
        QCOMPARE(types->nowText(), "No shortcuts yet: load a game type.");
        // the last lane taken away by hand is no new server: they do not all come back
        QTest::qWait(200);
        QVERIFY(!fake->commands().join("\n").contains("GAMETYPE LOAD"));
        types->loadStandard();
        QVERIFY(gotCommand("GAMETYPE LOAD", 0) || QTest::qWaitFor([&] { return fake->commands().join("\n").contains("GAMETYPE LOAD {"); }, 2000));
        QVERIFY(!fake->commands().join("\n").contains("GAMETYPE CHECK"));
    }

    /// DC-152: a server with nothing on it, as the app connects, starts with Hockey and asks nothing.
    void aNewServerStartsWithHockey() {
        fake->channels = QJsonDocument::fromJson(R"({"1":{"layers":{}},"2":{"layers":{}}})").object();
        fake->session = R"({"name":"","modified":false})";
        fake->lines.clear();
        const auto had = fake->sockets;
        for (QTcpSocket *s : had)
            s->disconnectFromHost();
        QVERIFY(QTest::qWaitFor([&] { return fake->commands().join("\n").contains("GAMETYPE LOAD {"); }, 8000));
        QVERIFY(!fake->commands().join("\n").contains("GAMETYPE CHECK"));
        QVERIFY(QTest::qWaitFor([&] { return types->name() == "Hockey"; }, 2000));
        QVERIFY(types->preview().isEmpty());
        QCOMPARE(types->file(), QString()); // it is not one to save over
    }
};

QTEST_MAIN(TestOvcpViews) // a deck draws its keys
#include "tst_ovcpviews.moc"
