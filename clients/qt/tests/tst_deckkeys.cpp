// The Stream Deck's keys (SD-02, SD-10, SD-13, SD-14, SD-17, SD-18, SD-21, SD-24 to SD-26): the layout, every key's commands and faces
// from an OVCP state, the lane checks. Ported from the Rust deck crate's tests (keys.rs, face.rs, ovcp.rs) with #81.
#include "deckkeys.h"
#include "deckrender.h"

#include <QDir>

#include <QJsonArray>
#include <QJsonDocument>
#include <QTest>

using namespace Deck;

namespace {

QJsonObject lane(const QString &name) {
    return QJsonObject{{"name", name}, {"resume", false}, {"auto", false}, {"mix", 0}, {"volume", 1.0}, {"foreground", QJsonValue()},
                       {"suspended", QJsonValue()}, {"background", QJsonValue()}, {"waiting", QJsonArray()}, {"played", QJsonArray()},
                       {"starts", QJsonObject()}};
}

/// The lanes of `setup standard` (no COLOR or ICON), with a cue on Home goal and two more in the group of the effects,
/// one with its horn.
struct Fixture {
    QJsonObject ch1, ch2;

    Fixture() {
        QJsonObject home = lane("Home goal");
        home["background"] = QJsonObject{{"clip", "goals/rock-the-rink"}, {"seek", 0}, {"length", 95000}, {"hot", true}};
        QJsonObject horn = lane("Air horn");
        horn["background"] = QJsonObject{{"clip", "sfx/air-horn"}, {"seek", 0}, {"length", 3000}};
        ch1 = {{"10", lane("Intermission")}, {"20", lane("Break music")}, {"30", lane("Power play")},
               {"40", lane("Penalty")}, {"50", lane("Away goal")}, {"60", home}};
        ch2 = {{"10", lane("Crowd SFX")}, {"20", horn}, {"30", lane("Siren")}};
    }
    void set(int ch, const QString &layer, const QString &key, const QJsonValue &v) {
        QJsonObject &c = ch == 1 ? ch1 : ch2;
        QJsonObject l = c.value(layer).toObject();
        l[key] = v;
        c[layer] = l;
    }
    QJsonObject channels(double duck1 = 1.0, double duck2 = 1.0) const {
        return {{"1", QJsonObject{{"mastervolume", 1.0}, {"duck", duck1}, {"layers", ch1}}},
                {"2", QJsonObject{{"mastervolume", 1.0}, {"duck", duck2}, {"layers", ch2}}}};
    }
    State state(double duck1 = 1.0, double duck2 = 1.0) const { return State::from(channels(duck1, duck2)); }
};

QJsonObject song(const QString &clip, qint64 pos, qint64 len, bool paused = false) {
    return {{"clip", clip}, {"position", pos}, {"length", len}, {"paused", paused}};
}

QStringList now(const QStringList &c) { return c; }

} // namespace

class TestDeckKeys : public QObject {
    Q_OBJECT
private slots:
    void mmssRoundsUp() {
        QCOMPARE(mmss(80), QString("1:20"));
        QCOMPARE(mmss(79.2), QString("1:20"));
        QCOMPARE(mmss(0), QString("0:00"));
        QCOMPARE(mmss(-3), QString("0:00"));
        QCOMPARE(mmss(1200), QString("20:00"));
    }

    /// SD-17: a lane's colour and icon are taken only when they are what OVCP allows.
    void laneColoursAndIconsAreChecked() {
        QCOMPARE(color("#4A7BD0").value_or(""), QString("#4a7bd0"));
        for (const char *bad : {"red", "#abc", "#12345g", "4a7bd0", "#4a7bd0ff", "url(#x)"})
            QVERIFY2(!color(bad), bad);
        QCOMPARE(icon("horn").value_or(""), QString("horn"));
        QCOMPARE(icon("M4 4h16v16H4z").value_or(""), QString("M4 4h16v16H4z"));
        QCOMPARE(icon("m12 3 2.7 5.6-1e1,2Z").value_or(""), QString("m12 3 2.7 5.6-1e1,2Z"));
        for (const char *bad : {"", "M", "goal", "Horn", "<script>", "M4 4\"/><script>", "M4 4h16 url(x)", "4 4h16", "M1 1 &amp;"})
            QVERIFY2(!icon(bad), bad);
        QVERIFY2(!icon("M" + QString("1 ").repeated(1500)), "too long");
    }

