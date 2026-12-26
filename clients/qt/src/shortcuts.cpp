#include "shortcuts.h"

#include <QSet>
#include <algorithm>
#include <climits>

namespace Shortcuts {

static QSize span(char size) { return size == 'L' ? QSize(4, 4) : size == 'M' ? QSize(4, 2) : size == 'X' ? QSize(1, 1) : QSize(2, 2); }
/// The places of a block of this size are so far from each other.
static int step(char size) { return size == 'X' ? 1 : 2; }
static QPoint aligned(QPoint p, char size) { return {p.x() - p.x() % step(size), p.y() - p.y() % step(size)}; }

QString sizeName(char size) { return size == 'X' ? QString("XS") : QString(QChar(size)); }
char sizeOf(const QString &name) { return name == "XS" ? 'X' : name == "L" ? 'L' : name == "M" ? 'M' : 'S'; }

QString iconOf(const Action &a) {
    if (a.kind == "arm")
        return a.arg.startsWith("crossfade") ? "tfade" : a.arg.startsWith("beat") ? "tbeat" : a.arg == "next" ? "loop" : "tcut";
    return a.kind == "announce" ? "mic" : a.kind == "run" ? "automation" : a.kind == "stop" ? "stop" : a.kind == "stopnow" ? "cut" : "music";
}

bool maySmall(const Shortcut &s) { return !s.does("play") && !s.does("announce") && !s.does("stopnow"); }

/// "cut", "next", "crossfade 100" to "60000", "beat 1" to "64".
static bool isTransition(const QString &arg) {
    const int n = arg.section(' ', 1).toInt();
    return arg == "cut" || arg == "next" || (arg.startsWith("crossfade ") && n >= 100 && n <= 60000) || (arg.startsWith("beat ") && n >= 1 && n <= 64);
}

QRect Shortcut::cells() const { return {at, span(size)}; }

QString Shortcut::lane() const {
    for (const Action &a : actions)
        if (a.kind == "play")
            return a.arg;
    return {};
}

bool Shortcut::does(const QString &kind) const {
    return std::any_of(actions.begin(), actions.end(), [&](const Action &a) { return a.kind == kind; });
}

static const Shortcut *find(const List &l, const QString &id) {
    const auto it = std::find_if(l.begin(), l.end(), [&](const Shortcut &s) { return s.id == id; });
    return it == l.end() ? nullptr : &*it;
}

static Shortcut built(const QString &id, const Action &does, char size) {
    Shortcut s;
    s.id = id;
    s.size = size;
    s.actions = {does};
    return s;
}

static bool isFree(const List &l, const QRect &r, int rows) {
    return QRect(0, 0, Cols, rows).contains(r) && std::none_of(l.begin(), l.end(), [&](const Shortcut &s) { return s.cells().intersects(r); });
}

/// The free place for a block of this size that is nearest to `want`; the first one, row by row, when several are as near.
static std::optional<QPoint> nearest(const List &l, char size, QPoint want, int rows) {
    std::optional<QPoint> best;
    int far = INT_MAX;
    for (int y = 0; y < rows; y += step(size))
        for (int x = 0; x < Cols; x += step(size)) {
            const int d = (x - want.x()) * (x - want.x()) + (y - want.y()) * (y - want.y());
            if (d < far && isFree(l, {QPoint(x, y), span(size)}, rows))
                best = QPoint(x, y), far = d;
        }
    return best;
}

/// `fixed` where they are, and `rest` as near to where they want to be as there is room, the largest first. In the order of `as`.
static std::optional<List> settle(const List &fixed, List rest, int rows, const List &as) {
    std::stable_sort(rest.begin(), rest.end(), [](const Shortcut &a, const Shortcut &b) {
        return span(a.size).width() * span(a.size).height() > span(b.size).width() * span(b.size).height();
    });
    List out = fixed;
    for (Shortcut s : rest) {
        const auto p = nearest(out, s.size, s.at, rows);
        if (!p)
            return {};
        s.at = *p;
        out << s;
    }
    List ordered;
    for (const Shortcut &s : as)
        if (const Shortcut *is = find(out, s.id))
            ordered << *is;
    return ordered;
}

int rows(const List &l) {
    int n = Rows;
    for (const Shortcut &s : l)
        n = std::max(n, s.cells().bottom() + 1);
    return n + n % 2;
}

bool valid(const List &l) {
    QSet<QString> ids;
    List before;
    for (const Shortcut &s : l) {
        if (s.id.isEmpty() || ids.contains(s.id) || s.actions.isEmpty() || !isFree(before, s.cells(), MostRows) || s.at != aligned(s.at, s.size) || (s.size == 'X' && !maySmall(s)))
            return false;
        ids << s.id;
        before << s;
    }
    return true;
}

List inOrder(List l) {
    std::sort(l.begin(), l.end(), [](const Shortcut &a, const Shortcut &b) { return std::pair(a.at.y(), a.at.x()) < std::pair(b.at.y(), b.at.x()); });
    return l;
}

List standard(const QStringList &lanes) {
    const qsizetype n = lanes.size();
    // beside Announce as an L there are 4 + 4 cells, and 4 beside the transitions; a fourth row has 6 more
    const int high = n <= 12 ? Rows : MostRows;
    const char ann = n <= 18 ? 'L' : n <= 20 ? 'M' : 'S';
    List l;
    const auto put = [&](Shortcut s, QPoint at) {
        s.at = at;
        l << s;
    };
    put(built("announce", {"announce", "toggle"}, ann), {ann == 'S' ? 10 : 8, 0});
    const int under = l[0].cells().bottom() + 1;
    put(built("cut", {"arm", "cut"}, 'X'), {8, under});
    put(built("crossfade", {"arm", "crossfade 4000"}, 'X'), {9, under});
    put(built("beat", {"arm", "beat 8"}, 'X'), {10, under});
    List of;
    for (qsizetype i = 0; i < n; ++i) {
        Shortcut s;
        s.id = lanes[i];
        s.actions = {{"play", lanes[i]}};
        // the first two are wide, under each other, as long as there is room for all
        s.size = (i == 0 && n <= 11) || (i == 1 && n <= 10) ? 'M' : 'S';
        std::optional<QPoint> first;
        if (i == 1 && s.size == 'M')
            first = QPoint(0, 2);
        for (int y = 0; y < high && !first; y += 2)
            for (int x = 0; x < Cols && !first; x += 2)
                if (isFree(l, {QPoint(x, y), span(s.size)}, high))
                    first = QPoint(x, y);
        if (!first)
            break; // more lanes than the grid has cells: they are in the Set list, without a shortcut
        s.at = *first;
        l << s;
        of << s;
    }
    return of + l.first(4);
}

std::optional<List> sized(const List &l, const QString &id, char size) {
    const Shortcut *is = find(l, id);
    if (!is || !QString("XSML").contains(size) || (size == 'X' && !maySmall(*is)))
        return {};
    Shortcut s = *is;
    s.size = size;
    for (int high = rows(l); high <= MostRows; high += 2) {
        s.at = aligned({std::min(is->at.x(), Cols - span(size).width()), std::min(is->at.y(), high - span(size).height())}, size);
        List fixed{s}, rest;
        for (const Shortcut &o : l)
            if (o.id != id)
                (o.cells().intersects(s.cells()) ? rest : fixed) << o;
        if (const auto out = settle(fixed, rest, high, l))
            return out;
        // no room so: all but this one may move
        rest = l;
        rest.removeIf([&](const Shortcut &o) { return o.id == id; });
        if (const auto out = settle({s}, rest, high, l))
            return out;
    }
    return {};
}

List moved(const List &l, const QString &id, QPoint to) {
    const Shortcut *is = find(l, id);
    if (!is)
        return l;
    const int high = rows(l);
    const QSize z = span(is->size);
    const QPoint at = aligned({std::clamp(to.x(), 0, Cols - z.width()), std::clamp(to.y(), 0, high - z.height())}, is->size);
    List others = l;
    others.removeIf([&](const Shortcut &o) { return o.id == id; });
    const auto with = [&](const QMap<QString, QPoint> &places) {
        List out = l;
        for (Shortcut &s : out)
            if (places.contains(s.id))
                s.at = places[s.id];
        return out;
    };
    if (isFree(others, {at, z}, high))
        return with({{id, at}});
    // in trade: with all that are within its new place, each as it is to the others
    const QRect there(at, z);
    QMap<QString, QPoint> trade{{id, at}};
    bool within = true;
    for (const Shortcut &o : others)
        if (o.cells().intersects(there)) {
            within = within && there.contains(o.cells());
            trade[o.id] = o.at - at + is->at;
        }
    if (within)
        if (const List out = with(trade); valid(out) && rows(out) <= high)
            return out;
    // or with the larger one under it
    for (const Shortcut &o : others) {
        if (!o.cells().contains(at))
            continue;
        const List out = with({{id, o.at}, {o.id, aligned(is->at, o.size)}});
        return valid(out) && rows(out) <= high ? out : l;
    }
    return l;
}

bool freeBelow(const List &l, const Shortcut &s) {
    return s.size == 'X' && s.at.y() % 2 == 0 && isFree(l, {s.at + QPoint(0, 1), span('X')}, MostRows);
}

std::optional<List> added(const List &l, Shortcut s) {
    // an XS where others are, before it takes a cell of its own
    for (const Shortcut &o : l)
        if (const QPoint cell(o.at.x() - o.at.x() % 2, o.at.y() - o.at.y() % 2); s.size == 'X' && o.size == 'X')
            for (const QPoint q : {QPoint(0, 0), QPoint(1, 0), QPoint(0, 1), QPoint(1, 1)})
                if (isFree(l, {cell + q, span('X')}, rows(l))) {
                    s.at = cell + q;
                    return l + List{s};
                }
    for (int high = rows(l); high <= MostRows; high += 2)
        for (int y = 0; y < high; y += step(s.size))
            for (int x = 0; x < Cols; x += step(s.size))
                if (isFree(l, {QPoint(x, y), span(s.size)}, high)) {
                    s.at = {x, y};
                    return l + List{s};
                }
    return {};
}

QString freeId(const List &l) {
    int n = 1;
    while (find(l, QString("s%1").arg(n)))
        ++n;
    return QString("s%1").arg(n);
}

List removed(const List &l, const QString &id) {
    List out = l;
    out.removeIf([&](const Shortcut &s) { return s.id == id; });
    return out;
}

List without(const List &l, const QStringList &gone) {
    List out;
    for (Shortcut s : l) {
        s.actions.removeIf([&](const Action &a) { return a.kind == "play" && gone.contains(a.arg); });
        if (!s.actions.isEmpty())
            out << s;
    }
    return out;
}

List renamed(const List &l, const QString &from, const QString &to) {
    List out = l;
    for (Shortcut &s : out) {
        if (s.id == from && !find(l, to))
            s.id = to;
        for (Action &a : s.actions)
            if (a.kind == "play" && a.arg == from)
                a.arg = to;
    }
    return out;
}

QJsonArray write(const List &l) {
    QJsonArray a;
    for (const Shortcut &s : l) {
        QJsonArray does;
        for (const Action &x : s.actions)
            does << (x.arg.isEmpty() ? QJsonObject{{"do", x.kind}} : QJsonObject{{"do", x.kind}, {"with", x.arg}});
        QJsonObject o{{"id", s.id}, {"size", sizeName(s.size)}, {"at", QJsonArray{s.at.x() / 2., s.at.y() / 2.}}, {"actions", does}};
        for (const auto &[k, v] : {std::pair{"name", s.name}, {"icon", s.icon}, {"color", s.color}})
            if (!v.isEmpty())
                o[k] = v;
        a << o;
    }
    return a;
}

/// Everything with a place of its own: first as they are, then moved, then with a fourth row, then made smaller, the last ones
/// first. What still finds no room is left out.
static List mended(List l) {
    if (valid(l))
        return l;
    for (;;) {
        for (int high = Rows; high <= MostRows; high += 2) {
            List fixed, rest;
            for (const Shortcut &s : std::as_const(l))
                (isFree(fixed, s.cells(), high) ? fixed : rest) << s;
            if (const auto out = settle(fixed, rest, high, l))
                return *out;
            if (const auto out = settle({}, l, high, l))
                return *out;
        }
        auto big = std::find_if(l.rbegin(), l.rend(), [](const Shortcut &s) { return s.size == 'M' || s.size == 'L'; });
        if (big != l.rend()) {
            big->size = big->size == 'L' ? 'M' : 'S';
            continue;
        }
        l.removeLast();
    }
}

/// Those that were on every grid before #419, and have a place of their own now.
static bool inTheBar(const Shortcut &s) { return (s.id == "stop" || s.id == "stopnow") && s.actions == QList<Action>{{s.id, {}}}; }

List read(const QJsonArray &a) {
    static const QStringList kinds{"play", "run", "announce", "arm", "stop", "stopnow"};
    List l;
    for (const QJsonValue &v : a) {
        const QJsonObject o = v.toObject();
        Shortcut s;
        s.id = o["id"].toString();
        s.name = o["name"].toString(), s.icon = o["icon"].toString(), s.color = o["color"].toString();
        s.size = sizeOf(o["size"].toString());
        const QJsonArray at = o["at"].toArray();
        const auto half = [&](int i, int most) { return int(std::clamp(at.at(i).toDouble() * 2, 0., most - 1.)); };
        for (const QJsonValue &d : o["actions"].toArray()) {
            Action x{d["do"].toString(), d["with"].toString()};
            if (x.kind == "handover")
                x = {"arm", "next"};
            if (!kinds.contains(x.kind) || ((x.kind == "play" || x.kind == "run") && x.arg.isEmpty()) || (x.kind == "arm" && !isTransition(x.arg)))
                continue;
            if (x.kind == "announce" && x.arg != "hold")
                x.arg = "toggle";
            s.actions << x;
        }
        if (s.size == 'X' && !maySmall(s))
            s.size = 'S';
        s.at = aligned({half(0, Cols), half(1, MostRows)}, s.size);
        if (!s.id.isEmpty() && !s.actions.isEmpty() && !inTheBar(s) && !find(l, s.id))
            l << s;
    }
    return mended(l);
}

List fromBefore(const QMap<QString, QRect> &blocks, const QStringList &lanes) {
    if (blocks.isEmpty())
        return standard(lanes);
    List l;
    const auto take = [&](Shortcut s) {
        if (const QRect r = blocks.value(s.id); r.isValid()) {
            // a cell was 5⅓ × 8 of theirs
            const bool wide = r.width() >= 8, tall = r.height() >= 12;
            s.size = wide && tall ? 'L' : wide ? 'M' : 'S';
            s.at = {std::clamp(qRound(r.x() * 6 / 32.), 0, 5) * 2, std::clamp(qRound(r.y() * 3 / 24.), 0, 2) * 2};
        }
        l << s;
    };
    for (const QString &lane : lanes) {
        Shortcut s;
        s.id = lane;
        s.actions = {{"play", lane}};
        take(s);
    }
    take(built("announce", {"announce", "toggle"}, 'S'));
    take(built("handover", {"arm", "next"}, 'S'));
    return mended(l);
}
} // namespace Shortcuts
