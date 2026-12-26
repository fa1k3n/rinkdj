#pragma once
// The Stream Decks OV DJ Desktop knows: their names and their keys. What a key does and shows is deckkeys.h's.

#include <QList>
#include <QString>

namespace Deck {

/// The largest grid.
constexpr int Cols = 8, Rows = 4, Keys = Cols * Rows;
/// A deck model: its keys, cols × rows, and how large their pictures are (0: keys without screens, the Pedal).
struct Model {
    QString id, name;
    int cols = 8, rows = 4, px = 96;
    int keys() const { return cols * rows; }
};
/// The decks OV DJ Desktop knows: xl, mk2 (15 keys), neo, mini, pedal.
const QList<Model> &models();
/// The model by id; the XL for one not known.
const Model &model(const QString &id);

} // namespace Deck