    void blankIsNothingShown() {
        QVERIFY(Face{}.blank());
        Face f;
        f.big = "2–1";
        QVERIFY(!f.blank());
    }

    /// SD-27: the Headphones key: gray without headphones, lit while it is held or something is heard; the shortcut heard says so.
    void theHeadphonesKey() {
        const State s = Fixture().state();
        View v{&s, true, 20, false, {"headphones", "pad"}};
        QCOMPARE(faces(v)[0].label, QString("Headphones"));
        QVERIFY(faces(v)[0].gray && !faces(v)[0].lit);
        QCOMPARE(faces(v)[0].sub, QString("None set up"));
        v.ears = true;
        QVERIFY(!faces(v)[0].gray && !faces(v)[0].lit);
        QCOMPARE(faces(v)[0].sub, QString("Hold to listen"));
        v.listening = true;
        QVERIFY(faces(v)[0].lit);
        QCOMPARE(faces(v)[0].sub, QString("Press a shortcut"));
        v.listening = false;
        v.hearing = true;
        v.heard = "1-60";
        QCOMPARE(faces(v)[0].sub, QString("Press to stop"));
        QCOMPARE(faces(v)[1].sub, QString("In headphones"));
        QVERIFY(!standard(8, 4).contains("headphones")); // nobody's keys move by themselves
    }

    /// SD-34: the alert key: gray without one, else its words and the time left, bright and not in turn.
    void theAlertKey() {
        const State s = State::from({});
        View v{&s, true, 20, false, {"alert"}};
        QVERIFY(faces(v)[0].gray && faces(v)[0].label == "Alerts");
        v.alert = "Entrance", v.alertTime = "1:59";
        QVERIFY(!faces(v)[0].gray && !faces(v)[0].lit);
        QVERIFY(faces(v)[0].label == "Entrance" && faces(v)[0].big == "1:59");
        v.flash = true;
        QVERIFY(faces(v)[0].lit);
        QVERIFY(action(v, 0).isEmpty());
        QVERIFY(Fns.contains("alert") && !standard(8, 4).contains("alert"));
    }

    /// SD-29: the transitions: the symbol alone, the armed one lit; the one in turn shows what is armed and arms the next.
    void theTransitionKeys() {
        const State s = Fixture().state();
        View v{&s, true, 20, false, {"arm-cut", "arm-crossfade", "arm-beat", "arm-next"}};
        const auto lit = [&] { QStringList l; for (const Face &f : faces(v)) l << (f.lit ? f.icon : QString()); return l; };
        QCOMPARE(lit(), QStringList({"tcut", "", "", "tcut"})); // as a server without it plays
        QCOMPARE(action(v, 1), QStringList{"TRANSITION ARM CROSSFADE 4000"});
        QCOMPARE(action(v, 2), QStringList{"TRANSITION ARM BEAT 8"});
        QCOMPARE(action(v, 3), QStringList{"TRANSITION ARM CROSSFADE 4000"});
        v.transition = {{"kind", "beat"}, {"beats", 8}};
        QCOMPARE(lit(), QStringList({"", "", "tbeat", "tbeat"}));
        QCOMPARE(action(v, 3), QStringList{"TRANSITION ARM CUT"});
        QVERIFY(faces(v)[0].label.isEmpty());
        // where they come: the XL's lowest row; smaller decks keep their keys
        const Bindings xl = standard(8, 4);
        QCOMPARE(xl[24].fn, QString("arm-cut"));
        QCOMPARE(xl[25].fn, QString("arm-crossfade"));
        QCOMPARE(xl[26].fn, QString("arm-beat"));
        QCOMPARE(xl[14].fn, QString());
        QCOMPARE(xl[15].fn, QString("stop-now"));
        for (const Binding &b : standard(5, 3))
            QVERIFY(!b.fn.startsWith("arm-"));
        // a key that was Hand over
        QCOMPARE(Binding::from({{"fn", "hand-over"}}).fn, QString("arm-next"));
    }

