#include "shortcuts.h"

#include <QJsonDocument>
#include <QRandomGenerator>
#include <QTest>

using namespace Shortcuts;

// Requirements: DC-150, DC-151, DC-163, DC-165.
class TestShortcuts : public QObject {
    Q_OBJECT
    static QStringList lanes(int n) {
        QStringList l;
        for (int i = 0; i < n; ++i)
            l << QString("1-%1").arg(10 * (i + 1));
        return l;
    }
    static Shortcut get(const List &l, const QString &id) {
        for (const Shortcut &s : l)
            if (s.id == id)
                return s;
        return {};
    }
private slots:
    /// The six of a game as in the approved picture: two wide ones, Announce as an L, and the three transitions under it (#419).
    void asItComes() {
        const List l = standard(lanes(6));
        QCOMPARE(get(l, "1-10").cells(), QRect(0, 0, 4, 2));
        QCOMPARE(get(l, "1-20").cells(), QRect(0, 2, 4, 2));
        QCOMPARE(get(l, "1-30").cells(), QRect(4, 0, 2, 2));
        QCOMPARE(get(l, "1-40").cells(), QRect(6, 0, 2, 2));
        QCOMPARE(get(l, "1-60").cells(), QRect(6, 2, 2, 2));
        QCOMPARE(get(l, "announce").cells(), QRect(8, 0, 4, 4));
        QCOMPARE(get(l, "cut").cells(), QRect(8, 4, 1, 1));
        QCOMPARE(get(l, "crossfade").cells(), QRect(9, 4, 1, 1));
        QCOMPARE(get(l, "beat").cells(), QRect(10, 4, 1, 1));
        QCOMPARE(get(l, "crossfade").actions, QList<Action>{Action({"arm", "crossfade 4000"})});
        QCOMPARE(l.first().id, "1-10"); // F1
        // Pause and the stops are in the bar on every page
        for (const Shortcut &s : l)
            QVERIFY(!s.does("stop") && !s.does("stopnow"));
    }
    void everyLaneHasAShortcutAsLongAsThereIsRoom() {
        for (int n = 0; n <= 30; ++n) {
            const List l = standard(lanes(n));
            QVERIFY2(valid(l), qPrintable(QString::number(n)));
            QCOMPARE(l.size(), std::min(n, 21) + 4);
            QCOMPARE(rows(l), n <= 12 ? 6 : 8);
        }
    }
    void aBlockThatGrowsMovesTheOthersAside() {
        const List l = standard(lanes(6));
        const auto big = sized(l, "1-30", 'M');
        QVERIFY(big && valid(*big));
        QCOMPARE(get(*big, "1-30").cells(), QRect(4, 0, 4, 2));
        QCOMPARE(get(*big, "1-10"), get(l, "1-10")); // one that is not in the way stays
        QCOMPARE(big->size(), l.size());
        QCOMPARE(rows(*big), 6);
        // at the bottom it goes upwards
        const auto low = sized(l, "beat", 'L');
        QVERIFY(low && valid(*low));
        QVERIFY(get(*low, "beat").cells().bottom() < rows(*low));
    }
    void whereThereIsNoRoomASizeIsRefused() {
        const List l = standard(lanes(21)); // no cell is free
        const auto full = sized(l, "1-10", 'M'); // but the three transitions fit in one
        QVERIFY(full && valid(*full));
        QVERIFY(!sized(*full, "1-20", 'M'));
        QVERIFY(!added(l, {"s1", {}, {}, {}, 'S', {}, {{"stop", {}}}}));
        QVERIFY(added(l, {"s1", {}, {}, {}, 'X', {}, {{"stop", {}}}})); // beside the transitions
        QVERIFY(sized(standard(lanes(12)), "1-10", 'L')); // it takes the fourth row
    }
    void aBlockMovesToAFreePlaceOrTrades() {
        const List l = standard(lanes(6));
        QCOMPARE(get(moved(l, "1-30", {0, 4}), "1-30").at, QPoint(0, 4));
        const List t = moved(l, "1-30", {6, 0});
        QCOMPARE(get(t, "1-30").at, QPoint(6, 0));
        QCOMPARE(get(t, "1-40").at, QPoint(4, 0));
        QCOMPARE(moved(l, "1-30", {8, 0}), l); // Announce does not fit there
        QCOMPARE(moved(l, "no", {0, 4}), l);
        // an S is on whole cells only
        QCOMPARE(get(moved(l, "1-30", {1, 5}), "1-30").at, QPoint(0, 4));
    }
    /// DC-163: an XS is a quarter of a cell; an S that comes trades with all that are in its new place.
    void anXsIsAQuarter() {
        const List l = standard(lanes(6));
        QCOMPARE(get(moved(l, "cut", {3, 5}), "cut").cells(), QRect(3, 5, 1, 1));
        const List swapped = moved(l, "cut", {10, 4});
        QCOMPARE(get(swapped, "beat").at, QPoint(8, 4));
        const List t = moved(l, "1-30", {8, 4});
        QVERIFY(valid(t));
        QCOMPARE(get(t, "1-30").at, QPoint(8, 4));
        QCOMPARE(get(t, "cut").at, QPoint(4, 0));
        QCOMPARE(get(t, "crossfade").at, QPoint(5, 0));
        QCOMPARE(get(t, "beat").at, QPoint(10, 4)); // it was not in the way
        QVERIFY(freeBelow(l, get(l, "cut")) && !freeBelow(l, get(l, "1-10")));
        const List under = moved(l, "beat", {8, 5});
        QVERIFY(!freeBelow(under, get(under, "cut")) && !freeBelow(under, get(under, "beat")));
        // only what a symbol says: no lane, no Announce, no Stop now
        for (const char *id : {"1-10", "announce"})
            QVERIFY(!sized(l, id, 'X'));
        QVERIFY(!maySmall({"a", {}, {}, {}, 'S', {}, {{"arm", "cut"}, {"stopnow", {}}}}));
        QVERIFY(maySmall({"a", {}, {}, {}, 'S', {}, {{"run", "3"}}}) && maySmall({"a", {}, {}, {}, 'S', {}, {{"stop", {}}}}));
        QCOMPARE(added(l, {"s1", {}, {}, {}, 'X', {}, {{"arm", "beat 16"}}})->last().at, QPoint(8, 5)); // beside the others
        const auto big = sized(l, "cut", 'S');
        QVERIFY(big && valid(*big) && get(*big, "cut").at == QPoint(8, 4));
    }
    /// DC-163: what a transition's shortcut arms is kept as it is, and what is none is left out.
    void whatArmsIsRead() {
        const List l = read(QJsonDocument::fromJson(R"([{"id":"a","size":"XS","at":[4.5,2],"actions":[{"do":"arm","with":"crossfade 6000"}]},
            {"id":"b","size":"XS","at":[5,2.5],"actions":[{"do":"arm","with":"beat 16"}]}, {"id":"c","at":[0,0],"actions":[{"do":"arm","with":"crossfade"}]},
            {"id":"d","at":[0,0],"actions":[{"do":"arm","with":"beat 99"}]}, {"id":"e","size":"XS","at":[1,1],"actions":[{"do":"play","with":"1-10"}]}])").array());
        QVERIFY(valid(l));
        QCOMPARE(l.size(), 3);
        QCOMPARE(get(l, "a").at, QPoint(9, 4));
        QCOMPARE(get(l, "b").at, QPoint(10, 5));
        QCOMPARE(get(l, "e").size, 'S'); // a lane is never a symbol alone
        QCOMPARE(read(write(l)), l);
    }
    /// DC-165: a layout kept before the bar: the two stops that every one had are left out, Hand over arms the next in turn.
    void theStopsOfBeforeAreInTheBar() {
        const List l = read(QJsonDocument::fromJson(R"([{"id":"1-10","size":"M","at":[4,1],"actions":[{"do":"play","with":"1-10"}]},
            {"id":"handover","size":"S","at":[3,2],"actions":[{"do":"handover"}]}, {"id":"stop","size":"S","at":[4,2],"actions":[{"do":"stop"}]},
            {"id":"stopnow","size":"S","at":[5,2],"actions":[{"do":"stopnow"}]}, {"id":"s1","size":"S","at":[0,0],"actions":[{"do":"stopnow"}]}])").array());
        QVERIFY(valid(l));
        QCOMPARE(l.size(), 3);
        QCOMPARE(get(l, "1-10").cells(), QRect(8, 2, 4, 2)); // where it was
        QCOMPARE(get(l, "handover").actions, QList<Action>{Action({"arm", "next"})});
        QCOMPARE(get(l, "handover").at, QPoint(6, 4));
        QVERIFY(get(l, "s1").does("stopnow")); // one that was made stays
    }
    void anyShortcutCanGo() {
        List l = standard(lanes(2));
        for (const char *id : {"announce", "cut", "crossfade", "beat", "1-10", "1-20"})
            l = removed(l, id);
        QVERIFY(l.isEmpty() && valid(l));
        QCOMPARE(rows(l), 6);
    }
    void aLaneThatIsGoneTakesItsActionWithIt() {
        List l = standard(lanes(3));
        for (Shortcut &s : l)
            if (s.id == "1-10")
                s.actions << Action{"play", "1-20"};
        const List left = without(l, {"1-20"});
        QCOMPARE(left.size(), l.size() - 1);
        QCOMPARE(get(left, "1-10").actions.size(), 1);
        const List moved = renamed(l, "1-20", "2-5");
        QCOMPARE(get(moved, "2-5").lane(), "2-5");
        QCOMPARE(get(moved, "1-10").actions.last().arg, "2-5");
    }
    void itIsKeptInTheFile() {
        List l = standard(lanes(7));
        l[0].name = "Mål", l[0].color = "#f0a050", l[0].icon = "horn";
        l[0].actions << Action{"run", "3"};
        l[7].actions[0].arg = "hold";
        QCOMPARE(read(write(l)), l);
    }
    /// Whatever a file says, there is a grid with everything in its place.
    void aDamagedListIsMended() {
        const List l = read(QJsonDocument::fromJson(R"([1, {"id":"a"}, {"id":"b","size":"XL","at":["x"],"actions":[{"do":"fly"},{"do":"stop"}]},
            {"id":"b","actions":[{"do":"stop"}]}, {"id":"c","size":"L","at":[99,-4],"actions":[{"do":"play","with":"1-10"}]},
            {"id":"d","actions":[{"do":"play"}]}])").array());
        QVERIFY(valid(l));
        QCOMPARE(l.size(), 2); // b and c
    }
    /// A layout of #123 comes over with the nearest sizes, and with everything on it.
    void theFreeSizesOfBeforeAreSnapped() {
        const QMap<QString, QRect> b{{"1-10", {0, 0, 16, 12}}, {"1-20", {16, 0, 8, 6}}, {"1-30", {16, 6, 5, 6}}, {"announce", {24, 0, 8, 12}},
                                     {"handover", {24, 12, 8, 4}}, {"stop", {24, 16, 8, 4}}, {"stopnow", {24, 20, 8, 4}}};
        const List l = fromBefore(b, lanes(4)); // and a lane it does not have
        QVERIFY(valid(l));
        QCOMPARE(l.size(), 6);
        QCOMPARE(get(l, "1-10").size, 'L');
        QCOMPARE(get(l, "1-10").at, QPoint(0, 0));
        QCOMPARE(get(l, "1-30").size, 'S');
        QCOMPARE(fromBefore({}, lanes(4)), standard(lanes(4)));
    }
    void anyLayoutOfBeforeComesOver() {
        QRandomGenerator r(351);
        for (int i = 0; i < 500; ++i) {
            const QStringList of = lanes(r.bounded(0, 24));
            QMap<QString, QRect> b;
            for (const QString &id : of + QStringList{"announce", "handover", "stop", "stopnow"})
                b[id] = {r.bounded(0, 28), r.bounded(0, 20), r.bounded(4, 32), r.bounded(4, 24)};
            const List l = fromBefore(b, of);
            QVERIFY(valid(l));
            QCOMPARE(l.size(), std::min<qsizetype>(24, of.size() + 2));
        }
    }
    void whateverIsDoneNothingIsCovered() {
        QRandomGenerator r(123);
        for (int n : {1, 6, 12, 16}) {
            List l = standard(lanes(n));
            const qsizetype all = l.size();
            for (int i = 0; i < 3000; ++i) {
                const QString id = l[r.bounded(l.size())].id;
                if (r.bounded(2))
                    l = moved(l, id, {r.bounded(-2, 15), r.bounded(-2, 11)});
                else if (const auto s = sized(l, id, "XSML"[r.bounded(4)]))
                    l = *s;
                QVERIFY2(valid(l) && l.size() == all, qPrintable(id));
            }
        }
    }
};

QTEST_GUILESS_MAIN(TestShortcuts)
#include "tst_shortcuts.moc"
