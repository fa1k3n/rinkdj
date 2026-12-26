// The Stream Deck in the desktop app (#81; SD-02, SD-07, SD-11 to SD-14, SD-20, SD-24, SD-25) against a fake OVCP server and a fake
// deck: the keys come from the In-game view of the app's one connection, presses go out on it, the keys follow the server, gray without it, and go blank when the deck is switched off.
#include "deckdevice.h"
#include "deckgreet.h"
#include "deckrender.h"
#include "ovcpclient.h"
#include "ovcpgame.h"
#include "pulse.h"
#include "control.h"
#include "settings.h"
#include "streamdeck.h"
#include "util.h"

#include <QDir>
#include <QFile>
#include <QElapsedTimer>
#include <QThread>
#include <QPainter>
#include <QPointer>
#include <QJsonDocument>
#include <QRegularExpression>
#include <QSettings>
#include <QSignalSpy>
#include <QTcpServer>
#include <QTcpSocket>
#include <QTemporaryDir>
#include <QTest>

// invented names only
static const char *Channels = R"({
 "1":{"duck":1.0,"layers":{
   "50":{"name":"Away goal","foreground":null,"suspended":null,"background":{"clip":"goals/unstoppable","length":60000},"waiting":[],"played":[]},
   "60":{"name":"Home goal","foreground":{"clip":"goals/rock-the-rink","position":86000,"length":198000,"paused":false},"suspended":null,"background":null,"waiting":[],"played":[]}}},
 "2":{"duck":1.0,"layers":{
   "20":{"name":"Goal horn","foreground":null,"suspended":null,"background":{"clip":"sfx/goal-horn"},"waiting":[],"played":[]}}}})";
static const char *Match = R"({"connected":false,"home":{"name":"Norrtuna HC","code":"NOR"},"away":{"name":"Hamreby IK","code":"HAM"},
 "score":{"home":2,"away":1},"period":2,"clock":"32:47","events":[]})";

class FakeServer : public QObject {
    Q_OBJECT
public:
    QTcpServer server;
    QList<QTcpSocket *> sockets;
    QStringList lines;
    QJsonObject channels = QJsonDocument::fromJson(Channels).object();
    QJsonObject headphones;
    QJsonObject whole() const {
        QJsonObject o{{"channels", channels}};
        if (!headphones.isEmpty())
            o["pfl"] = headphones;
        return o;
    }
    QJsonArray beats;
    /// Takes MIXER and does not answer.
    bool mute = false;
    /// Says no to a command that begins so.
    QString refuse;
    FakeServer() {
        connect(&server, &QTcpServer::newConnection, this, [this] {
            while (QTcpSocket *s = server.nextPendingConnection()) {
                sockets << s;
                connect(s, &QTcpSocket::readyRead, this, [this, s] {
                    while (s->canReadLine())
                        answer(s, QString::fromUtf8(s->readLine()).trimmed());
                });
            }
        });
        server.listen(QHostAddress::LocalHost);
    }
    ~FakeServer() override { drop(); }
    void drop() {
        for (QTcpSocket *s : std::exchange(sockets, {})) {
            s->disconnect(this);
            s->abort();
            s->deleteLater();
        }
    }
    QString address() const { return QString("127.0.0.1:%1").arg(server.serverPort()); }
    void push(const QString &name, const QString &json) {
        for (QTcpSocket *s : sockets)
            s->write(QString("101 %1\r\n%2\r\n").arg(name, json).toUtf8());
    }
    QStringList commands() const {
        QStringList out;
        for (const QString &l : lines)
            out << (l.startsWith("REQ ") ? l.section(' ', 2) : l);
        return out;
    }
    void answer(QTcpSocket *s, const QString &line) {
        lines << line;
        const QString req = line.section(' ', 1, 1), cmd = line.section(' ', 2), name = cmd.section(' ', 0, 0);
        if (mute && name == "MIXER")
            return;
        const QString res = "RES " + req + " ";
        QString out;
        if (name == "HELLO")
            out = res + "201 HELLO OK\r\n{\"server\":\"OV DJ 0.1\",\"protocol\":\"0.1\",\"access\":\"full\"}\r\n";
        else if (name == "SUBSCRIBE")
            out = res + "201 SUBSCRIBE OK\r\n" +
                  QJsonDocument(QJsonObject{{"seq", 0}, {"rev", 1}, {"channels", channels}, {"match", QJsonDocument::fromJson(Match).object()},
                                            {"session", QJsonObject{{"name", "Saturday"}, {"modified", false}}}})
                      .toJson(QJsonDocument::Compact) + "\r\n";
        else if (name == "INFO")
            out = res + "201 INFO OK\r\n" + QJsonDocument(whole()).toJson(QJsonDocument::Compact) + "\r\n";
        else if (name == "MEDIA" && cmd.startsWith("MEDIA BEATS"))
            out = res + "201 MEDIA OK\r\n" + QJsonDocument(QJsonObject{{"clip", cmd.section(' ', 2)}, {"beats", beats}}).toJson(QJsonDocument::Compact) + "\r\n";
        else if (name == "CLS" || cmd == "SESSION LIST" || cmd == "MATCH LOG")
            out = res + "200 " + name + " OK\r\n\r\n";
        else if (!refuse.isEmpty() && cmd.startsWith(refuse))
            out = res + "404 " + name + " ERROR\r\n";
        else if (name == "PING")
            out = res + "201 PING OK\r\nPONG\r\n";
        else
            out = res + "202 " + name + " OK\r\n";
        s->write(out.toUtf8());
    }
};