    /// SD-03, SD-13, SD-18: the lanes on the pad keys, group by group, the highest layer first (#264: sound effects as any other).
    void lanesGoOnThePadsByRole() {
        const State s = Fixture().state();
        const QStringList p = pads(s);
        QCOMPARE(p.mid(0, 8), QStringList({"1-60", "1-50", "1-40", "1-30", "1-20", "1-10", "2-30", "2-20"}));
        QCOMPARE(p.mid(More, 2), QStringList({"2-10", ""}));
        const QList<Face> k = faces({&s});
        QCOMPARE(k[0].label, QString("Home goal"));
        QCOMPARE(k[0].sub, QString("Cued · Rock The Rink"));
        QCOMPARE(k[0].icon, QString("goal"));
        QCOMPARE(k[0].color, QString("home"));
        QVERIFY2(k[1].gray && k[1].sub == "Nothing cued", "an empty lane is gray");
        QVERIFY(k[6].label == "Siren" && k[6].gray);
        QCOMPARE(k[7].label, QString("Air horn"));
        QCOMPARE(k[7].icon, QString("play"));
        QVERIFY(!k[7].gray);
        QCOMPARE(k[More].label, QString("Crowd SFX"));
        QCOMPARE(k[More].icon, QString("puck"));
        QVERIFY(k[More + 1].blank());
    }

    /// SD-21: the keys follow the app's order and leave its hidden pads out.
    void theKeysFollowTheAppsOrder() {
        State s = Fixture().state();
        s.shown = QStringList({"1-20", "1-60", "2-30", "2-20"});
        const QStringList p = pads(s);
        QCOMPARE(p.mid(0, 8), QStringList({"1-20", "1-60", "2-30", "2-20", "", "", "", ""}));
    }

    /// SD-24: every grid has a standard layout, with Stop music and, where there is room for two keys, Stop now; "pad" keys
    /// take the lanes.
    void everyGridHasAStandardLayout() {
        QCOMPARE(model("mini").keys(), 6);
        QCOMPARE(model("pedal").px, 0);
        QCOMPARE(model("nope").id, QString("xl"));
        for (int c = 1; c <= Cols; ++c)
            for (int r = 1; r <= Rows; ++r) {
                const Bindings b = standard(c, r);
                QCOMPARE(b.size(), c * r);
                QVERIFY(b.contains(Binding("stop-music")));
                QVERIFY(c == 1 || b.contains(Binding("stop-now")) || (c == 3 && r == 1));
            }
        const State s = Fixture().state();
        const View mini{&s, true, 20, false, standard(3, 2)};
        const QList<Face> k = faces(mini);
        QCOMPARE(k.size(), 6);
        QCOMPARE(k[0].label, QString("Home goal"));
        QCOMPARE(k[2].label, QString("Penalty"));
        QCOMPARE(k[3].label, QString("Stop music"));
        QCOMPARE(k[4].label, QString("Announce"));
        QCOMPARE(action(mini, 0), now({"PLAY 1-60"}));
        QVERIFY(action(mini, 4).first().startsWith("MIXER 1 DUCK"));
        QCOMPARE(action(mini, 6), QStringList());
        // 15 keys: 5 lane pads, then those left over on the bottom row
        const QStringList p = pads(s, standard(5, 3));
        QCOMPARE(p.mid(0, 5), (QStringList{"1-60", "1-50", "1-40", "1-30", "1-20"}));
        QCOMPARE(p.mid(10, 5), (QStringList{"1-10", "2-30", "2-20", "2-10", ""}));
        // the editor's: Announce first, a pad
        const View mine{&s, true, 20, false, {"announce", "pad", "", "stop-now"}};
        const QList<Face> m = faces(mine);
        QCOMPARE(m[0].label, QString("Announce"));
        QCOMPARE(m[1].label, QString("Home goal"));
        QVERIFY(m[2].blank());
        QCOMPARE(mine.fn(0), QString("announce"));
    }

    /// SD-26: no key sets the score, the clock or the period, or starts a new game; a layout from before keeps the rest.
    void noKeysForTheGame() {
        for (const char *gone : {"home-up", "home-down", "score", "away-up", "away-down", "clock", "period", "new-game"})
            QVERIFY2(!Fns.contains(gone), gone);
        QCOMPARE(fromBefore("mini", {"announce", "pad", "score", "", "stop-now", "home-up"}), (Bindings{"announce", "pad", "", "", "stop-now", ""}));
        QVERIFY(fromBefore("mini", {"announce", "pad"}).isEmpty());
        // the keys of the sound effects are shortcuts as the others (#264)
        QCOMPARE(Binding::from({{"fn", "sfx"}}), Binding("pad"));
        QCOMPARE(fromBefore("mini", {"pad", "sfx", "", "", "", ""})[1], Binding("pad"));
        QCOMPARE(Binding::from({{"fn", "new-game"}}), Binding());
    }

