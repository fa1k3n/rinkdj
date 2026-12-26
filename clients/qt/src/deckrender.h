#pragma once
// Key pictures (SD-04, SD-07, SD-10, SD-17, SD-19): a key face drawn with QPainter in a skin's colours and fonts
// (skins.json, Antonio for LCARS, Noto Sans for Solarized). The pictograms are the desktop client's (qml/Icon.qml)
// and OVCP's built-in lane icons; a lane's own icon is SVG path data, parsed here (never as markup) and drawn as one
// stroked path clipped to the icon's box.

#include "deckkeys.h"

#include <QColor>
#include <QImage>
#include <QPainterPath>
#include <QString>

namespace Deck {

/// The pixel size of a Stream Deck XL key.
constexpr int Size = 96;

/// The deck's pictogram by name, as SVG path data on a 24 × 24 grid; empty for none.
QString iconPath(const QString &name);
/// SVG path data as a painter path. Parsing stops at the first thing that is not path data (what came before stays);
/// numbers that are not finite end it too.
QPainterPath parsePath(const QString &d);
/// A skin's colour token (`home`, `acc`) or a lane's own `#rrggbb`; unknown tokens are the accent, unknown skins LCARS.
QColor skinColor(const QString &skin, const QString &token);
/// Ink that reads on a key filled with a lane's own colour: dark on a light colour, light on a dark one.
QColor inkOn(const QColor &c);
/// Words over at most `lines` lines that `fits`; the last line keeps the rest.
QStringList wrap(const std::function<bool(const QString &)> &fits, const QString &s, int lines);

/// A key face in a skin, Size × Size.
QImage image(const Face &face, const QString &skin);

} // namespace Deck