/// A fake deck that tells, as it goes, what it showed last and whether it was closed first.
class KeptDeck : public FakeDeck {
public:
    KeptDeck(QList<QImage> *last, bool *closedFirst) : m_last(last), m_closed(closedFirst) {}
    ~KeptDeck() override {
        *m_last = images;
        *m_closed = closed;
    }

private:
    QList<QImage> *m_last;
    bool *m_closed;
};

class TestStreamDeck : public QObject {
    Q_OBJECT
    QTemporaryDir dir;
    FakeServer *fake = nullptr;
    OvcpClient *client = nullptr;
    OvcpGame *game = nullptr;
    Control *settings = nullptr;
    StreamDeck *deck = nullptr;
    QPointer<FakeDeck> dev;

    bool gotCommand(const QString &c, int ms = 2000) {
        return QTest::qWaitFor([&] { return fake->commands().contains(c); }, ms);
    }
    Deck::Face face(int k) const { return deck->faces().value(k); }

private slots:
    void initTestCase() {
        QSettings::setPath(QSettings::IniFormat, QSettings::UserScope, dir.path());
    }
    void init() {
        QFile::remove(dir.path() + "/ovdj-desktop/desktop.ini");
        fake = new FakeServer;
        client = new OvcpClient;
        client->setName("desktop-test");
        client->setAddress(fake->address());
        game = new OvcpGame(client);
        settings = new Control;
        settings->setGreet(false); // but in its own tests
        deck = new StreamDeck(client, game, settings);
        deck->setFactory([this] { return dev = new FakeDeck; });
        client->start();
        QVERIFY(QTest::qWaitFor([&] { return game->up(); }, 3000));
    }
    void cleanup() {
        delete deck;
        delete settings;
        delete game;
        delete client;
        delete fake;
    }

    /// DC-145: what is shown of the beats.
    void theBeatIsCalm() {
        QCOMPARE(Pulse::shown({100, 600, 1100, 1600}), (QList<int>{100, 600, 1100, 1600}));
        // 180 beats a minute: every second one
        QCOMPARE(Pulse::shown({0, 333, 667, 1000, 1333, 1667}), (QList<int>{0, 667, 1333}));
        const QList<int> beats{1000, 1500};
        QCOMPARE(Pulse::strength(beats, 1000), 1.0);
        QVERIFY(Pulse::strength(beats, 970) > .4 && Pulse::strength(beats, 970) < .6); // it comes up, and does not flash
        QVERIFY(Pulse::strength(beats, 1160) < .3 && Pulse::strength(beats, 1160) > .2);
        QCOMPARE(Pulse::strength(beats, 1400), 0.0);
        QCOMPARE(Pulse::strength(beats, 5000), 0.0);
        QCOMPARE(Pulse::strength({}, 5000), 0.0);
    }

    /// DC-145, DC-146, SD-33: the key that plays moves with the beat, and a goal's song that starts gives one burst.
    void whatPlaysMovesWithTheBeat() {
        for (int ms = 80000; ms < 198000; ms += 500)
            fake->beats << ms;
        Util util;
        Settings app;
        Pulse pulse(client, game, &app, &util);
        deck->setPulse(&pulse);
        deck->setEnabled(true);
        // nothing in a system that is set to move less, and nothing is asked for
        QTest::qWait(200);
        QVERIFY(!pulse.moving() && !fake->commands().contains("MEDIA BEATS goals/rock-the-rink"));
        util.setAnimate(true); // whatever the computer that tests is set to
        QVERIFY(gotCommand("MEDIA BEATS goals/rock-the-rink"));
        QTRY_VERIFY(pulse.moving());
        QCOMPARE(pulse.burst("1-60"), -1.0); // it played before this screen came
        QVERIFY(QTest::qWaitFor([&] { return face(0).beat >= 3; }, 1500));
        QVERIFY(QTest::qWaitFor([&] { return face(0).beat == 0; }, 1500));
        QCOMPARE(face(1).beat, 0);
        app.setBeat(false);
        QVERIFY(!pulse.moving() && pulse.at("1-60") == 0);
        // the away goal starts: one burst, also with the beat off, and it ends
        const auto play = [&](const char *lane, const char *clip) {
            QJsonObject one = fake->channels["1"].toObject(), layers = one["layers"].toObject(), l = layers[lane].toObject();
            l["foreground"] = QJsonObject{{"clip", clip}, {"position", 0}, {"length", 60000}, {"paused", false}};
            layers[lane] = l, one["layers"] = layers, fake->channels["1"] = one;
            fake->push("LANE", QString(R"({"seq":1,"layer":"1-%1","foreground":{"clip":"%2","position":0,"length":60000,"paused":false}})").arg(lane, clip));
        };
        play("50", "goals/unstoppable");
        QTRY_VERIFY(pulse.burst("1-50") >= 0);
        QTRY_VERIFY(face(1).burst > 0);
        QTRY_COMPARE(pulse.burst("1-50"), -1.0);
        QTRY_VERIFY(!pulse.moving());
        QCOMPARE(face(1).burst, 0);
    }