    /// SD-25: a key of one's own sends its OVCP lines in order, and shows its name and icon.
    void aKeyWithCommandsOfItsOwn() {
        const State s = Fixture().state();
        Binding b("commands");
        View v{&s, true, 20, false, {b}};
        QVERIFY(faces(v)[0].gray);
        QCOMPARE(faces(v)[0].label, QString("Commands"));
        QCOMPARE(action(v, 0), QStringList());
        b.name = "Horn, then \"Goal\"";
        b.icon = "horn";
        b.commands = "PLAY 2-20 sfx/air-horn\n\n  PLAY 1-60 \r\n";
        QCOMPARE(Binding::from(b.json()), b);
        v.keys = {b};
        QCOMPARE(action(v, 0), (QStringList{"PLAY 2-20 sfx/air-horn", "PLAY 1-60"}));
        const Face f = faces(v)[0];
        QCOMPARE(f.label, b.name);
        QCOMPARE(f.icon, QString("horn"));
        QVERIFY(f.press && !f.gray);
        v.connected = false;
        QCOMPARE(action(v, 0), QStringList());
        QVERIFY(faces(v)[0].gray);
        QCOMPARE(Binding::from({{"fn", "commands"}, {"icon", "<script>"}}).icon, QString());
    }

    /// SD-13, SD-18: a tap plays a lane; on a playing one it stops it with a fade, in every group the same.
    void padsSendWhatTheWebScreenSends() {
        Fixture f;
        State s = f.state();
        View v{&s};
        QCOMPARE(action(v, 0), now({"PLAY 1-60"}));
        QCOMPARE(action(v, 1), QStringList());
        QCOMPARE(action(v, 7), now({"PLAY 2-20"}));
        QCOMPARE(action(v, 6), QStringList());

        f.set(1, "60", "foreground", song("goals/rock-the-rink", 5000, 95000));
        f.set(1, "20", "suspended", song("pause/organ", 1000, 60000));
        f.set(2, "10", "background", QJsonObject{{"clip", "sfx/make-some-noise"}, {"seek", 0}, {"length", 4000}});
        f.set(2, "20", "foreground", song("sfx/air-horn", 0, 3000));
        s = f.state();
        v = {&s};
        QCOMPARE(action(v, 0), now({"STOP 1-60 MIX 800"}));
        QCOMPARE(action(v, 4), now({"PLAY 1-20"}));  // a covered lane plays again
        QCOMPARE(action(v, More), now({"PLAY 2-10"}));
        QCOMPARE(action(v, 7), now({"STOP 2-20 MIX 800"}));
    }

    /// SD-13: Stop music and Stop now go lane by lane, the lowest layer first; Announce ducks every channel and brings
    /// them back; Pause and Resume say what they do.
    void stopAnnounceAndPause() {
        Fixture f;
        State s = f.state();
        View v{&s};
        QCOMPARE(action(v, StopMusic), QStringList());
        QCOMPARE(action(v, Pause), QStringList());
        QCOMPARE(action(v, Announce), now({"MIXER 1 DUCK 0.20 300", "MIXER 2 DUCK 0.20 300"}));
        QList<Face> k = faces(v);
        QVERIFY(k[StopMusic].gray && !k[StopNow].gray && k[Pause].gray); // a fade may still be heard (#280)
        QCOMPARE(action(v, StopNow).size(), 1);
        QCOMPARE(k[Announce].sub, QString("Music to 20%"));

        f.set(1, "60", "foreground", song("goals/rock-the-rink", 5000, 95000));
        f.set(1, "20", "suspended", song("pause/organ", 1000, 60000));
        f.set(2, "10", "foreground", song("sfx/noise", 0, 4000));
        s = f.state(0.2, 0.2);
        v = {&s};
        QCOMPARE(action(v, StopMusic), now({"STOP 1-20 MIX 800", "STOP 1-60 MIX 800", "STOP 2-10 MIX 800"}));
        QCOMPARE(action(v, StopNow), now({"STOP 1-20 MIX 0", "STOP 1-60 MIX 0", "STOP 2-10 MIX 0"}));
        QCOMPARE(action(v, Pause), now({"PAUSE 1-60"}));
        QCOMPARE(action(v, Announce), now({"MIXER 1 DUCK 1.0 800", "MIXER 2 DUCK 1.0 800"}));
        k = faces(v);
        QVERIFY(k[Announce].lit);
        QCOMPARE(k[Announce].label, QString("Announcing"));
        QCOMPARE(k[Announce].color, QString("danger"));
        QCOMPARE(k[Announce].sub, QString("Music at 20%"));

        f.set(1, "60", "foreground", song("goals/rock-the-rink", 5000, 95000, true));
        f.set(2, "10", "foreground", QJsonValue());
        s = f.state();
        v = {&s};
        QCOMPARE(action(v, Pause), now({"RESUME 1-60"}));
        QCOMPARE(faces(v)[Pause].label, QString("Resume"));
    }

