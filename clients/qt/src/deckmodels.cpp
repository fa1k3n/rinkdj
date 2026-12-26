#include "deckmodels.h"

namespace Deck {

const QList<Model> &models() {
    static const QList<Model> all{{"xl", "Stream Deck XL", 8, 4, 96},
                                  {"mk2", "Stream Deck (15 keys)", 5, 3, 72},
                                  {"neo", "Stream Deck Neo", 4, 2, 96},
                                  {"mini", "Stream Deck Mini", 3, 2, 80},
                                  {"pedal", "Stream Deck Pedal", 3, 1, 0}};
    return all;
}

const Model &model(const QString &id) {
    for (const Model &m : models())
        if (m.id == id)
            return m;
    return models().first();
}

} // namespace Deck