    /// SD-33: a row that nothing uses shows how loud the arena is; one with keys in use keeps them.
    void aFreeRowIsALevelMeter() {
        deck->setEnabled(true);
        const auto free = [&](int row) { return deck->meterRows().value(row - 1).toMap()["free"].toBool(); };
        QCOMPARE(deck->meterRows().size(), 4);
        QVERIFY(!free(1) && !free(2) && free(3) && free(4));
        QVERIFY(!fake->commands().contains("SUBSCRIBE SPECTRUM"));
        settings->setMeter(4);
        QVERIFY(gotCommand("SUBSCRIBE SPECTRUM"));
        QCOMPARE(face(24).fill, 0);
        fake->push("SPECTRUM", R"({"channel":1,"bands":[],"lufs":-14.0,"peak":-9.0})");
        QTRY_COMPARE(face(24).fill, Deck::MeterSteps);
        QCOMPARE(face(29).fill, Deck::MeterSteps); // -18 to -12
        QCOMPARE(face(30).fill, Deck::MeterSteps / 2);
        QCOMPARE(face(30).peak, Deck::MeterSteps / 2);
        QCOMPARE(face(31).fill, 0);
        QCOMPARE(face(0).label, QString("Home goal"));
        // another bus is not the arena's music
        fake->push("SPECTRUM", R"({"channel":2,"bands":[],"lufs":-1.0,"peak":0})");
        // nothing comes any more: it falls to silence, and so does the highest peak
        QTRY_COMPARE(face(24).fill, 0);
        QVERIFY(face(31).fill == 0);
        // a row in use: its keys stay
        settings->setMeter(1);
        QCOMPARE(face(0).label, QString("Home goal"));
        QVERIFY(!face(0).meter() && !face(24).meter());
    }

    /// SD-32 (#398): a deck that is connected is greeted, and then every key shows its shortcut.
    void greetsTheDeck() {
        settings->setGreet(true);
        deck->setEnabled(true);
        QVERIFY(deck->greeting());
        QCOMPARE(face(0).label, QString("Home goal")); // known already, and not on the key yet
        QVERIFY(dev->images[0] != Deck::image(face(0), settings->skin()));
        QVERIFY(QTest::qWaitFor([&] { return !deck->greeting(); }, 5000));
        for (int k = 0; k < Deck::Keys; ++k)
            QCOMPARE(dev->images[k], Deck::image(face(k), settings->skin()));
        QCOMPARE(deck->greeted(), 1);
        // the server goes and comes back: no greeting
        fake->drop();
        QVERIFY(QTest::qWaitFor([&] { return !deck->ovcpConnected(); }, 3000));
        QVERIFY(QTest::qWaitFor([&] { return deck->ovcpConnected(); }, 10000));
        QCOMPARE(deck->greeted(), 1);
    }

    /// SD-32: a press ends it at once and does what the key does.
    void aPressEndsTheGreeting() {
        settings->setGreet(true);
        deck->setEnabled(true);
        QTest::qWait(200);
        QVERIFY(deck->greeting());
        dev->press(1, true);
        QVERIFY(!deck->greeting());
        for (int k = 0; k < Deck::Keys; ++k)
            QCOMPARE(dev->images[k], Deck::image(face(k), settings->skin()));
        QVERIFY(gotCommand("PLAY 1-50"));
        dev->press(1, false);
        QTest::qWait(100);
        QVERIFY(!deck->greeting());
    }

    /// SD-32: not after a loose cable, but after a real absence, on every size; not on a Pedal, nor with the setting off.
    void whoIsGreeted() {
        settings->setGreet(true);
        deck->setEnabled(true);
        dev->press(31, true);
        dev->press(31, false);
        auto shown = [&] { return dev->images[0] == Deck::image(face(0), settings->skin()); };
        dev->plug(false);
        QTest::qWait(150);
        dev->plug(true);
        QVERIFY(!deck->greeting());
        QTRY_VERIFY(shown());
        deck->setAway(300);
        const QImage dark = Deck::image(Deck::Face{}, settings->skin());
        for (const char *m : {"mk2", "mini", "neo", "xl"}) {
            dev->plug(false);
            QTRY_COMPARE(dev->images[0], dark); // not the old keys for a moment when it is back
            dev->setModel(m);
            const int before = deck->greeted();
            dev->plug(true);
            QVERIFY2(deck->greeting(), m);
            QTRY_VERIFY(!deck->greeting());
            QCOMPARE(deck->greeted(), before + 1);
            QCOMPARE(deck->faces().size(), Deck::model(m).keys());
            QVERIFY(shown());
        }
        dev->plug(false);
        QTest::qWait(500);
        dev->setModel("pedal");
        dev->plug(true);
        QVERIFY(!deck->greeting());
        dev->plug(false);
        QTest::qWait(500);
        dev->setModel("xl");
        QTRY_COMPARE(dev->images[0], dark);
        settings->setGreet(false);
        QTRY_VERIFY(dev->images[0] != dark); // no greeting to wait for
        dev->plug(true);
        QVERIFY(!deck->greeting());
        QTRY_VERIFY(shown());
        // unplugged, and switched off, in the middle of it
        settings->setGreet(true);
        deck->setEnabled(false);
        deck->setEnabled(true);
        QVERIFY(deck->greeting());
        dev->plug(false);
        QVERIFY(!deck->greeting());
        deck->setEnabled(false);
        QVERIFY(!deck->greeting());
    }

