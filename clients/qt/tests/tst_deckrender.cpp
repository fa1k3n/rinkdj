// The Stream Deck's key pictures (SD-04, SD-07, SD-10, SD-17, SD-19), drawn without a deck: the colours in every skin,
// the pictograms, lane colours and lane path icons (clipped, never markup), text cut to fit, and the picture the XL
// takes. Ported from the Rust deck crate's render tests with #81.
#include "deckrender.h"

#include <QBuffer>
#include <QFile>
#include <QImageReader>
#include <QTest>

using namespace Deck;

namespace {

bool near(QColor a, QColor b) {
    return std::abs(a.red() - b.red()) <= 3 && std::abs(a.green() - b.green()) <= 3 && std::abs(a.blue() - b.blue()) <= 3;
}

QString name(QColor c) { return c.name(); }

Face key(const QString &label, const QString &sub, const QString &icon, const QString &color) {
    Face f;
    f.label = label;
    f.sub = sub;
    f.icon = icon;
    f.color = color;
    f.press = true;
    return f;
}

} // namespace

class TestDeckRender : public QObject {
    Q_OBJECT
private slots:
    void skinsAndIcons() {
        QCOMPARE(name(skinColor("lcars", "home")), QString("#b07a62"));
        QCOMPARE(name(skinColor("nope", "home")), QString("#b07a62"));  // unknown skins fall back to LCARS
        QCOMPARE(name(skinColor("lcars", "#F0A050")), QString("#f0a050"));
        QCOMPARE(name(skinColor("lcars", "nope")), name(skinColor("lcars", "acc")));
        // the desktop client's pictograms are drawn the same way on the deck
        QFile qml(QML_DIR "/Icon.qml");
        QVERIFY(qml.open(QIODevice::ReadOnly));
        const QString src = QString::fromUtf8(qml.readAll());
        for (const char *n : {"goal", "puck", "box", "pp", "timeout", "zamboni", "skate", "fade", "whistle", "next", "pause", "play", "shuffle", "auto"})
            QVERIFY2(src.contains(iconPath(n)), n);
    }

    /// SD-04, SD-07, SD-10: a key that presses has its colour along the top; a lit one is filled with it; a gray one
    /// is gray.
    void keysRenderInTheirColours() {
        const Face k = key("Home goal", "Cued", "goal", "home");
        for (const QString &s : Skins) {
            const QImage img = image(k, s);
            QCOMPARE(img.size(), QSize(Size, Size));
            QVERIFY2(near(img.pixelColor(48, 9), skinColor(s, "home")), qPrintable(s + ": the colour on top"));
            QVERIFY2(near(img.pixelColor(6, 50), skinColor(s, "panel")), qPrintable(s + ": the panel as its body"));
            QVERIFY2(near(img.pixelColor(0, 0), skinColor(s, "bg")), qPrintable(s + ": the background around the key"));
            Face lit = k;
            lit.lit = true;
            lit.color = "pause";
            QVERIFY2(near(image(lit, s).pixelColor(6, 50), skinColor(s, "pause")), qPrintable(s + ": lit in its colour"));
            Face gray = k;
            gray.gray = true;
            QVERIFY2(near(image(gray, s).pixelColor(48, 9), skinColor(s, "mute")), qPrintable(s + ": gray"));
        }
    }

    /// SD-17: every built-in lane icon of OVCP has a picture, one valid path that stays in its box.
    void everyOvcpIconHasAPicture() {
        for (const QString &n : Icons) {
            const QString d = iconPath(n);
            QVERIFY2(!d.isEmpty(), qPrintable(n + " has no picture"));
            QVERIFY2(pathData(d), qPrintable(n + ": path data only"));
            const QRectF b = parsePath(d).boundingRect();
            QVERIFY2(!b.isEmpty(), qPrintable(n + " draws nothing"));
            QVERIFY2(b.left() >= -0.01 && b.top() >= -0.01 && b.right() <= 24.01 && b.bottom() <= 24.01,
                     qPrintable(QString("%1 stays in its box: %2,%3 %4,%5").arg(n).arg(b.left()).arg(b.top()).arg(b.right()).arg(b.bottom())));
        }
        QCOMPARE(iconPath("net"), iconPath("goal"));
    }

    void pathDataIsParsed() {
        QCOMPARE(parsePath("M4 4h16v16H4z").boundingRect(), QRectF(4, 4, 16, 16));
        QCOMPARE(parsePath("m1,2 3,4").currentPosition(), QPointF(4, 6));  // pairs after a moveto are linetos
        // a circle as two arcs
        const QRectF c = parsePath("M4 12a8 8 0 1 0 16 0a8 8 0 1 0 -16 0").boundingRect();
        QVERIFY2(std::abs(c.left() - 4) < 0.05 && std::abs(c.right() - 20) < 0.05 && std::abs(c.top() - 4) < 0.05 && std::abs(c.bottom() - 20) < 0.05,
                 "a circle of radius 8 round (12, 12)");
        // arc flags may stand without a separator
        QVERIFY(!parsePath("M2 12a10 10 0 1020 0").isEmpty());
        // what is not path data ends it; what came before stays
        QCOMPARE(parsePath("M1 1L5 5 x 9 9").currentPosition(), QPointF(5, 5));
        QVERIFY(parsePath("M1e308 1e308L9 9").isEmpty());
    }