    /// SD-14: a pad shows its lane's state: cued, playing with the time left (and lit), covered, paused; now playing.
    void padFacesFollowTheLanes() {
        Fixture f;
        f.set(1, "60", "foreground", song("goals/rock-the-rink", 5000, 95000));
        f.set(1, "20", "suspended", song("pause/organ", 1000, 60000));
        State s = f.state();
        QList<Face> k = faces({&s});
        QVERIFY(k[0].lit);
        QCOMPARE(k[0].sub, QString("1:30 left"));
        QCOMPARE(k[4].sub, QString("Covered"));
        QVERIFY(!k[4].lit);
        QCOMPARE(k[NowLane].label, QString("Home goal"));
        QCOMPARE(k[NowTitle].label, QString("Rock The Rink"));
        QCOMPARE(k[NowLeft].big, QString("1:30"));
        // where the song is now comes from the In-game view (its TIME events), not from the state
        s.position = [](const QString &addr) { return addr == "1-60" ? 15000 : 0; };
        QCOMPARE(faces({&s})[0].sub, QString("1:20 left"));
        s.position = [](const QString &) { return 60000; };
        QCOMPARE(faces({&s})[NowLeft].big, QString("0:35"));
    }

    /// SD-17: a lane key takes the lane's own colour and icon when the server has usable ones, else picks both by
    /// the lane's name.
    void laneKeysTakeTheLanesColourAndIcon() {
        Fixture f;
        f.set(1, "60", "color", "#F0A050");
        f.set(1, "60", "icon", "puck");
        f.set(1, "50", "icon", "M4 4h16v16H4z");
        f.set(1, "40", "color", "red");
        f.set(1, "40", "icon", "<script>alert(1)</script>");
        f.set(1, "30", "icon", "rocket");
        f.set(2, "20", "color", "#f0c94a");
        f.set(2, "20", "icon", "horn");
        State s = f.state();
        QList<Face> k = faces({&s});
        QCOMPARE(qMakePair(k[0].icon, k[0].color), qMakePair(QString("puck"), QString("#f0a050")));
        QCOMPARE(qMakePair(k[1].icon, k[1].color), qMakePair(QString("M4 4h16v16H4z"), QString("away")));
        QCOMPARE(qMakePair(k[2].icon, k[2].color), qMakePair(QString("whistle"), QString("pen")));
        QCOMPARE(k[3].icon, QString("pp"));
        QCOMPARE(qMakePair(k[7].icon, k[7].color), qMakePair(QString("horn"), QString("#f0c94a")));
        QCOMPARE(qMakePair(k[5].icon, k[5].color), qMakePair(QString("zamboni"), QString("ok")));

        f.set(1, "60", "foreground", song("goals/rock-the-rink", 0, 95000));
        s = f.state();
        k = faces({&s});
        QCOMPARE(qMakePair(k[NowLane].icon, k[NowLane].color), qMakePair(QString("puck"), QString("#f0a050")));
        QCOMPARE(k[NowLeft].color, QString("#f0a050"));
    }

    /// SD-17, SD-18: the keys follow the lanes: a new look, a lane that moved to another group (#264), a look taken off.
    void keysFollowLaneChanges() {
        Fixture f;
        f.set(1, "60", "color", "#aa3311");
        f.set(1, "60", "icon", "trophy");
        f.ch1["70"] = f.ch2.take("20");
        State s = f.state();
        QList<Face> k = faces({&s});
        QCOMPARE(qMakePair(k[1].icon, k[1].color), qMakePair(QString("trophy"), QString("#aa3311")));
        QCOMPARE(k[0].label, QString("Air horn"));
        QCOMPARE(action({&s}, 0), now({"PLAY 1-70"}));

        s = Fixture().state();
        k = faces({&s});
        QCOMPARE(qMakePair(k[0].icon, k[0].color), qMakePair(QString("goal"), QString("home")));
        QCOMPARE(k[7].label, QString("Air horn"));
    }