    /// SD-32: the pictures on every size of deck. DECK_GREETING=folder keeps them, as the decks look.
    void theGreetingsPictures() {
        const QString keep = qEnvironmentVariable("DECK_GREETING");
        for (const Deck::Model &m : Deck::models()) {
            if (!m.px)
                continue;
            QList<QImage> keys;
            for (const Deck::Binding &b : Deck::standard(m.cols, m.rows)) {
                Deck::Face f;
                if (!b.fn.isEmpty())
                    f.label = Deck::fnName(b.fn), f.press = true, f.color = "home";
                keys << Deck::image(f, "lcars");
            }
            const QImage dark = Deck::image(Deck::Face{}, "lcars");
            QElapsedTimer took;
            took.start();
            for (int n = 0; n < 40; ++n)
                Deck::greeting(m, n * 0.04, "lcars", keys);
            qInfo("%s: %.1f ms a picture", qPrintable(m.id), took.nsecsElapsed() / 40e6);
            QCOMPARE(Deck::greeting(m, 0, "lcars", keys).count(dark), m.keys());
            QVERIFY(Deck::greeting(m, Deck::GreetSeconds, "lcars", keys) == keys);
            // the first column turns before the last
            const QList<QImage> turning = Deck::greeting(m, 1.36, "lcars", keys);
            QCOMPARE(turning[0], keys[0]);
            QVERIFY(turning[m.cols - 1] != keys[m.cols - 1]);
            // on a small deck the record is on every key, on an XL in the middle
            const QList<QImage> record = Deck::greeting(m, 1.0, "lcars", keys);
            for (int k = 0; k < m.keys(); ++k)
                QVERIFY2((record[k] != dark) == (m.keys() <= 15 || (k % 8 > 1 && k % 8 < 6)), qPrintable(QString("%1 %2").arg(m.id).arg(k)));
            if (keep.isEmpty())
                continue;
            for (int n = 0; n * 0.04 <= Deck::GreetSeconds + .04; ++n) {
                const int gap = 36 * Deck::Size / m.px, pitch = Deck::Size + gap;
                QImage all(m.cols * pitch + gap, m.rows * pitch + gap, QImage::Format_RGB32);
                all.fill(QColor(52, 54, 58));
                QPainter p(&all);
                const QList<QImage> now = Deck::greeting(m, n * 0.04, "lcars", keys);
                for (int k = 0; k < now.size(); ++k)
                    p.drawImage(gap + k % m.cols * pitch, gap + k / m.cols * pitch, now[k]);
                p.end();
                QVERIFY(all.save(QString("%1/%2-%3.png").arg(keep, m.id).arg(n, 2, 10, QChar('0'))));
            }
        }
    }

    /// SD-12: off by default, and then the deck is never opened.
    void offByDefault() {
        QVERIFY(!settings->on());
        QVERIFY(!deck->enabled());
        QVERIFY(!dev);
        QVERIFY(deck->faces().isEmpty());
    }

    /// SD-02, SD-11, SD-14: on, the deck shows the keys of the In-game view, every key, at the set brightness.
    void onShowsTheKeys() {
        settings->setBrightness(50);
        deck->setEnabled(true);
        QVERIFY(dev);
        QVERIFY(deck->enabled() && deck->deckConnected() && deck->ovcpConnected());
        QCOMPARE(dev->brightness, 50);
        QCOMPARE(dev->sent, Deck::Keys);
        for (const QImage &img : dev->images)
            QCOMPARE(img.size(), QSize(Deck::Size, Deck::Size));
        QCOMPARE(face(0).label, QString("Home goal"));
        QVERIFY(face(0).lit);
        QCOMPARE(face(0).sub, QString("1:52 left"));
        QCOMPARE(face(1).sub, QString("Cued · Unstoppable"));
        QCOMPARE(face(2).label, QString("Goal horn"));
        QCOMPARE(face(Deck::Announce).sub, QString("Hold · to 20%"));
        // a key whose face did not change is not sent again
        deck->draw(); // the time left may have gone on since
        const int sent = dev->sent;
        const auto before = deck->faces();
        deck->draw();
        const auto after = deck->faces();
        int changed = 0;
        for (int k = 0; k < after.size(); ++k)
            changed += after[k] != before[k];
        QCOMPARE(dev->sent, sent + changed);
        settings->setBrightness(100);
        QCOMPARE(dev->brightness, 100);
    }

    /// SD-11, SD-13: a press goes out on the app's own connection, REQ-tagged, as the In-game screen's would.
    void pressesGoOutOnTheAppsConnection() {
        deck->setEnabled(true);
        const int connections = fake->sockets.size();
        dev->press(1, true);
        dev->press(1, false);
        QVERIFY(gotCommand("PLAY 1-50"));
        dev->press(0, true);
        QVERIFY(gotCommand("STOP 1-60 MIX 800"));
        dev->press(2, true);
        QVERIFY(gotCommand("PLAY 2-20"));
        dev->press(Deck::Announce, true);
        QVERIFY(gotCommand("MIXER 1 DUCK 0.20 300"));
        QVERIFY(gotCommand("MIXER 2 DUCK 0.20 300"));
        // the In-game screen's Announce level is the deck's too
        game->setDuck(35);
        QTRY_COMPARE(face(Deck::Announce).sub, QString("Hold · to 35%"));
        QCOMPARE(fake->sockets.size(), connections);  // no second connection
        for (const QString &l : fake->lines)
            if (l.contains("PLAY 1-50"))
                QVERIFY2(l.startsWith("REQ "), qPrintable(l));
    }

