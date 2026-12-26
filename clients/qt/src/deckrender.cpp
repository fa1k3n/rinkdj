#include "deckrender.h"

#include <QBuffer>
#include <QFile>
#include <QFont>
#include <QFontDatabase>
#include <QFontMetricsF>
#include <QHash>
#include <QJsonDocument>
#include <QJsonObject>
#include <QPainter>
#include <QPen>
#include <QTransform>
#include <cmath>

namespace Deck {

QString iconPath(const QString &name) {
    static const QHash<QString, QString> paths{
        // the desktop client's pictograms (qml/Icon.qml)
        {"goal", "M3 20V9a5 5 0 0 1 5-5h8a5 5 0 0 1 5 5v11M3 20h18M7 8l10 8M17 8L7 16M12 4v16"},
        {"puck", "M4 9a8 3 0 1 0 16 0a8 3 0 1 0 -16 0M4 9v5c0 1.7 3.6 3 8 3s8-1.3 8-3V9"},
        {"box", "M4.5 13a7.5 7.5 0 1 0 15 0a7.5 7.5 0 1 0 -15 0M12 13V9M10 3h4M12 3v2.5M18 6.5l1.5-1.5"},
        {"pp", "M3 7h5M3 7v4h4a2.5 2.5 0 0 1 0 5H3M10 10l2 6 2-6M20 7l-4 7h5M20 7v10"},
        {"timeout", "M4 5h16M12 5v14M8 19h8"},
        {"zamboni", "M2 16V9h9l2-4h5v11zM18 16h3v-3h-3M4 17.5a2 2 0 1 0 4 0a2 2 0 1 0 -4 0M13 17.5a2 2 0 1 0 4 0a2 2 0 1 0 -4 0"},
        {"skate", "M5 3h5v8l7 2a3 3 0 0 1 3 3v1H5zM3 20h18"},
        {"fade", "M3 9h4l5-4v14l-5-4H3zM16 9l5 6M21 9l-5 6"},
        {"whistle", "M4 14a5 5 0 1 0 10 0a5 5 0 1 0 -10 0M12 10l9-3v4l-7 2"},
        {"next", "M5 5l9 7-9 7zM17 5v14"},
        {"pause", "M8 5v14M16 5v14"},
        {"play", "M7 5l12 7-12 7z"},
        {"shuffle", "M3 7h4l10 10h4M3 17h4l3-3M14 10l3-3h4M18 4l3 3-3 3M18 14l3 3-3 3"},
        {"tcut", "M3 17h9V7h9"},
        {"tfade", "M3 7c9 0 9 10 18 10M3 17c9 0 9-10 18-10"},
        {"tbeat", "M2.500 12h4l2.500-6 4 12 2.800-8 1.400 2h4.300"},
        {"beat", "M4 9v6M8 5v14M12 9v6M16 5v14M20 9v6"},
        {"auto", "M4 12a8 8 0 0 1 14-5.3M20 3v4.5h-4.5M20 12a8 8 0 0 1-14 5.3M4 21v-4.5h4.5"},
        // OVCP's built-in lane icons (ovcp/src/gametype.rs) that the set above lacks: the web screen's pictograms,
        // one path each; `net` is the goal, `puck`, `pause` and `whistle` are the deck's own
        {"music", "M9 18V6l11-2v12M4 18a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0 -5 0M15 16a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0 -5 0"},
        {"crowd", "M5.8 8a3.2 3.2 0 1 0 6.4 0a3.2 3.2 0 1 0 -6.4 0M3.5 19c.6-3.2 2.8-5 5.5-5s4.9 1.8 5.5 5M13.9 9a2.6 2.6 0 1 0 5.2 0a2.6 2.6 0 1 0 -5.2 0M16 14c2.4 0 4 1.5 4.5 4.3"},
        {"mic", "M9 6a3 3 0 0 1 6 0v5a3 3 0 0 1 -6 0zM5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"},
        {"bolt", "M13 2L5 14h6l-1 8 8-12h-6l1-8z"},
        {"burst", "M8.5 12a3.5 3.5 0 1 0 7 0a3.5 3.5 0 1 0 -7 0M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1"},
        {"horn", "M3 10v4h3l9 5V5L6 10H3zM18 9a4 4 0 0 1 0 6M20.5 6.5a8 8 0 0 1 0 11"},
        {"drum", "M4 9a8 3 0 1 0 16 0a8 3 0 1 0 -16 0M4 9v7c0 1.7 3.6 3 8 3s8-1.3 8-3V9M6 4l5 4M18 4l-5 4"},
        {"bell", "M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15zM10 20.5a2 2 0 0 0 4 0"},
        {"loop", "M20 11a8 8 0 0 0-14.3-4.6L4 8M4 4v4h4M4 13a8 8 0 0 0 14.3 4.6L20 16M20 20v-4h-4"},
        {"trophy", "M8 4h8v5a4 4 0 0 1-8 0V4zM8 6H5a3 3 0 0 0 3 4M16 6h3a3 3 0 0 1-3 4M12 13v4M8.5 20h7M10 17h4"},
        {"swap", "M4 8h14l-3-3M20 16H6l3 3"},
        {"flag", "M5 21V4M5 4h11l-2 4 2 4H5"},
        {"star", "M12 3l2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z"},
        {"clock", "M3.5 12a8.5 8.5 0 1 0 17 0a8.5 8.5 0 1 0 -17 0M12 7v5l3.5 2"},
    };
    if (name == "net")
        return paths.value("goal");
    return paths.value(name);
}

// ---------- SVG path data ----------

namespace {

struct Scanner {
    const QString &s;
    int i = 0;
    bool bad = false;