    /// SD-17: a lane's own colour is drawn as it is in every skin, with ink that reads on it when lit.
    void laneColoursAreDrawnAsTheyAre() {
        const Face k = key("Home goal", "Cued", "horn", "#f0a050");
        for (const QString &s : Skins) {
            const QImage img = image(k, s);
            QVERIFY2(near(img.pixelColor(48, 9), QColor("#f0a050")), qPrintable(s + ": the lane's colour on top"));
            QVERIFY2(near(img.pixelColor(6, 50), skinColor(s, "panel")), qPrintable(s + ": the body is the skin's"));
            Face lit = k;
            lit.lit = true;
            QVERIFY2(near(image(lit, s).pixelColor(6, 50), QColor("#f0a050")), qPrintable(s + ": lit in the lane's colour"));
            Face gray = k;
            gray.gray = true;
            QVERIFY2(near(image(gray, s).pixelColor(48, 9), skinColor(s, "mute")), qPrintable(s + ": gray is gray"));
        }
        QCOMPARE(name(inkOn(QColor("#f0c94a"))), QString("#0b0e12"));  // dark ink on yellow
        QCOMPARE(name(inkOn(QColor("#2a3a80"))), QString("#fdf6e3"));  // light ink on dark blue
    }

    /// SD-19: a lane's own icon is drawn from its path data, clipped to the icon's box; what is not path data is
    /// never drawn.
    void lanePathIconsAreDrawnSafely() {
        const QColor mark = skinColor("lcars", "acc"), panel = skinColor("lcars", "panel");
        auto k = [](const QString &icon) { return key("", "", icon, "acc"); };
        // a square: its left side at icon x 4 is key x 36; its middle (key 48, 35) stays empty
        QImage img = image(k("M4 4h16v16H4z"), "lcars");
        QVERIFY2(near(img.pixelColor(36, 35), mark), "the square's side");
        QVERIFY2(near(img.pixelColor(48, 35), panel), "inside the square");
        // a line far beyond the box is cut at it: drawn at icon (12, 12), not at icon (33, 33) over the label
        img = image(k("M-100 -100L200 200"), "lcars");
        QVERIFY2(near(img.pixelColor(48, 35), mark), "in the box");
        QVERIFY2(near(img.pixelColor(80, 67), panel), "clipped outside the box");
        // markup is not path data: no icon at all, as for an icon name the deck has no picture for
        const QImage none = image(k("rocket"), "lcars");
        for (const char *bad : {"M4 4\"/><script>alert(1)</script><path d=\"M0 0", "<image href='x'/>", "url(#ic)"})
            QVERIFY2(image(k(bad), "lcars") == none, bad);
        // odd but allowed path data still gives a picture
        for (const char *odd : {"M", "Mz", "M1e308 1e308L-1e308 0", "M0 0 0 0 0 0 0", "m1,2,3,4,5,6a1 1 0 1 0 2 2", "M 9e 9e 9"})
            QCOMPARE(image(k(odd), "lcars").size(), QSize(Size, Size));
    }

    void blankKeysAreTheBackground() {
        for (const QString &s : Skins) {
            const QImage img = image(Face{}, s);
            const QColor bg = skinColor(s, "bg");
            for (int y = 0; y < Size; y += 7)
                for (int x = 0; x < Size; x += 7)
                    QVERIFY2(near(img.pixelColor(x, y), bg), qPrintable(s));
        }
    }

    /// Long text is cut to fit the key, whatever is in it.
    void textIsCut() {
        Face f;
        f.label = "Marlow & Fisk <live> with a very long name indeed";
        f.color = "acc";
        f.sub = "Catch Your Breath and then some more, and more";
        for (const QString &s : Skins) {
            const QImage img = image(f, s);
            const QColor bg = skinColor(s, "bg");
            // nothing drawn in the outer 4 px left and right, where text that does not fit would go
            for (int y = 20; y < 86; ++y)
                for (int x : {0, 1, 94, 95})
                    QVERIFY2(near(img.pixelColor(x, y), bg), qPrintable(QString("%1: %2,%3").arg(s).arg(x).arg(y)));
        }
    }

    void wrapKeepsWords() {
        auto shortLine = [](const QString &l) { return l.size() <= 10; };
        QCOMPARE(wrap(shortLine, "Blue Line Blues", 3), QStringList({"Blue Line", "Blues"}));
        QCOMPARE(wrap([](const QString &l) { return l.size() <= 1; }, "a b c d e f", 2), QStringList({"a", "b c d e f"}));
    }
};

QTEST_MAIN(TestDeckRender)
#include "tst_deckrender.moc"