    /// SD-27: while the Headphones key is held a shortcut is listened to and not played; let go, it plays again.
    void headphonesHeld() {
        const auto phones = [&](const QJsonValue &fg) {
            fake->headphones = {{"player", QJsonObject{{"name", "Headphones"}, {"foreground", fg}}}};
            fake->push("LANE", R"({"seq":1,"layer":"1-20"})"); // the lanes are read again
        };
        phones(QJsonValue::Null);
        QTRY_VERIFY(!game->headphones().isEmpty());
        deck->setEnabled(true);
        deck->setKey(Deck::Announce, "headphones");
        QTRY_COMPARE(face(Deck::Announce).sub, QString("Hold to listen"));
        dev->press(Deck::Announce, true);
        QCOMPARE(face(Deck::Announce).sub, QString("Press a shortcut"));
        dev->press(1, true);
        dev->press(1, false);
        QVERIFY(gotCommand("LOADBG PFL goals/unstoppable SEEK 0"));
        QVERIFY(gotCommand("PLAY PFL"));
        phones(QJsonObject{{"clip", "goals/unstoppable"}, {"position", 0}, {"length", 60000}, {"paused", false}});
        QTRY_COMPARE(face(1).sub, QString("In headphones"));
        dev->press(Deck::Announce, false); // it goes on
        QTest::qWait(50);
        QCOMPARE(fake->commands().filter("CLEAR PFL").size(), 1);
        QVERIFY(!fake->commands().contains("PLAY 1-50"));
        // a press of it alone: silence
        dev->press(Deck::Announce, true);
        dev->press(Deck::Announce, false);
        QTRY_COMPARE(fake->commands().filter("CLEAR PFL").size(), 2);
        dev->press(1, true);
        QVERIFY(gotCommand("PLAY 1-50"));
        dev->press(1, false);
        // the headphones button of the screen is the deck's too, and the key held is the screen's
        const auto sent = [&](const QString &c) { return fake->commands().count(c); };
        const auto real = sent("PLAY 1-50"), heard = sent("PLAY PFL");
        game->setListening(true);
        QTRY_COMPARE(face(Deck::Announce).sub, QString("Press a shortcut"));
        dev->press(1, true);
        dev->press(1, false);
        QTRY_COMPARE(sent("PLAY PFL"), heard + 1);
        QCOMPARE(sent("PLAY 1-50"), real);
        game->setListening(false);
        dev->press(Deck::Announce, true);
        QVERIFY(game->listening());
        deck->setEnabled(false); // unplugged while it is held
        QVERIFY(!game->listening());
    }

    /// SD-20: Announce lowers the music while its key is down and brings it back when let go, also for
    /// a tap quicker than the server's event, and whatever the setting says by then.
    void announceWhileHeld() {
        QCOMPARE(settings->announce(), QString("hold")); // the default
        deck->setEnabled(true);
        QCOMPARE(face(Deck::Announce).sub, QString("Hold · to 20%"));
        dev->press(Deck::Announce, true);
        QVERIFY(gotCommand("MIXER 1 DUCK 0.20 300"));
        QVERIFY(gotCommand("MIXER 2 DUCK 0.20 300"));
        QVERIFY(!fake->commands().contains("MIXER 1 DUCK 1.0 800"));
        // the screen says how it comes back: by letting go
        fake->push("MIXER", R"({"seq":1,"channel":1,"property":"DUCK","level":0.2,"duration":300})");
        QTRY_COMPARE(game->announce().value("sub").toString(), QString("Music at 20% while the deck's key is held"));
        dev->press(Deck::Announce, false);  // the server has not said the music is back
        QVERIFY(gotCommand("MIXER 1 DUCK 1.0 800"));
        QVERIFY(gotCommand("MIXER 2 DUCK 1.0 800"));
        fake->lines.clear();
        dev->press(Deck::Announce, true);
        settings->setAnnounce("toggle");
        dev->press(Deck::Announce, false);
        QVERIFY(gotCommand("MIXER 1 DUCK 1.0 800"));
        QCOMPARE(Control(settings->json()).announce(), QString("toggle"));
        settings->setAnnounce("sometimes");
        QCOMPARE(settings->announce(), QString("toggle"));
    }

    /// SD-20: a deck unplugged or switched off with Announce held brings the music back.
    void announceHeldWhenTheDeckGoes() {
        settings->setAnnounce("hold");
        deck->setEnabled(true);
        dev->press(Deck::Announce, true);
        QVERIFY(gotCommand("MIXER 1 DUCK 0.20 300"));
        dev->plug(false);
        QVERIFY(gotCommand("MIXER 1 DUCK 1.0 800"));
        dev->plug(true);
        fake->lines.clear();
        dev->press(Deck::Announce, true);
        QVERIFY(gotCommand("MIXER 1 DUCK 0.20 300"));
        deck->setEnabled(false);
        QVERIFY(gotCommand("MIXER 1 DUCK 1.0 800"));
    }

