#pragma once
// The shortcuts of In-game (#351): buttons, each with what it does when it is pressed (one action or more) and a place on a grid
// of 6 × 3 cells. S is one cell, M two beside each other, L 2 × 2, and XS a quarter of one (#419): four of them where one S fits.
// When 18 cells are too few there is a fourth row. Places are counted in halves of a cell, and only an XS is at an odd one.
// Kept in the game type's file as this app's own ("client": {"shortcuts": […]}), never the server's.
//
// Nothing covers another block or is outside the grid: a list that is not so is mended. Pause, Stop music and Stop now have a
// place of their own on every page, in the bar at the bottom (#419), so none of them has to be here.

#include <QJsonArray>
#include <QJsonObject>
#include <QList>
#include <QMap>
#include <QPoint>
#include <QRect>
#include <QString>
#include <QStringList>
#include <optional>

namespace Shortcuts {
/// In halves of a cell: 6 × 3 cells, at most 6 × 4.
constexpr int Cols = 12, Rows = 6, MostRows = 8;

/// One thing a press does: "play" (`arg` a lane, "1-60"), "run" (an automation's number), "announce" ("hold" or "toggle"),
/// "arm" (how the next press goes over: `arg` "cut", "crossfade 4000" with its ms, "beat 8", or "next" in turn), "stop" (the music
/// fades) or "stopnow".
struct Action {
    QString kind, arg;
    bool operator==(const Action &) const = default;
};

struct Shortcut {
    /// The lane's address for the one that came with a lane, "announce", "cut", "crossfade", "beat", or "s1", "s2"…
    QString id;
    /// Empty: those of the lane it plays, or of what it does.
    QString name, icon, color;
    /// 'S', 'M', 'L', or 'X' for XS.
    char size = 'S';
    QPoint at;
    QList<Action> actions;

    QRect cells() const;
    /// The first lane it plays, whose cover and state it shows; empty when it plays none.
    QString lane() const;
    bool does(const QString &kind) const;
    bool operator==(const Shortcut &) const = default;
};
using List = QList<Shortcut>;

/// The icon of what an action does, when the shortcut has none of its own.
QString iconOf(const Action &a);
/// "XS", "S", "M" and "L", as they are kept and shown; S for anything else.
QString sizeName(char size);
char sizeOf(const QString &name);
/// An XS in the upper half of its cell with nothing under it: where the rows are low it takes that too.
bool freeBelow(const List &l, const Shortcut &s);
/// It may be an XS, whose symbol says it all: it plays no lane, does not announce and is not Stop now.
bool maySmall(const Shortcut &s);

/// As In-game comes: a shortcut for each lane, in this order, then Announce, and under it Cut, Crossfade and On the beat.
List standard(const QStringList &lanes);
/// From the top left, line by line, to compare two: the order of the list itself is that of F1 to F8 and the deck.
List inOrder(List l);
/// How many rows it needs, in halves: 6, or 8.
int rows(const List &l);
/// All inside the grid, none on another, no ID twice.
bool valid(const List &l);

/// With this size, the others moved aside when they must; nothing when there is no room.
std::optional<List> sized(const List &l, const QString &id, char size);
/// Dragged so that its corner is at `to`: there when it is free, else in trade with those that are there, when all fit. Unchanged when neither works.
List moved(const List &l, const QString &id, QPoint to);
/// One more, in the first place there is; nothing when the grid is full.
std::optional<List> added(const List &l, Shortcut s);
/// An ID that no other has.
QString freeId(const List &l);
List removed(const List &l, const QString &id);

/// Without what is gone: an action whose lane is not among `lanes`, and a shortcut that then does nothing.
List without(const List &l, const QStringList &gone);
/// A lane has another address now.
List renamed(const List &l, const QString &from, const QString &to);

QJsonArray write(const List &l);
/// As it was kept. What is not understood is left out, and blocks that do not fit are moved. Stop music and Stop now as they came
/// before #419 are left out, as they are in the bar, and Hand over arms the next transition in turn.
List read(const QJsonArray &a);
/// The free places and sizes of #123, on their grid of 32 × 24, snapped to the nearest size and place.
List fromBefore(const QMap<QString, QRect> &blocks, const QStringList &lanes);
} // namespace Shortcuts