    /// SD-02, SD-10, SD-11: every key that presses maps to an action and only those; without the server nothing acts.
    void pressFlagsMatchTheActions() {
        Fixture f;
        for (bool playing : {false, true}) {
            if (playing)
                f.set(1, "60", "foreground", song("goals/rock-the-rink", 5000, 95000));
            const State s = f.state();
            const View v{&s};
            const QList<Face> k = faces(v);
            for (int key = 0; key < Keys; ++key) {
                const auto a = action(v, key);
                QVERIFY2(!a.isEmpty() == (k[key].press && !k[key].gray), qPrintable(QString("key %1").arg(key)));
            }
        }
        const State s = f.state();
        const View off{&s, false};
        const QList<Face> k = faces(off);
        for (int key = 0; key < Keys; ++key)
            QVERIFY(action(off, key).isEmpty() && !k[key].press);
        QCOMPARE(k[NowLane].sub, QString("Not connected"));
    }

    /// SD-33, with OVDJ_DECK_PNG=DIR to look at: the level meter over a row, and a key on the beat and in a burst.
    void writeMovingKeysWhenAsked() {
        const QString dir = qEnvironmentVariable("OVDJ_DECK_PNG");
        if (dir.isEmpty())
            QSKIP("OVDJ_DECK_PNG is not set");
        QDir().mkpath(dir);
        for (const QString &skin : Skins) {
            for (int c = 0; c < Cols; ++c)
                QVERIFY(image(meterFace(c, Cols, -8, -4), skin).save(QString("%1/%2-meter-%3.png").arg(dir, skin).arg(c)));
            Face f;
            f.label = "Home goal", f.sub = "1:12 left", f.icon = "goal", f.color = "home", f.lit = f.press = true;
            for (int b = 0; b <= 4; ++b) {
                f.beat = b;
                QVERIFY(image(f, skin).save(QString("%1/%2-beat-%3.png").arg(dir, skin).arg(b)));
            }
            f.beat = 0;
            for (int b = 1; b <= 10; ++b) {
                f.burst = b;
                QVERIFY(image(f, skin).save(QString("%1/%2-burst-%3.png").arg(dir, skin).arg(b, 2, 10, QChar('0'))));
            }
        }
    }

    /// With OVDJ_DECK_PNG=DIR, writes every key in every skin to DIR, to look at.
    void writePngsWhenAsked() {
        const QString dir = qEnvironmentVariable("OVDJ_DECK_PNG");
        if (dir.isEmpty())
            QSKIP("OVDJ_DECK_PNG is not set");
        QDir().mkpath(dir);
        Fixture f;
        f.set(1, "60", "foreground", song("goals/rock-the-rink", 5000, 95000));
        f.set(1, "20", "suspended", song("pause/organ", 1000, 60000));
        // the look of the standard game type, and a path icon
        const QList<std::array<const char *, 3>> looks{{"10", "#4ad07a", "loop"}, {"20", "#a99cf0", "pause"}, {"30", "#f0c94a", "bolt"},
                                                        {"40", "#e58bb7", "whistle"}, {"50", "#5fe0d4", "net"}};
        for (const auto &[l, c, i] : looks) {
            f.set(1, l, "color", c);
            f.set(1, l, "icon", i);
        }
        f.set(2, "10", "icon", "crowd");
        f.set(2, "20", "icon", "horn");
        f.set(2, "30", "icon", "M12 3l8 16H4z");
        f.set(2, "30", "color", "#2a3a80");
        const State s = f.state();
        const QList<Face> k = faces({&s});
        for (const QString &skin : Skins)
            for (int i = 0; i < k.size(); ++i)
                QVERIFY(image(k[i], skin).save(QString("%1/%2-%3.png").arg(dir, skin).arg(i, 2, 10, QChar('0'))));
    }
};

QTEST_MAIN(TestDeckKeys)
#include "tst_deckkeys.moc"