    /// SD-28: with a microphone the key is held to talk, whatever the setting, and lets go when the deck is switched off.
    void announceTalks() {
        struct Mic : OvcpGame::Talker {
            QList<bool> held;
            bool ready() const override { return true; }
            void hold(bool down) override { held << down; }
        } mic;
        settings->setAnnounce("toggle");
        game->setTalker(&mic);
        deck->setEnabled(true);
        dev->press(Deck::Announce, true);
        dev->press(Deck::Announce, false);
        QCOMPARE(mic.held, QList<bool>({true, false}));
        dev->press(Deck::Announce, true);
        deck->setEnabled(false);
        QCOMPARE(mic.held, QList<bool>({true, false, true, false}));
        QVERIFY(!fake->commands().join('\n').contains("DUCK"));
        game->setTalker(nullptr);
    }

    /// SD-20: at quit the last command leaves before the connection closes.
    void announceHeldAtQuit() {
        settings->setAnnounce("hold");
        deck->setEnabled(true);
        dev->press(Deck::Announce, true);
        QVERIFY(gotCommand("MIXER 1 DUCK 0.20 300"));
        // This server is on the client's own thread, so it reads only once the client has gone. Writing then, an answer or one
        // still on its way out, resets the connection, and Windows drops the lines not read yet: so it has said all it has
        // to say, and answers no more. The next test has a server that answers meanwhile, as the real one does.
        QVERIFY(gotCommand("MIXER 2 DUCK 0.20 300"));
        QTRY_COMPARE(fake->sockets.last()->bytesToWrite(), 0);
        fake->mute = true;
        deck->stop();
        client->stop();
        QVERIFY(gotCommand("MIXER 2 DUCK 1.0 800"));
    }

    /// SD-20: the same as the app does it, where the client is destroyed without being stopped, and with a server that
    /// answers meanwhile: it does not take long.
    void announceHeldAtQuitOfTheApp() {
        QThread thread;
        QObject there;
        QByteArray heard;
        quint16 port = 0;
        there.moveToThread(&thread);
        thread.start();
        QTcpServer *server = nullptr;
        QMetaObject::invokeMethod(&there, [&] {
            server = new QTcpServer;
            server->listen(QHostAddress::LocalHost);
            port = server->serverPort();
            connect(server, &QTcpServer::newConnection, server, [&] {
                QTcpSocket *s = server->nextPendingConnection();
                connect(s, &QTcpSocket::readyRead, s, [&heard, s] {
                    while (s->canReadLine()) {
                        const QByteArray l = s->readLine();
                        heard += l;
                        s->write("RES " + l.split(' ').value(1) + " 202 OK\r\n");
                    }
                });
            });
        }, Qt::BlockingQueuedConnection);
        auto *c = new OvcpClient;
        c->setName("quits");
        c->setAddress(QString("127.0.0.1:%1").arg(port));
        c->start();
        QTRY_VERIFY(c->connected());
        c->request("MIXER 1 DUCK 0.9 800");
        c->request("MIXER 2 DUCK 0.9 800");
        QElapsedTimer t;
        t.start();
        delete c;
        const qint64 took = t.elapsed();
        QMetaObject::invokeMethod(&there, [&] { delete server; }, Qt::BlockingQueuedConnection);
        thread.quit();
        thread.wait();
        QVERIFY2(heard.contains("MIXER 2 DUCK 0.9 800"), heard);
        QVERIFY2(took < 300, qPrintable(QString::number(took)));
    }

    /// SD-20: let go while the server is away, or unanswered when it went, the music comes back once it is there again.
    void announceLetGoWithoutTheServer() {
        settings->setAnnounce("hold");
        deck->setEnabled(true);
        dev->press(Deck::Announce, true);
        QVERIFY(gotCommand("MIXER 1 DUCK 0.20 300"));
        fake->drop();
        QTRY_VERIFY(!deck->ovcpConnected());
        dev->press(Deck::Announce, false);
        QVERIFY(!fake->commands().contains("MIXER 1 DUCK 1.0 800"));
        QVERIFY(gotCommand("MIXER 1 DUCK 1.0 800", 8000));

        fake->lines.clear();
        fake->mute = true;
        dev->press(Deck::Announce, true);
        dev->press(Deck::Announce, false);
        QVERIFY(gotCommand("MIXER 2 DUCK 1.0 800"));
        fake->lines.clear();
        fake->mute = false;
        fake->drop();
        QVERIFY(gotCommand("MIXER 2 DUCK 1.0 800", 8000));
        QTest::qWait(300);
        QCOMPARE(fake->commands().count("MIXER 2 DUCK 1.0 800"), 1);
    }