    void skip() {
        while (i < s.size() && (s[i] == ' ' || s[i] == ','))
            ++i;
    }
    bool atNumber() {
        skip();
        return i < s.size() && (s[i].isDigit() || s[i] == '.' || s[i] == '-' || s[i] == '+');
    }
    /// A number, or bad (and nothing more is read).
    double number() {
        skip();
        const int start = i;
        if (i < s.size() && (s[i] == '-' || s[i] == '+'))
            ++i;
        int digits = 0;
        while (i < s.size() && s[i].isDigit())
            ++i, ++digits;
        if (i < s.size() && s[i] == '.') {
            ++i;
            while (i < s.size() && s[i].isDigit())
                ++i, ++digits;
        }
        if (digits && i < s.size() && (s[i] == 'e' || s[i] == 'E')) {
            int j = i + 1;
            if (j < s.size() && (s[j] == '-' || s[j] == '+'))
                ++j;
            if (j < s.size() && s[j].isDigit()) {
                while (j < s.size() && s[j].isDigit())
                    ++j;
                i = j;
            }
        }
        bool ok = false;
        const double v = s.mid(start, i - start).toDouble(&ok);
        if (!digits || !ok || !std::isfinite(v) || std::abs(v) > 1e6) {
            bad = true;
            return 0;
        }
        return v;
    }
    /// An arc's flag: 0 or 1, which may stand without a separator.
    bool flag() {
        skip();
        if (i < s.size() && (s[i] == '0' || s[i] == '1'))
            return s[i++] == '1';
        bad = true;
        return false;
    }
};

/// An SVG arc as cubic curves (the endpoint parametrisation of the SVG spec, F.6.5).
void arc(QPainterPath &p, QPointF from, double rx, double ry, double angle, bool large, bool sweep, QPointF to) {
    if (from == to)
        return;
    rx = std::abs(rx);
    ry = std::abs(ry);
    if (rx == 0 || ry == 0) {
        p.lineTo(to);
        return;
    }
    const double phi = qDegreesToRadians(angle), c = std::cos(phi), s = std::sin(phi);
    const double dx = (from.x() - to.x()) / 2, dy = (from.y() - to.y()) / 2;
    const double x1 = c * dx + s * dy, y1 = -s * dx + c * dy;
    const double lambda = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
    if (lambda > 1) {
        rx *= std::sqrt(lambda);
        ry *= std::sqrt(lambda);
    }
    const double num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    const double den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    double k = den == 0 ? 0 : std::sqrt(std::max(0.0, num / den));
    if (large == sweep)
        k = -k;
    const double cx1 = k * rx * y1 / ry, cy1 = -k * ry * x1 / rx;
    const double cx = c * cx1 - s * cy1 + (from.x() + to.x()) / 2, cy = s * cx1 + c * cy1 + (from.y() + to.y()) / 2;
    auto ang = [](double ux, double uy, double vx, double vy) {
        return std::atan2(ux * vy - uy * vx, ux * vx + uy * vy);
    };
    const double t1 = ang(1, 0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    double dt = ang((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if (!sweep && dt > 0)
        dt -= 2 * M_PI;
    else if (sweep && dt < 0)
        dt += 2 * M_PI;
    const int n = int(std::ceil(std::abs(dt) / (M_PI / 2)));
    const double step = dt / n, alpha = 4.0 / 3 * std::tan(step / 4);
    auto point = [&](double t) {
        const double ex = rx * std::cos(t), ey = ry * std::sin(t);
        return QPointF(cx + c * ex - s * ey, cy + s * ex + c * ey);
    };
    auto deriv = [&](double t) {
        const double ex = -rx * std::sin(t), ey = ry * std::cos(t);
        return QPointF(c * ex - s * ey, s * ex + c * ey);
    };
    double t = t1;
    for (int i = 0; i < n; ++i) {
        const double t2 = t + step;
        const QPointF p1 = point(t), p2 = point(t2);
        const QPointF c1 = p1 + alpha * deriv(t), c2 = p2 - alpha * deriv(t2);
        p.cubicTo(c1, c2, i == n - 1 ? to : p2);
        t = t2;
    }
}

} // namespace

QPainterPath parsePath(const QString &d) {
    QPainterPath p;
    Scanner sc{d};
    QPointF cur, start, ctrl;
    QChar cmd, last;
    while (!sc.bad) {
        sc.skip();
        if (sc.i >= d.size())
            break;
        const QChar ch = d[sc.i];
        if (ch.isLetter() && ch != 'e' && ch != 'E') {
            cmd = ch;
            ++sc.i;
        } else if (cmd.isNull()) {
            break;
        }
        const bool rel = cmd.isLower();
        const QPointF base = rel ? cur : QPointF();
        auto pt = [&] {
            const double x = sc.number(), y = sc.number();
            return QPointF(x, y) + base;
        };
        switch (cmd.toUpper().unicode()) {
        case 'M': {
            const QPointF q = pt();
            if (sc.bad)
                break;
            p.moveTo(q);
            cur = start = q;
            cmd = rel ? 'l' : 'L'; // pairs after a moveto are linetos
            break;
        }
        case 'L': {
            const QPointF q = pt();
            if (sc.bad)
                break;
            p.lineTo(q);
            cur = q;
            break;
        }
        case 'H': {
            const double x = sc.number() + (rel ? cur.x() : 0);
            if (sc.bad)
                break;
            cur.setX(x);
            p.lineTo(cur);
            break;
        }
        case 'V': {
            const double y = sc.number() + (rel ? cur.y() : 0);
            if (sc.bad)
                break;
            cur.setY(y);
            p.lineTo(cur);
            break;
        }
        case 'C': {
            const QPointF c1 = pt(), c2 = pt(), q = pt();
            if (sc.bad)
                break;
            p.cubicTo(c1, c2, q);
            ctrl = c2;
            cur = q;
            break;
        }
        case 'S': {
            const QPointF c1 = (last.toUpper() == 'C' || last.toUpper() == 'S') ? 2 * cur - ctrl : cur;
            const QPointF c2 = pt(), q = pt();
            if (sc.bad)
                break;
            p.cubicTo(c1, c2, q);
            ctrl = c2;
            cur = q;
            break;
        }
        case 'Q': {
            const QPointF c1 = pt(), q = pt();
            if (sc.bad)
                break;
            p.quadTo(c1, q);
            ctrl = c1;
            cur = q;
            break;
        }
        case 'T': {
            const QPointF c1 = (last.toUpper() == 'Q' || last.toUpper() == 'T') ? 2 * cur - ctrl : cur;
            const QPointF q = pt();
            if (sc.bad)
                break;
            p.quadTo(c1, q);
            ctrl = c1;
            cur = q;
            break;
        }
        case 'A': {
            const double rx = sc.number(), ry = sc.number(), angle = sc.number();
            const bool large = sc.flag(), sweep = sc.flag();
            const QPointF q = pt();
            if (sc.bad)
                break;
            arc(p, cur, rx, ry, angle, large, sweep, q);
            cur = q;
            break;
        }
        case 'Z':
            p.closeSubpath();
            cur = start;
            cmd = QChar();
            last = 'Z';
            // a command letter must follow; a number now ends the path
            if (sc.atNumber())
                sc.bad = true;
            continue;
        default:
            sc.bad = true;
            break;
        }
        last = cmd;
    }
    return p;
}

// ---------- skins ----------

namespace {

const QHash<QString, QJsonObject> &skins() {
    static const QHash<QString, QJsonObject> all = [] {
        QHash<QString, QJsonObject> h;
        QFile f(":/skins.json");
        if (f.open(QIODevice::ReadOnly)) {
            const QJsonObject o = QJsonDocument::fromJson(f.readAll()).object();
            for (auto it = o.begin(); it != o.end(); ++it)
                h.insert(it.key(), it->toObject());
        }
        return h;
    }();
    return all;
}

QJsonObject skin(const QString &name) { return skins().value(skins().contains(name) ? name : QStringLiteral("lcars")); }

QColor hex(const QString &s) { return QColor(s); }

/// Antonio for LCARS, loaded from the app's resources once.
QString antonio() {
    static const QString family = [] {
        const int id = QFontDatabase::addApplicationFont(":/fonts/Antonio.ttf");
        const QStringList f = id < 0 ? QStringList() : QFontDatabase::applicationFontFamilies(id);
        return f.value(0, "Antonio");
    }();
    return family;
}

struct Pen {
    QJsonObject sk;
    bool lcars;
    bool upper;
    double tracking;

    explicit Pen(const QString &name) : sk(skin(name)) {
        lcars = sk.value("font").toString() == "Antonio";
        upper = sk.value("upper").toBool();
        tracking = sk.value("tracking").toDouble();
    }
    QFont font(double px, int weight) const {
        QFont f;
        if (lcars)
            f.setFamily(antonio());
        else
            f.setFamilies({"Noto Sans", "DejaVu Sans", "Liberation Sans", "Sans Serif"});
        // in points, so fractional sizes stay: a point is dpi / 72 pixels on the image
        static const double dpi = QImage(1, 1, QImage::Format_RGB32).logicalDpiY();
        f.setPointSizeF(std::max(0.5, px * 72.0 / dpi));
        f.setWeight(QFont::Weight(weight));
        f.setLetterSpacing(QFont::AbsoluteSpacing, tracking * px);
        f.setHintingPreference(QFont::PreferNoHinting);
        return f;
    }
    double measure(const QString &s, double px, int weight) const {
        static const QImage device(1, 1, QImage::Format_RGB32);
        QFontMetricsF m(font(px, weight), &device);
        // the spacing after the last letter is not part of the text
        return m.horizontalAdvance(s) - (s.isEmpty() ? 0 : tracking * px);
    }
    QString cased(const QString &s) const { return upper ? s.toUpper() : s; }
    /// One line of text centred on x at the baseline y. Too wide for `max` it gets smaller, down to 75 %, then is
    /// cut with ….
    void text(QPainter &p, const QString &str, double x, double y, double px, int weight, const QColor &fill, double max = 84) const {
        if (str.trimmed().isEmpty())
            return;
        QString s = cased(str);
        double size = px;
        const double w = measure(s, size, weight);
        if (w > max) {
            size = std::max(size * max / w * 0.97, size * 0.75);
            QString cut = s;
            while (measure(s, size, weight) > max && cut.size() > 1) {
                cut.chop(1);
                while (cut.endsWith(' '))
                    cut.chop(1);
                s = cut + "…";
            }
        }
        p.setFont(font(size, weight));
        p.setPen(fill);
        p.drawText(QPointF(x - measure(s, size, weight) / 2, y), s);
    }
};

} // namespace

QColor skinColor(const QString &name, const QString &token) {
    if (color(token) && token.size() == 7)
        return hex(token);
    const QJsonObject sk = skin(name);
    const QString v = sk.value(token).toString();
    if (v.startsWith('#'))
        return hex(v);
    return hex(sk.value("acc").toString());
}

QColor inkOn(const QColor &c) {
    auto lin = [](double v) { return v <= 0.04045 ? v / 12.92 : std::pow((v + 0.055) / 1.055, 2.4); };
    const double y = 0.2126 * lin(c.redF()) + 0.7152 * lin(c.greenF()) + 0.0722 * lin(c.blueF());
    return hex(y > 0.18 ? "#0b0e12" : "#fdf6e3");
}

QStringList wrap(const std::function<bool(const QString &)> &fits, const QString &s, int lines) {
    QStringList out;
    for (const QString &w : s.split(' ', Qt::SkipEmptyParts)) {
        if (!out.isEmpty() && (out.size() == lines || fits(out.last() + " " + w)))
            out.last() += " " + w;
        else
            out << w;
    }
    return out;
}

QImage image(const Face &face, const QString &skinName) {
    QImage img(Size, Size, QImage::Format_RGB32);
    const Pen pen(skinName);
    auto c = [&](const QString &t) { return skinColor(skinName, t); };
    img.fill(c("bg"));
    if (face.meter()) {
        // a piece of the level meter (#406): it runs on from key to key, green, yellow, red
        QPainter p(&img);
        const auto x = [&](double db) { return Size * (std::clamp(db, face.from, face.to) - face.from) / (face.to - face.from); };
        const double full = Size * face.fill / double(MeterSteps);
        const struct { double from, to; const char *is; } zones[] = {{MeterLow, MeterYellow, "ok"}, {MeterYellow, MeterRed, "warn"}, {MeterRed, 0, "danger"}};
        for (const auto &z : zones) {
            const double a = x(z.from), b = x(z.to);
            if (b <= a)
                continue;
            QColor col = c(z.is);
            if (full > a)
                p.fillRect(QRectF(a, 30, std::min(full, b) - a, 36), col);
            if (const double at = Size * face.peak / double(MeterSteps); face.peak > 0 && at > a && at <= b)
                p.fillRect(QRectF(at - 4, 24, 4, 48), col);
            col.setAlphaF(.16);
            p.fillRect(QRectF(a, 30, b - a, 36), col);
        }
        return img;
    }
    if (face.blank())
        return img;
    QPainter p(&img);
    p.setRenderHint(QPainter::Antialiasing);
    p.setRenderHint(QPainter::TextAntialiasing);

    const bool lcars = pen.lcars;
    const QColor color = face.gray ? c("mute") : c(face.color.isEmpty() ? "acc" : face.color);
    const QColor on = face.color.startsWith('#') ? inkOn(color) : c("onAcc");
    QColor body, ink, sub, mark;
    if (face.lit) {
        body = color, ink = sub = mark = on;
    } else if (face.gray) {
        body = c("panel"), ink = sub = mark = c("mute");
    } else if (face.press) {
        body = c("panel"), ink = c("strong"), sub = c("mute"), mark = color;
    } else {
        // shows something, presses nothing: no body, the colour in the text
        body = c("bg"), ink = c("strong"), sub = c("mute"), mark = color;
    }
    const double r = lcars ? 0 : 12;
    p.setPen(Qt::NoPen);
    p.setBrush(body);
    p.drawRoundedRect(QRectF(2, 2, 92, 92), r, r);
    p.setBrush(color);
    if (face.press && !face.lit) {
        // the key's colour as a band along the top: LCARS square and full width, Solarized a rounded bar
        if (lcars)
            p.drawRect(QRectF(2, 2, 92, 10));
        else
            p.drawRoundedRect(QRectF(16, 8, 64, 6), 3, 3);
    } else if (!face.press && !face.lit) {
        // a thin rule in the colour under the key's text
        p.drawRoundedRect(QRectF(14, 88, 68, 3), 1.5, 1.5);
    }
    const double big = lcars ? 40 : 32, label = lcars ? 17 : 14, small = lcars ? 13 : 11;
    const int w = face.press ? 600 : 500;
    QString d = iconPath(face.icon);
    if (d.isEmpty() && pathData(face.icon))
        d = face.icon;
    if (!d.isEmpty()) {
        // clipped to the icon's 24 × 24 box (and its stroke), so a lane's own path cannot draw over the text
        p.save();
        p.translate(30, 17);
        p.scale(1.5, 1.5);
        p.setClipRect(QRectF(-1.5, -1.5, 27, 27));
        QPen stroke(mark, 2, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin);
        p.setPen(stroke);
        p.setBrush(Qt::NoBrush);
        p.drawPath(parsePath(d));
        p.restore();
        pen.text(p, face.label, 48, 67, label, w, ink);
        pen.text(p, face.sub, 48, 84, small, 400, sub);
    } else if (!face.big.isEmpty()) {
        const QStringList lines = wrap([&](const QString &l) { return pen.measure(l, label, w) <= 84; }, pen.cased(face.label), 2);
        for (int i = 0; i < lines.size(); ++i)
            pen.text(p, lines[i], 48, 31 - (lines.size() - 1) * 2 + i * label * 1.05, label, w, face.press ? ink : sub);
        const QColor bigColor = face.lit || face.gray || face.press ? ink : color;
        pen.text(p, face.big, 48, 66, big, 600, bigColor);
        pen.text(p, face.sub, 48, 84, small, 400, sub);
    } else {
        // text only, such as the title that plays: up to three lines
        const QStringList lines = wrap([&](const QString &l) { return pen.measure(l, label, w) <= 84; }, pen.cased(face.label), 3);
        const double top = 50 - (lines.size() - 1) * label * 0.6;
        for (int i = 0; i < lines.size(); ++i)
            pen.text(p, lines[i], 48, top + i * label * 1.2, label, w, ink);
        pen.text(p, face.sub, 48, 84, small, 400, sub);
    }
    if (face.beat || face.burst) {
        p.setBrush(Qt::NoBrush);
        const auto ring = [&](double in, double thick, double alpha) {
            QColor col = face.lit ? ink : color;
            col.setAlphaF(alpha);
            p.setPen(QPen(col, thick));
            p.drawRoundedRect(QRectF(in, in, Size - 2 * in, Size - 2 * in), std::max(r, 1.0), std::max(r, 1.0));
        };
        if (face.burst) // from the middle out, and gone
            ring(36 - 3.2 * face.burst, 6 - .4 * face.burst, 1 - .09 * face.burst);
        else
            ring(5, 5, .14 * face.beat);
    }
    return img;
}

QByteArray deviceJpeg(const QImage &img) {
    QByteArray out;
    QBuffer buf(&out);
    buf.open(QIODevice::WriteOnly);
    img.transformed(QTransform().rotate(180)).save(&buf, "JPG", 90);
    return out;
}

} // namespace Deck