    /// SD-25: a key of one's own sends its lines in order on the app's connection; an error shows on it for a moment.
    void commandsOfOnesOwn() {
        deck->setEnabled(true);
        deck->setCommands(0, "Horn", "horn", "PLAY 1-50"); // not a commands key: nothing changes
        QCOMPARE(face(0).label, QString("Home goal"));
        deck->setKey(0, "commands");
        deck->setCommands(0, "Horn", "horn", "PLAY 2-20 sfx/goal-horn\nLOADBG 1-50 no/such\nPLAY 1-50");
        QCOMPARE(face(0).label, QString("Horn"));
        QCOMPARE(Control(settings->json()).keys().value("0,0").toObject().value("icon").toString(), QString("horn"));
        fake->refuse = "LOADBG";
        fake->lines.clear();
        dev->press(0, true);
        dev->press(0, false);
        QVERIFY(gotCommand("PLAY 1-50"));
        QCOMPARE(fake->commands().filter(QRegularExpression("^(PLAY|LOADBG)")),
                 (QStringList{"PLAY 2-20 sfx/goal-horn", "LOADBG 1-50 no/such", "PLAY 1-50"}));
        QTRY_COMPARE(face(0).sub, QString("Error 404"));
        QCOMPARE(face(0).color, QString("danger"));
        QTRY_COMPARE_WITH_TIMEOUT(face(0).sub, QString(), StreamDeck::ErrorMs + 1000);
        // pressed again before the answer came: the error of the press before is not this one's
        deck->setCommands(0, "Horn", "horn", "LOADBG 1-50 no/such");
        dev->press(0, true);
        dev->press(0, false);
        deck->setCommands(0, "Horn", "horn", "PLAY 1-50");
        fake->lines.clear();
        dev->press(0, true);
        dev->press(0, false);
        QVERIFY(gotCommand("PLAY 1-50"));
        QTest::qWait(200);
        QCOMPARE(face(0).sub, QString());
        // another function and back: what was written is still there
        deck->setKey(0, "pause");
        deck->setKey(0, "commands");
        QCOMPARE(face(0).label, QString("Horn"));
    }

    /// SD-14, SD-17: the keys follow the server's events within a second.
    void keysFollowTheServer() {
        deck->setEnabled(true);
        QJsonObject chans = fake->channels;
        QJsonObject ch1 = chans["1"].toObject(), layers = ch1["layers"].toObject(), away = layers["50"].toObject();
        away["foreground"] = QJsonObject{{"clip", "goals/unstoppable"}, {"position", 0}, {"length", 60000}, {"paused", false}};
        away["background"] = QJsonValue();
        away["color"] = "#aa3311";
        layers["50"] = away;
        ch1["layers"] = layers;
        chans["1"] = ch1;
        fake->channels = chans;
        fake->push("PLAY", R"({"layer":"1-50","clip":"goals/unstoppable"})");
        QTRY_VERIFY_WITH_TIMEOUT(face(1).lit, 1000);
        QCOMPARE(face(1).color, QString("#aa3311"));
        QVERIFY(face(1).sub.endsWith(" left"));
        fake->push("MIXER", R"({"channel":1,"property":"DUCK","level":0.2,"duration":300})");
        QTRY_VERIFY_WITH_TIMEOUT(face(Deck::Announce).lit, 1000);
    }

    /// SD-11: without the server every key is gray and does nothing.
    void withoutTheServerNothingActs() {
        deck->setEnabled(true);
        fake->server.close();
        fake->drop();
        QTRY_VERIFY(!deck->ovcpConnected());
        QTRY_COMPARE(face(Deck::NowLane).sub, QString("Not connected"));
        for (const Deck::Face &f : deck->faces())
            QVERIFY(!f.press && !f.lit);
        const int before = fake->lines.size();
        dev->press(1, true);
        QTest::qWait(200);
        QCOMPARE(fake->lines.size(), before);
    }

    /// SD-07: the skin is the app's setting; another skin draws every key again.
    void skinRedrawsEveryKey() {
        deck->setEnabled(true);
        const QImage before = dev->images[0];
        const int sent = dev->sent;
        settings->setSkin("solarized-light");
        QCOMPARE(dev->sent, sent + Deck::Keys);
        QVERIFY(dev->images[0] != before);
        QCOMPARE(dev->images[0], Deck::image(face(0), "solarized-light"));
    }

    /// SD-12: off, the keys go blank and the deck is let go.
    void offBlanksAndLetsGo() {
        QList<QImage> last;
        bool closed = false;
        deck->setFactory([&] { return dev = new KeptDeck(&last, &closed); });
        deck->setEnabled(true);
        QCOMPARE(dev->images[0], Deck::image(face(0), settings->skin()));
        deck->setEnabled(false);
        QVERIFY(!dev);
        QVERIFY(closed);
        QVERIFY(!deck->enabled());
        const QImage blank = Deck::image(Deck::Face{}, settings->skin());
        QCOMPARE(last.size(), Deck::Keys);
        for (const QImage &img : last)
            QCOMPARE(img, blank);
    }

    /// SD-02: a deck unplugged and plugged back is shown as such, and gets its keys.
    void plugAndUnplug() {
        deck->setEnabled(true);
        dev->plug(false);
        QVERIFY(!deck->deckConnected());
        dev->plug(true);
        QVERIFY(deck->deckConnected());
    }

    /// SD-24: the grid is as large as the deck plugged in until a size is chosen; the deck shows its upper left part; keys
    /// left out by a smaller grid come back with a larger one; Announce held works on whatever key it is put.
    void oneGridForEveryDeck() {
        deck->setEnabled(true);
        QCOMPARE(QSize(deck->cols(), deck->rows()), QSize(8, 4));
        QCOMPARE(deck->plugged().value("name").toString(), QString("Stream Deck XL"));
        QSignalSpy grid(deck, &StreamDeck::gridChanged);
        dev->setModel("mini");
        QVERIFY(!grid.isEmpty());
        QCOMPARE(QSize(deck->cols(), deck->rows()), QSize(3, 2));
        QTRY_COMPARE(deck->faces().size(), 6);
        QCOMPARE(face(4).label, QString("Announce"));
        deck->swapKeys(4, 0);
        QTRY_COMPARE(face(0).label, QString("Announce"));
        dev->press(0, true);
        QVERIFY(gotCommand("MIXER 1 DUCK 0.20 300"));
        dev->press(0, false);
        QVERIFY(gotCommand("MIXER 1 DUCK 1.0 800"));
        deck->setKey(5, "fly");
        QCOMPARE(deck->grid()[5].fn, QString("stop-now"));

        // a larger grid than the deck: its upper left part, and a press is the key's own
        deck->setSize(5, 3);
        QVERIFY(deck->sized());
        QCOMPARE(deck->grid().size(), 15);
        QCOMPARE(face(0).label, QString("Announce"));
        QCOMPARE(face(5).label, QString("Stop now"));
        QVERIFY(deck->grid()[3].fn.isEmpty());
        deck->setKey(3, "pause");
        deck->setKey(6, "stop-music");
        QTRY_COMPARE(face(4).label, QString("Stop music"));
        // smaller than the deck: the rest is dark and does nothing
        deck->setSize(1, 1);
        QTRY_VERIFY(face(1).blank() && face(4).blank());
        fake->lines.clear();
        dev->press(4, true);
        QTest::qWait(100);
        QVERIFY(fake->commands().filter("STOP").isEmpty());
        deck->setSize(5, 3);
        QCOMPARE(deck->grid()[3].fn, QString("pause"));
        deck->setSize(99, 99);
        QCOMPARE(deck->grid().size(), Deck::Keys);

        deck->setSize(0, 0);
        QCOMPARE(deck->grid().size(), 6);
        deck->resetLayout();
        QCOMPARE(deck->grid(), Deck::standard(3, 2));
        QVERIFY(Control(settings->json()).keys().isEmpty());
        dev->setModel("xl");
        QTRY_COMPARE(deck->faces().size(), 32);
        // what the game does is no change of the grid: the editor's keys are not made again under a drag
        grid.clear();
        fake->push("MIXER", R"({"channel":1,"property":"DUCK","level":0.2,"duration":300})");
        QTRY_VERIFY(face(Deck::Announce).lit);
        QCOMPARE(grid.count(), 0);
    }

    /// SD-24: the layout set for a size before there was one grid is taken over, without the keys that are gone.
    void aLayoutFromBeforeIsKept() {
        delete std::exchange(deck, nullptr);
        delete std::exchange(settings, nullptr);
        settings = new Control({{"layouts-before", QJsonObject{{"mini", "announce,pad,score,,stop-now,new-game"}}}});
        deck = new StreamDeck(client, game, settings);
        deck->setFactory([this] { return dev = new FakeDeck; });
        deck->setEnabled(true);
        QCOMPARE(deck->grid(), Deck::standard());
        dev->setModel("mini");
        QCOMPARE(deck->grid(), (Deck::Bindings{"announce", "pad", "", "", "stop-now", ""}));
        deck->setKey(2, "pause");
        QCOMPARE(deck->grid(), (Deck::Bindings{"announce", "pad", "pause", "", "stop-now", ""}));
        deck->resetLayout();
        QCOMPARE(deck->grid(), Deck::standard(3, 2));
    }

    /// DC-91: on Windows Elgato's own app has the deck first, and Setup says what to do.
    void saysWhoHasTheDeck() {
#ifdef Q_OS_WIN
        QVERIFY(HidDeck::runs("TST_streamdeck.exe")); // this test itself
        QVERIFY(HidDeck::cannotOpen().contains("Close the Stream Deck app"));
#else
        QVERIFY(HidDeck::cannotOpen().contains("udev"));
#endif
        QVERIFY(!HidDeck::runs("no-such-program.exe"));
    }

    /// SD-01, SD-22: what the driver sends. The XL takes a JPEG turned half round; the Mini a BMP turned a quarter and mirrored.
    void aKeysPictureIsAsTheModelTakesIt() {
        QImage img(96, 96, QImage::Format_RGB32);
        img.fill(Qt::black);
        for (int y = 0; y < 20; ++y)
            for (int x = 0; x < 20; ++x)
                img.setPixelColor(x, y, Qt::white);
        const QByteArray xl = HidDeck::picture("xl", img);
        QVERIFY(xl.startsWith("\xff\xd8"));
        QImage back;
        QVERIFY(back.loadFromData(xl, "JPG"));
        QCOMPARE(back.size(), QSize(96, 96));
        QVERIFY(back.pixelColor(92, 92).lightness() > 200); // the top left corner is now bottom right
        QVERIFY(back.pixelColor(3, 3).lightness() < 50);
        const QByteArray mini = HidDeck::picture("mini", img);
        QVERIFY(mini.startsWith("BM"));
        QVERIFY(back.loadFromData(mini, "BMP"));
        QCOMPARE(back.size(), QSize(80, 80));
        QVERIFY(back.pixelColor(3, 3).lightness() > 200);
        QVERIFY(back.pixelColor(76, 76).lightness() < 50);
        QVERIFY(HidDeck::picture("none", img).isEmpty());
    }
};

QTEST_MAIN(TestStreamDeck)
#include "tst_streamdeck.moc"
