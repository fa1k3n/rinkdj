#include "ovcpgametypes.h"
#include "controls.h"
#include "deckkeys.h"
#include "ovcpclient.h"
#include "ovcpgame.h"
#include "ovcpline.h"
#include "ovcprules.h"

#include <QCryptographicHash>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QJsonArray>
#include <QJsonDocument>
#include <QLocale>
#include <QSaveFile>
#include <QStandardPaths>
#include <QUrl>

using namespace OvcpRules;

static QString localPath(const QString &pathOrUrl) {
    const QUrl u(pathOrUrl);
    return u.isLocalFile() ? u.toLocalFile() : pathOrUrl;
}

static QString readText(const QString &path) {
    QFile f(path);
    return f.open(QIODevice::ReadOnly) ? QString::fromUtf8(f.readAll()) : QString();
}

static QString compact(const QJsonObject &o) { return QString::fromUtf8(QJsonDocument(o).toJson(QJsonDocument::Compact)); }

OvcpGameTypes::OvcpGameTypes(OvcpClient *client, OvcpGame *game, const QString &dir, QObject *parent)
    : QObject(parent), m_client(client), m_game(game), m_dir(dir), m_store(QSettings::IniFormat, QSettings::UserScope, "ovdj-desktop", "desktop") {
    m_folder = qEnvironmentVariable("OVDJ_PRESETS");
    if (m_folder.isEmpty())
        m_folder = QStandardPaths::writableLocation(QStandardPaths::DocumentsLocation) + "/OV DJ";
    m_path = m_store.value("preset/path").toString();
    m_name = m_store.value("preset/name").toString();
    m_description = m_store.value("preset/description").toString();
    m_saved = m_store.value("preset/saved").toString();
    applyClient(QJsonDocument::fromJson(m_store.value("preset/client").toString().toUtf8()).object());
    m_settle.setSingleShot(true);
    m_settle.setInterval(400);
    connect(&m_settle, &QTimer::timeout, this, [this] {
        m_saved = mark();
        keep();
        check();
    });
    connect(game, &OvcpGame::changed, this, [this] {
        // A new server has no lanes: it starts with the standard game type. Only as the app connects, or the last lane
        // taken away by hand would bring them all back.
        if (!m_game->up())
            m_look = true;
        else if (std::exchange(m_look, false) && m_game->empty() && m_client->state().value("session").toObject().value("name").toString().isEmpty()) {
            m_quiet = true;
            QTimer::singleShot(0, this, [this] {
                if (m_game->empty())
                    loadStandard();
                else
                    m_quiet = false;
            });
        }
        if (m_settle.isActive())
            m_settle.start();
        placeAgain();
        check();
    });
    // the order of the songs is not in mark() (they move as they play): a move is a change
    connect(client, &OvcpClient::sentLine, this, [this](const QString &line) {
        if (line.startsWith("MOVE ") && !m_saved.isEmpty()) {
            m_saved = "moved";
            keep();
            check();
        }
    });
}

QString OvcpGameTypes::file() const { return isShipped(m_path) ? QString() : QFileInfo(m_path).fileName(); }

QJsonArray OvcpGameTypes::shipped() const { return QJsonDocument::fromJson(readText(m_dir + "/index.json").toUtf8()).array(); }

/// What the list has of a game type's names in the language used now; empty for English, which is in the file.
static QJsonObject wordsOf(const QJsonObject &entry) { return entry.value(QLocale().name().left(2)).toObject(); }

QJsonObject OvcpGameTypes::shippedFile(const QJsonObject &entry) const {
    QJsonObject gt = QJsonDocument::fromJson(readText(m_dir + "/" + entry.value("file").toString()).toUtf8()).object();
    const QJsonObject words = wordsOf(entry), names = words.value("lanes").toObject();
    if (gt.isEmpty() || words.isEmpty())
        return gt;
    gt["name"] = words.value("name");
    gt["description"] = words.value("about");
    QJsonArray lanes = gt.value("lanes").toArray();
    for (QJsonValueRef v : lanes) {
        QJsonObject l = v.toObject();
        l["name"] = names.value(l.value("lane").toString()).toString(l.value("name").toString());
        v = l;
    }
    gt["lanes"] = lanes;
    // those of the automations that have a name of their own, in their order
    QJsonArray all = gt.value("automation").toArray(), called = words.value("automation").toArray();
    for (QJsonValueRef v : all)
        if (QJsonObject a = v.toObject(); a.contains("name") && !called.isEmpty()) {
            a["name"] = called.takeAt(0);
            v = a;
        }
    if (!all.isEmpty())
        gt["automation"] = all;
    return gt;
}

QString OvcpGameTypes::textOf(const QString &path) const {
    for (const QJsonValue &v : shipped())
        if (isShipped(path) && path == m_dir + "/" + v.toObject().value("file").toString() && !wordsOf(v.toObject()).isEmpty())
            return compact(shippedFile(v.toObject()));
    return readText(path);
}

bool OvcpGameTypes::comes(const QString &name) const {
    const QJsonArray all = shipped();
    const auto is = [&](const QJsonObject &o) { return o.value("name").toString().compare(name.trimmed(), Qt::CaseInsensitive) == 0; };
    return std::any_of(all.begin(), all.end(), [&](const QJsonValue &v) { return is(v.toObject()) || is(wordsOf(v.toObject())); });
}

QString OvcpGameTypes::nowText() const {
    const qsizetype pads = m_game->orderedLanes().size();
    if (!pads)
        return tr("No shortcuts yet: load a game type.");
    return (m_path.isEmpty() ? QString() : file() + " · ") + (pads == 1 ? tr("1 shortcut") : tr("%1 shortcuts").arg(pads));
}

// ---------- what is this app's alone ----------

void OvcpGameTypes::applyClient(const QJsonObject &client) {
    m_own = client;
    QStringList order, hidden;
    for (const QJsonValue &v : client.value("pads").toArray()) {
        const QString addr = v.toObject().value("lane").toString();
        if (addr.isEmpty() || order.contains(addr))
            continue;
        order << addr;
        if (!v.toObject().value("show").toBool(true))
            hidden << addr;
    }
    QStringList use;
    for (const QJsonValue &v : client.value("order").toArray())
        if (const QString addr = v.toString(); !addr.isEmpty() && !use.contains(addr))
            use << addr;
    m_game->setPadView(order, hidden, use);
    QList<int> buses;
    for (const QJsonValue &v : client.value("buses").toArray())
        buses << v.toInt();
    m_game->setBuses(buses);
    m_draft.clear();
    emit draftChanged();
    placeAgain();
}

QJsonObject OvcpGameTypes::laidOut(const QJsonObject &gt, QJsonObject own) const {
    if (own.contains("order") || own.contains("pads"))
        return own;
    const QJsonArray lanes = gt.value("lanes").toArray();
    // The engine reads the shipped files too and knows no order, so that is in the list of them. A copy in the operator's
    // folder is known by its lanes.
    for (const QJsonValue &v : shipped())
        if (shippedFile(v.toObject()).value("lanes").toArray() == lanes) {
            own["order"] = v.toObject().value("order");
            return own;
        }
    QJsonArray order;
    for (const QJsonValue &l : lanes)
        order << l.toObject().value("lane");
    own["order"] = order;
    return own;
}

void OvcpGameTypes::setDecks(Controls *controls) {
    m_decks = controls;
    connect(controls, &Controls::decksChanged, this, &OvcpGameTypes::check);
    // a deck that is added gets the keys the preset has for it
    connect(controls, &Controls::deckAdded, this, [this](Control *deck) {
        if (const QJsonObject d = deckOf(m_own, deck, int(m_decks->decks().indexOf(deck))); !d.value("keys").toObject().isEmpty())
            applyDeck(deck, d);
    });
}

QJsonObject OvcpGameTypes::deckOf(const QJsonObject &own, const Control *deck, int n) {
    const QJsonObject d = own.value("decks").toObject().value(deck->serial()).toObject();
    return d.isEmpty() && n == 0 ? own.value("deck").toObject() : d;
}

void OvcpGameTypes::applyDeck(Control *deck, const QJsonObject &d) {
    if (!d.contains("keys"))
        return;
    const QStringList size = d.value("size").toString().split('x');
    if (size.size() == 2)
        deck->setSize({size[0].toInt(), size[1].toInt()});
    const QJsonObject keys = d.value("keys").toObject();
    keys.isEmpty() ? deck->clearKeys() : deck->setKeys(keys);
}

void OvcpGameTypes::applyDecks(const QJsonObject &own) {
    const QList<Control *> decks = m_decks ? m_decks->decks() : QList<Control *>();
    for (int n = 0; n < decks.size(); ++n)
        applyDeck(decks[n], deckOf(own, decks[n], n));
}

bool OvcpGameTypes::decksDiffer(const QJsonObject &own) const {
    const QList<Control *> decks = m_decks ? m_decks->decks() : QList<Control *>();
    for (int n = 0; n < decks.size(); ++n)
        if (const QJsonObject d = deckOf(own, decks[n], n); d.contains("keys") && d.value("keys") != QJsonValue(decks[n]->keys()))
            return true;
    return false;
}

QJsonObject OvcpGameTypes::withDecks(QJsonObject own) const {
    const QList<Control *> all = m_decks ? m_decks->decks() : QList<Control *>();
    QJsonObject decks = own.value("decks").toObject();
    for (int n = 0; n < all.size(); ++n) {
        const Control *c = all[n];
        // a layout from before there was one grid is not known here: it is taken over when it is edited
        const bool before = c->keys().isEmpty() && std::any_of(Deck::models().begin(), Deck::models().end(), [&](const Deck::Model &m) { return !c->layoutBefore(m.id).isEmpty(); });
        if (before)
            continue;
        QJsonObject d = n == 0 ? own.value("deck").toObject() : decks.value(c->serial()).toObject();
        d.remove("size");
        d["keys"] = c->keys();
        if (const QSize s = c->size(); !s.isEmpty())
            d["size"] = QString("%1x%2").arg(s.width()).arg(s.height());
        if (n == 0) {
            own["deck"] = d;
            decks.remove(c->serial()); // it was not the first when this was saved
        } else {
            decks[c->serial()] = d;
        }
    }
    decks.isEmpty() ? own.remove("decks") : void(own["decks"] = decks);
    return own;
}

// ---------- In-game's shortcuts ----------

QStringList OvcpGameTypes::known() const {
    QStringList out;
    for (const QJsonValue &v : m_own.value("pads").toArray())
        out << v.toObject().value("lane").toString();
    return out;
}

Shortcuts::List OvcpGameTypes::kept() const {
    if (!m_own.contains("shortcuts")) {
        QMap<QString, QRect> before; // the free places of #123
        const QJsonObject o = m_own.value("ingame").toObject();
        for (auto it = o.begin(); it != o.end(); ++it)
            if (const QJsonArray a = it->toArray(); a.size() == 4)
                before[it.key()] = {a[0].toInt(), a[1].toInt(), a[2].toInt(), a[3].toInt()};
        return Shortcuts::fromBefore(before, m_game->shownLanes());
    }
    Shortcuts::List l = Shortcuts::read(m_own.value("shortcuts").toArray());
    QStringList gone;
    for (const Shortcuts::Shortcut &s : l)
        for (const Shortcuts::Action &a : s.actions)
            if (a.kind == "play" && m_game->lane(a.arg).isEmpty())
                gone << a.arg;
    l = Shortcuts::without(l, gone);
    // a lane made since then gets one, as long as there is room
    const QStringList were = known();
    for (const OvcpGame::LaneAt &x : m_game->shortcuts()) {
        if (were.contains(x.addr) || std::any_of(l.begin(), l.end(), [&](const auto &s) { return s.id == x.addr || s.lane() == x.addr; }))
            continue;
        Shortcuts::Shortcut s;
        s.id = x.addr;
        s.actions = {{"play", x.addr}};
        if (const auto more = Shortcuts::added(l, s))
            l = *more;
    }
    return l;
}

void OvcpGameTypes::keepShortcuts(const Shortcuts::List &list) {
    m_own.remove("ingame");
    if (Shortcuts::inOrder(list) == Shortcuts::inOrder(Shortcuts::standard(laneUse()))) {
        // as it comes: every lane has one, also those made later
        m_own.remove("shortcuts");
        m_game->setPadView(m_game->padOrder(), {}, m_game->useOrder());
    } else {
        m_own["shortcuts"] = Shortcuts::write(list);
        QStringList hidden; // for a version from before, and to know a lane made later
        for (const OvcpGame::LaneAt &l : m_game->orderedLanes())
            if (std::none_of(list.begin(), list.end(), [&](const auto &s) { return std::any_of(s.actions.begin(), s.actions.end(), [&](const auto &a) { return a.kind == "play" && a.arg == l.addr; }); }))
                hidden << l.addr;
        m_game->setPadView(m_game->padOrder(), hidden, m_game->useOrder());
    }
    m_own = clientPart();
    keep();
    placeAgain();
    check();
}

QStringList OvcpGameTypes::laneUse() const {
    QStringList out;
    for (const OvcpGame::LaneAt &l : m_game->shortcuts())
        out << l.addr;
    return out;
}

void OvcpGameTypes::placeAgain() {
    if (!m_game->up())
        return;
    m_game->setShortcuts(kept());
    if (!editing())
        return;
    // music that starts meanwhile is a game that goes on: what was changed is kept, and In-game plays again
    for (const QString &addr : playing())
        if (!m_played.contains(addr)) {
            editDone(true);
            emit toast(tr("The music started: the shortcuts are locked again"));
            return;
        }
    QStringList gone;
    for (const Shortcuts::Shortcut &s : std::as_const(m_draft))
        for (const Shortcuts::Action &a : s.actions)
            if (a.kind == "play" && m_game->lane(a.arg).isEmpty())
                gone << a.arg;
    if (!gone.isEmpty())
        m_draft = Shortcuts::without(m_draft, gone);
    emit draftChanged();
}

QStringList OvcpGameTypes::playing() const {
    QStringList out;
    for (const OvcpGame::LaneAt &l : m_game->orderedLanes())
        if (laneView(l.lane).st == "playing")
            out << l.addr;
    return out;
}

QVariantList OvcpGameTypes::blocks() const {
    QVariantList out;
    for (const Shortcuts::Shortcut &s : m_draft) {
        const QJsonObject lane = m_game->lane(s.lane());
        auto [icon, color] = lane.isEmpty() ? std::pair<QString, QString>(Shortcuts::iconOf(s.actions.value(0)), s.does("stopnow") ? "danger" : "acc") : lookOf(lane);
        QVariantList actions;
        for (const Shortcuts::Action &a : s.actions)
            actions << QVariantMap{{"kind", a.kind}, {"arg", a.arg}};
        QVariantMap sizes;
        for (const char z : {'X', 'S', 'M', 'L'})
            sizes[Shortcuts::sizeName(z)] = z == s.size || Shortcuts::sized(m_draft, s.id, z).has_value();
        const QRect at = s.cells();
        out << QVariantMap{{"id", s.id}, {"own", s.name}, {"ownIcon", s.icon}, {"ownColor", s.color}, {"name", s.name.isEmpty() ? lane.value("name").toString() : s.name}, {"icon", s.icon.isEmpty() ? icon : s.icon},
                           {"color", s.color.isEmpty() ? color : s.color}, {"size", Shortcuts::sizeName(s.size)}, {"x", at.x() / 2.}, {"y", at.y() / 2.}, {"w", at.width() / 2.}, {"h", at.height() / 2.},
                           {"sizes", sizes}, {"lane", s.lane()}, {"actions", actions}};
    }
    return out;
}

bool OvcpGameTypes::blockRoom() const { return Shortcuts::added(m_draft, {"new", {}, {}, {}, 'S', {}, {{"stop", {}}}}).has_value(); }

void OvcpGameTypes::edit() {
    if (editing() || !m_game->up())
        return;
    m_played = playing();
    m_draft = m_game->shortcutList();
    emit draftChanged();
}

void OvcpGameTypes::editDone(bool keepIt) {
    if (!editing())
        return;
    const Shortcuts::List now = m_draft;
    m_draft.clear();
    if (keepIt && now != m_game->shortcutList())
        keepShortcuts(now);
    emit draftChanged();
}

void OvcpGameTypes::asItCame() {
    if (!editing())
        return;
    m_draft = Shortcuts::standard(laneUse());
    emit draftChanged();
}

/// The place nearest to this one, in cells, that a block of its size can have.
static QPoint nearest(const Shortcuts::List &l, const QString &id, double x, double y) {
    const bool small = std::any_of(l.begin(), l.end(), [&](const auto &s) { return s.id == id && s.size == 'X'; });
    return small ? QPoint(qRound(x * 2), qRound(y * 2)) : QPoint(qRound(x) * 2, qRound(y) * 2);
}

void OvcpGameTypes::moveBlock(const QString &id, double x, double y) {
    m_draft = Shortcuts::moved(m_draft, id, nearest(m_draft, id, x, y));
    emit draftChanged();
}

QRectF OvcpGameTypes::blockMovedTo(const QString &id, double x, double y) const {
    for (const Shortcuts::Shortcut &s : Shortcuts::moved(m_draft, id, nearest(m_draft, id, x, y)))
        if (s.id == id)
            return {QPointF(s.at) / 2, QSizeF(s.cells().size()) / 2};
    return {};
}

void OvcpGameTypes::sizeBlock(const QString &id, const QString &size) {
    if (const auto l = Shortcuts::sized(m_draft, id, Shortcuts::sizeOf(size)))
        m_draft = *l;
    emit draftChanged();
}

QString OvcpGameTypes::setBlock(const QString &id, const QVariantMap &is) {
    if (!editing())
        return tr("The shortcuts are locked");
    Shortcuts::Shortcut s;
    s.id = id.isEmpty() ? Shortcuts::freeId(m_draft) : id;
    for (const QVariant &v : is.value("actions").toList())
        s.actions << Shortcuts::Action{v.toMap().value("kind").toString(), v.toMap().value("arg").toString()};
    if (s.actions.isEmpty())
        return tr("Choose what it does");
    // a name and a look that are the lane's own are not kept: they follow the lane
    const QJsonObject lane = m_game->lane(s.lane());
    const auto [icon, color] = lane.isEmpty() ? std::pair<QString, QString>(Shortcuts::iconOf(s.actions[0]), QString()) : lookOf(lane);
    s.name = is.value("name").toString().trimmed();
    if (s.name == lane.value("name").toString())
        s.name.clear();
    s.icon = is.value("icon").toString() == icon ? QString() : is.value("icon").toString();
    s.color = is.value("color").toString() == color ? QString() : is.value("color").toString();
    s.size = Shortcuts::sizeOf(is.value("size").toString());
    if (s.size == 'X' && !Shortcuts::maySmall(s))
        s.size = 'S'; // it was one before it did this too
    if (id.isEmpty()) {
        const auto l = Shortcuts::added(m_draft, s);
        if (!l)
            return tr("There is no room: make another shortcut smaller first");
        m_draft = *l;
    } else {
        Shortcuts::List l = m_draft;
        for (Shortcuts::Shortcut &was : l)
            if (was.id == id) {
                s.at = was.at;
                was.name = s.name, was.icon = s.icon, was.color = s.color, was.actions = s.actions;
            }
        const auto sized = Shortcuts::sized(l, id, s.size);
        if (!sized)
            return tr("There is no room for that size");
        m_draft = *sized;
    }
    emit draftChanged();
    return {};
}

void OvcpGameTypes::copyBlock(const QString &id) {
    for (Shortcuts::Shortcut s : std::as_const(m_draft))
        if (s.id == id) {
            s.id = Shortcuts::freeId(m_draft);
            auto l = Shortcuts::added(m_draft, s);
            if (!l) {
                s.size = 'S';
                l = Shortcuts::added(m_draft, s);
            }
            if (l)
                m_draft = *l;
            else
                emit toast(tr("There is no room: make another shortcut smaller first"));
            break;
        }
    emit draftChanged();
}

void OvcpGameTypes::removeBlock(const QString &id) {
    m_draft = Shortcuts::removed(m_draft, id);
    emit draftChanged();
}

QJsonObject OvcpGameTypes::clientPart() const {
    QJsonArray pads;
    for (const OvcpGame::LaneAt &l : m_game->orderedLanes()) {
        QJsonObject p{{"lane", l.addr}};
        if (m_game->hiddenPads().contains(l.addr))
            p["show"] = false;
        pads << p;
    }
    QJsonObject own = m_own;
    own["pads"] = pads;
    if (const QStringList use = m_game->useOrder(); !use.isEmpty())
        own["order"] = QJsonArray::fromStringList(use);
    return withDecks(own);
}

QString OvcpGameTypes::mark() const {
    QJsonArray all;
    for (const OvcpGame::LaneAt &l : m_game->orderedLanes()) {
        QStringList clips;
        for (const LaneSong &s : laneSongs(l.lane))
            clips << s.clip;
        clips.sort();
        QJsonObject o{{"lane", l.addr}, {"clips", QJsonArray::fromStringList(clips)}, {"show", !m_game->hiddenPads().contains(l.addr)}};
        for (const char *k : {"name", "color", "icon", "resume", "auto", "mix", "loop", "shuffle", "hold", "shape", "starts", "ends", "then", "with"})
            if (const QJsonValue v = l.lane.value(k); !v.isNull() && !v.isUndefined() && v != QJsonValue(false) && v != QJsonValue(QJsonObject()))
                o[k] = v;
        all << o;
    }
    // this app's own, only when there is any: a preset from before is not changed by that
    if (const QJsonObject placed = m_own.value("ingame").toObject(); !placed.isEmpty())
        all << QJsonObject{{"ingame", placed}};
    if (const QJsonArray own = m_own.value("shortcuts").toArray(); !own.isEmpty())
        all << QJsonObject{{"shortcuts", own}};
    if (const QStringList use = m_game->useOrder(); !use.isEmpty())
        all << QJsonObject{{"order", QJsonArray::fromStringList(use)}};
    if (!m_game->sport().isEmpty())
        all << QJsonObject{{"sport", m_game->sport()}};
    if (const QJsonArray buses = m_own.value("buses").toArray(); !buses.isEmpty())
        all << QJsonObject{{"buses", buses}};
    const QJsonObject own = withDecks(m_own);
    const auto keysOf = [](const QJsonObject &d) { // no more than what can be set here
        QJsonObject is{{"keys", d.value("keys")}};
        if (d.contains("size"))
            is["size"] = d.value("size");
        return is;
    };
    if (const QJsonObject d = own.value("deck").toObject(); !d.value("keys").toObject().isEmpty())
        all << QJsonObject{{"deck", keysOf(d)}};
    const QJsonObject others = own.value("decks").toObject();
    for (auto it = others.begin(); it != others.end(); ++it)
        if (!it->toObject().value("keys").toObject().isEmpty())
            all << QJsonObject{{"deck-" + it.key(), keysOf(it->toObject())}};
    return QString::fromLatin1(QCryptographicHash::hash(QJsonDocument(all).toJson(QJsonDocument::Compact), QCryptographicHash::Sha1).toHex());
}

void OvcpGameTypes::check() {
    // away from the server nothing is known of the pads; while what was loaded or saved settles, nothing is changed
    if (m_game->up())
        m_dirty = !m_settle.isActive() && !m_saved.isEmpty() && m_saved != mark();
    emit changed();
}

void OvcpGameTypes::settle() {
    m_settle.start();
    keep();
    check();
}

void OvcpGameTypes::keep() {
    m_store.setValue("preset/path", m_path);
    m_store.setValue("preset/name", m_name);
    m_store.setValue("preset/description", m_description);
    m_store.setValue("preset/saved", m_saved);
    m_store.setValue("preset/client", compact(m_own));
}

// ---------- the files ----------

void OvcpGameTypes::readPresets() {
    QDir().mkpath(m_folder);
    m_presets.clear();
    const auto add = [&](const QString &path, const QJsonObject &o, bool comes) {
        const QJsonArray lanes = o.value("lanes").toArray();
        qsizetype songs = 0, pads = lanes.size();
        for (const QJsonValue &l : lanes)
            songs += l.toObject().value("clips").toArray().size();
        const QJsonObject own = o.value("client").toObject();
        // Announce and the transitions are in every one: the others are told
        if (own.contains("shortcuts")) {
            const Shortcuts::List l = Shortcuts::read(own.value("shortcuts").toArray());
            pads = std::count_if(l.begin(), l.end(), [](const auto &s) { return s.does("play") || s.does("run"); });
        } else {
            for (const QJsonValue &p : own.value("pads").toArray())
                pads -= !p.toObject().value("show").toBool(true);
        }
        m_presets << QVariantMap{{"file", path}, {"name", o.value("name").toString()}, {"description", o.value("description").toString()}, {"comes", comes}, {"current", path == m_path},
                                 {"lanes", int(lanes.size())}, {"shortcuts", int(pads)}, {"songs", int(songs)}, {"automations", int(o.value("automation").toArray().size())}};
    };
    QList<QJsonArray> theirs;
    for (const QJsonValue &v : shipped()) {
        const QString path = m_dir + "/" + v.toObject().value("file").toString();
        const QJsonObject o = shippedFile(v.toObject());
        theirs << o.value("lanes").toArray();
        add(path, o, true);
    }
    const QDir dir(m_folder);
    for (const QString &name : dir.entryList({"*.json"}, QDir::Files, QDir::Name | QDir::IgnoreCase | QDir::LocaleAware)) {
        const QString path = dir.filePath(name);
        const QJsonObject o = QJsonDocument::fromJson(readText(path).toUtf8()).object();
        if (o.value("format").toString() != "rinkdj-game-type")
            continue;
        // a version from before put copies of the shipped ones there: one never changed is not told twice
        if (path != m_path && !o.contains("client") && theirs.contains(o.value("lanes").toArray()))
            continue;
        add(path, o, false);
    }
    emit presetsChanged();
}

void OvcpGameTypes::fail(const QString &why) {
    m_preview = {{"kind", "error"}, {"title", "NOT LOADED"}, {"error", why}};
    m_json.clear();
    emit previewChanged();
}

void OvcpGameTypes::loadFile(const QString &pathOrUrl) {
    const QString path = localPath(pathOrUrl);
    QFile f(path);
    if (!f.open(QIODevice::ReadOnly)) {
        fail(tr("%1 could not be read").arg(QFileInfo(path).fileName()));
        return;
    }
    previewText(isShipped(path) ? textOf(path) : QString::fromUtf8(f.readAll()), path);
}

void OvcpGameTypes::loadCopy(const QString &path) {
    QFile f(path);
    if (!f.open(QIODevice::ReadOnly))
        fail(tr("%1 could not be read").arg(QFileInfo(path).fileName()));
    else
        previewText(QString::fromUtf8(f.readAll()), {});
}

/// Of a plan made at home (#179): the venue it is for, and the songs to be checked and those no file here covers, by title.
QVariantMap OvcpGameTypes::planFound(const QJsonObject &said) const {
    const auto titles = [&](const char *k) {
        QStringList out;
        for (const QJsonValue &v : said.value(k).toArray()) {
            const QString t = m_client->trackTitle(v.toString()); // a file goes by its name, as everywhere
            out << (t.isEmpty() ? title(v.toString()) : t);
        }
        return out;
    };
    return {{"venue", said.value("venue").toString()}, {"check", titles("check")}, {"uncovered", titles("uncovered")}};
}

void OvcpGameTypes::previewText(const QString &text, const QString &path) {
    QJsonParseError err;
    const QJsonDocument doc = QJsonDocument::fromJson(text.toUtf8(), &err);
    if (!doc.isObject()) {
        fail(tr("Not a game type file: %1").arg(err.error ? err.errorString() : tr("not a JSON object")));
        return;
    }
    QJsonObject gt = doc.object();
    const QJsonObject own = laidOut(gt, gt.value("client").toObject());
    gt.remove("client");
    const QString json = compact(gt);
    const QString id = m_client->request("GAMETYPE CHECK " + json, [this, gt, json, own, path](const OvcpMessage &m) {
        if (!m.ok()) {
            fail(refusalReason(m.head));
            return;
        }
        const GameTypePreview p = gameTypePreview(gt, m.json());
        // the pads gone, as they look now
        QVariantList gone, after;
        for (const OvcpGame::LaneAt &l : m_game->orderedLanes())
            if (p.gone.contains(l.addr)) {
                const auto [icon, color] = lookOf(l.lane);
                gone << QVariantMap{{"name", l.lane.value("name").toString()}, {"icon", icon}, {"color", color}};
            }
        for (const QJsonObject &l : p.after) {
            const auto [icon, color] = lookOf(l);
            after << QVariantMap{{"name", l.value("name").toString()}, {"icon", icon}, {"color", color}};
        }
        m_preview = {{"kind", "preview"}, {"name", p.name}, {"description", p.description}, {"after", after}, {"gone", gone},
                     {"missing", p.missing}, {"mustStop", p.mustStop}, {"unsaved", m_dirty ? m_name : QString()},
                     {"deck", decksDiffer(own)}};
        m_preview.insert(planFound(m.json()));
        m_json = json;
        m_newOwn = own;
        m_newPath = path;
        m_newDescription = gt.value("description").toString();
        emit previewChanged();
    });
    if (id.isEmpty())
        emit toast(tr("Game types: not connected to the server"));
}

void OvcpGameTypes::confirm() {
    if (m_json.isEmpty() || m_preview.value("kind") != "preview")
        return;
    m_stops = 0;
    if (m_preview.value("mustStop").toBool()) {
        m_game->stopNow();
        m_stops = 20;
    }
    load(m_json, m_preview.value("name").toString());
}

void OvcpGameTypes::cancel() {
    m_preview.clear();
    m_json.clear();
    emit previewChanged();
}

void OvcpGameTypes::load(const QString &json, const QString &name) {
    if (m_busy)
        return;
    m_busy = true;
    emit previewChanged();
    const QString id = m_client->request("GAMETYPE LOAD " + json, [this, json, name](const OvcpMessage &m) {
        m_busy = false;
        // the server loads one only while nothing sounds, and the stop that was sent first may not be done yet
        if (!m.ok() && m.code == 403 && m.refusal == "gametype.stop_music" && m_stops > 0) {
            --m_stops;
            QTimer::singleShot(100, this, [this, json, name] {
                if (m_preview.value("kind") != "preview")
                    return; // called off meanwhile
                m_game->stopNow();
                load(json, name);
            });
            return;
        }
        const bool quiet = std::exchange(m_quiet, false);
        if (!m.ok() && quiet) {
            m_preview.clear(); // a screen that may only look, or another was first
        } else if (!m.ok()) {
            const bool stop = m.code == 403 && (m.refusal == "gametype.stop_music" || m.head.contains("stop the music"));
            m_preview = {{"kind", "error"},
                         {"title", QString("%1 WAS NOT LOADED").arg(name.isEmpty() ? QString("THE GAME TYPE") : name.toUpper())},
                         {"error", stop ? tr("Stop the music first: a game type loads only while nothing plays.") : refusalReason(m.head)}};
        } else {
            const QJsonObject done = m.json();
            QStringList missing;
            for (const QJsonValue &v : done.value("missing").toArray())
                missing << v.toObject().value("title").toString(v.toObject().value("clip").toString());
            m_name = done.value("name").toString(name);
            m_path = m_newPath;
            m_description = m_newDescription;
            m_preview = {{"kind", "done"}, {"name", m_name}, {"missing", missing}};
            m_preview.insert(planFound(done));
            applyClient(m_newOwn);
            applyDecks(m_newOwn);
            settle();
            readPresets();
            if (quiet)
                m_preview.clear();
            else
                emit toast(tr("%1 loaded").arg(m_name));
        }
        m_json.clear();
        emit previewChanged();
    });
    if (id.isEmpty()) {
        m_busy = false;
        emit previewChanged();
        emit toast(tr("Game types: not connected to the server"));
    }
}

void OvcpGameTypes::loadStandard() {
    const QJsonArray all = shipped();
    QJsonObject standard = all.first().toObject();
    for (const QJsonValue &v : all)
        if (v.toObject().value("standard").toBool())
            standard = v.toObject();
    const QString path = m_dir + "/" + standard.value("file").toString(), text = textOf(path);
    const QJsonObject gt = QJsonDocument::fromJson(text.toUtf8()).object();
    if (gt.isEmpty()) {
        emit toast(tr("The standard game type could not be read"));
        return;
    }
    if (!m_game->orderedLanes().isEmpty()) {
        previewText(text, path);
        return;
    }
    m_newPath = path;
    m_newOwn = laidOut(gt, {});
    m_newDescription = gt.value("description").toString();
    load(compact(gt), standard.value("name").toString());
}

void OvcpGameTypes::save() {
    if (!file().isEmpty())
        write(m_name, m_path);
}

bool OvcpGameTypes::saveAs(const QString &name, bool replace) {
    const QString n = name.trimmed().isEmpty() ? tr("My game type") : name.trimmed();
    readPresets(); // makes the folder
    const QString path = m_folder + "/" + gameTypeFile(n);
    if (comes(n) || (!replace && path != m_path && QFile::exists(path)))
        return false;
    write(n, path);
    return true;
}

void OvcpGameTypes::saveCopy(const QString &name, const QString &folder) {
    write(name.trimmed().isEmpty() ? tr("My game type") : name.trimmed(), folder + "/" + gameTypeFile(name), true);
}

void OvcpGameTypes::copyFile(const QString &path, const QString &folder) {
    const QString text = textOf(path), to = folder + "/" + gameTypeFile(QJsonDocument::fromJson(text.toUtf8()).object().value("name").toString());
    QSaveFile f(to);
    if (text.isEmpty() || !f.open(QIODevice::WriteOnly) || f.write(text.toUtf8()) < 0 || !f.commit())
        emit toast(tr("Cannot write %1").arg(to));
    else
        emit toast(tr("Saved %1 to %2").arg(QFileInfo(to).completeBaseName(), QDir(folder).dirName()));
}

bool OvcpGameTypes::renameFile(const QString &path, const QString &name) {
    const QString n = name.trimmed(), to = m_folder + "/" + gameTypeFile(n);
    QJsonObject o = QJsonDocument::fromJson(readText(path).toUtf8()).object();
    if (n.isEmpty() || o.isEmpty() || isShipped(path) || comes(n) || (to != path && QFile::exists(to) && to.compare(path, Qt::CaseInsensitive) != 0))
        return false;
    o["name"] = n;
    QSaveFile f(to);
    if (!f.open(QIODevice::WriteOnly) || f.write(QJsonDocument(o).toJson(QJsonDocument::Indented)) < 0 || !f.commit()) {
        emit toast(tr("Cannot write %1").arg(to));
        return true;
    }
    // the old one goes only when the new is there, and is another file: on some disks big and small letters are the same
    if (to != path && QFileInfo(to).canonicalFilePath() != QFileInfo(path).canonicalFilePath())
        QFile::remove(path);
    if (path == m_path) {
        m_path = to;
        m_name = n;
        keep();
        emit changed();
    }
    readPresets();
    return true;
}

void OvcpGameTypes::deleteFile(const QString &path) {
    if (isShipped(path))
        return;
    const QString name = QJsonDocument::fromJson(readText(path).toUtf8()).object().value("name").toString();
    if (!QFile::remove(path)) {
        emit toast(tr("%1 could not be deleted").arg(name));
        return;
    }
    if (path == m_path) {
        // what is loaded stays, and is no file's any more
        m_path.clear();
        m_name.clear();
        m_saved.clear();
        keep();
        check();
    }
    readPresets();
    emit toast(tr("%1 deleted").arg(name));
}

void OvcpGameTypes::write(const QString &name, const QString &path, bool copy) {
    const QString id = m_client->request("GAMETYPE GET " + OvcpLine::quote(name), [this, name, path, copy](const OvcpMessage &m) {
        QJsonObject gt = m.json();
        if (!m.ok() || gt.isEmpty()) {
            emit toast(tr("Not saved: %1").arg(refusalReason(m.head)));
            return;
        }
        // GAMETYPE GET knows no description, and nothing of this app's part
        if (!m_description.isEmpty())
            gt["description"] = m_description;
        const QJsonObject own = clientPart();
        gt["client"] = own;
        QSaveFile f(path);
        if (!f.open(QIODevice::WriteOnly) || f.write(QJsonDocument(gt).toJson(QJsonDocument::Indented)) < 0 || !f.commit()) {
            emit toast(tr("Cannot write %1").arg(path));
            return;
        }
        if (copy) {
            emit toast(tr("Saved %1 to %2").arg(name, QFileInfo(path).dir().dirName()));
            emit savedTo(path);
            return;
        }
        m_name = name;
        m_path = path;
        m_own = own;
        // what is there now is what was saved: a change right after is a change
        m_settle.stop();
        m_saved = mark();
        keep();
        check();
        readPresets();
        emit toast(tr("Saved %1").arg(name));
        emit savedTo(path);
    });
    if (id.isEmpty())
        emit toast(tr("Not saved: not connected to the server"));
}

// ---------- the pads ----------

void OvcpGameTypes::send(const QString &cmd, const QString &what, std::function<void()> done) {
    const QString id = m_client->request(cmd, [this, what, done](const OvcpMessage &m) {
        if (!m.ok()) {
            const QString why = refusalReason(m.head);
            emit toast(what + ": " + (why.isEmpty() ? tr("the server refused it") : why));
        } else if (done) {
            done();
        }
    });
    if (id.isEmpty())
        emit toast(tr("%1: not connected to the server").arg(what));
}

void OvcpGameTypes::setSport(const QString &sport) {
    send("GAMETYPE SPORT " + (sport.isEmpty() ? QString("NONE") : sport), tr("Sport"));
}

void OvcpGameTypes::setShow(const QString &addr, bool on) {
    Shortcuts::List l = m_game->shortcutList();
    const Shortcuts::List standard = Shortcuts::standard(laneUse());
    if (on && Shortcuts::inOrder(Shortcuts::removed(standard, addr)) == Shortcuts::inOrder(l)) {
        l = standard; // the only one that was gone: in its own place and size
    } else if (on) {
        Shortcuts::Shortcut s;
        s.id = std::any_of(l.begin(), l.end(), [&](const auto &x) { return x.id == addr; }) ? Shortcuts::freeId(l) : addr;
        s.actions = {{"play", addr}};
        const auto more = Shortcuts::added(l, s);
        if (!more) {
            emit toast(tr("There is no room in In-game: make another shortcut smaller first"));
            return;
        }
        l = *more;
    } else {
        for (const Shortcuts::Shortcut &s : m_game->shortcutList())
            if (s.lane() == addr)
                l = Shortcuts::removed(l, s.id);
    }
    keepShortcuts(l);
}

void OvcpGameTypes::movePad(const QString &addr, int by) {
    const QStringList of = laneOrder(addr.section('-', 0, 0).toInt());
    if (const qsizetype from = of.indexOf(addr); from >= 0)
        placeLane(addr, addr.section('-', 0, 0).toInt(), int(qBound(qsizetype(0), from + by, of.size() - 1)));
}

QStringList OvcpGameTypes::laneOrder(int ch) const {
    QStringList of;
    for (const OvcpGame::LaneAt &l : m_game->orderedLanes())
        if (!ch || l.addr.section('-', 0, 0).toInt() == ch)
            of << l.addr;
    return of;
}

void OvcpGameTypes::placeLane(const QString &addr, int ch, int at) {
    if (const QString why = OvcpRules::laneStuck(m_game->lane(addr)); !why.isEmpty()) {
        emit toast(why); // it says which lane covers which: never while it plays (#316)
        return;
    }
    QStringList of = laneOrder(ch);
    const qsizetype was = of.indexOf(addr);
    of.removeAll(addr);
    at = qBound(0, at, int(of.size()));
    const auto put = [this, addr, ch, at](const QString &as, const QStringList &group) {
        QStringList order = laneOrder();
        order.removeAll(addr);
        // in front of the one it comes before, else after the last of the group
        const qsizetype next = at < group.size() ? order.indexOf(group[at]) : group.isEmpty() ? order.size() : order.indexOf(group.last()) + 1;
        order.insert(next < 0 ? order.size() : next, as);
        QStringList hidden = m_game->hiddenPads();
        hidden.replaceInStrings(QRegularExpression("^" + addr + "$"), as);
        // In-game has an order of its own: the one moved comes beside the same lane there, and no other moves
        QStringList use = m_game->useOrder();
        if (!use.isEmpty() && as != addr) {
            use.replaceInStrings(QRegularExpression("^" + addr + "$"), as); // to another bus: its place stays
        } else if (!use.isEmpty()) {
            use.removeAll(addr);
            const qsizetype i = at < group.size() ? use.indexOf(group[at]) : -1, last = at > 0 ? use.indexOf(group[at - 1]) : -1;
            use.insert(i >= 0 ? i : last >= 0 ? last + 1 : use.size(), as);
        }
        m_game->setPadView(order, hidden, use);
        m_own = clientPart();
        keep();
    };
    if (was >= 0) {
        if (was != at) {
            put(addr, of);
            emit placed(addr, int(was), addr, at);
        }
        return;
    }
    // to another group (#264): the server moves it with its songs, and its place in In-game stays
    const QString as = laneBetween(m_game->channels(), ch, at ? of[at - 1] : QString(), at < of.size() ? of[at] : QString());
    if (as.isEmpty())
        return;
    const int old = int(laneOrder(addr.section('-', 0, 0).toInt()).indexOf(addr));
    send(QString("LANE MOVE %1 %2").arg(addr, as), tr("Move lane"), [this, put, addr, as, of, old, at] {
        if (QJsonObject placed = m_own.value("ingame").toObject(); placed.contains(addr)) {
            placed[as] = placed.take(addr);
            m_own["ingame"] = placed;
        }
        if (m_own.contains("shortcuts"))
            m_own["shortcuts"] = Shortcuts::write(Shortcuts::renamed(Shortcuts::read(m_own.value("shortcuts").toArray()), addr, as));
        put(as, of);
        emit moved(addr, as);
        emit placed(addr, old, as, at);
    });
}

static QString thenWords(const QString &to, int n, bool beat) {
    const QString how = beat ? QString("BEAT %1").arg(qBound(1, n, 64)) : QString("MIX %1").arg(qBound(0, n, 60000));
    return " THEN " + (to.isEmpty() ? "OFF" : to + " " + how);
}

/// What LANE ADD and LANE SET take of a setup, without its name: what is other than it `was`.
static QString lookWords(const QVariantMap &was, const QVariantMap &look) {
    const auto other = [&](const char *k) { return look.contains(k) && look.value(k) != was.value(k); };
    QString out;
    if (other("color") && !look.value("color").toString().isEmpty())
        out += " COLOR " + look.value("color").toString();
    if (other("icon") && !look.value("icon").toString().isEmpty())
        out += " ICON " + OvcpLine::quote(look.value("icon").toString());
    if (other("resume"))
        out += QString(" RESUME ") + (look.value("resume").toBool() ? "ON" : "OFF");
    // the length and the shape (#91) are one word's
    if (other("mix") || other("cut"))
        out += QString(" MIX %1 %2").arg(qBound(0, look.value("mix").toInt(), 60000)).arg(look.value("cut").toBool() ? "CUT" : "SMOOTH");
    const QVariantMap then = look.value("then").toMap(), had = was.value("then").toMap();
    if (look.contains("then") && (then.value("to") != had.value("to") || then.value("n") != had.value("n") || then.value("beat") != had.value("beat")))
        out += thenWords(then.value("to").toString(), then.value("n").toInt(), then.value("beat").toBool());
    if (const QStringList with = look.value("with").toStringList(); look.contains("with") && with != was.value("with").toStringList())
        out += " WITH " + (with.isEmpty() ? "OFF" : with.join(' '));
    return out;
}

void OvcpGameTypes::setLane(const QString &addr, const QVariantMap &was, const QVariantMap &look) {
    QString words = lookWords(was, look);
    if (const QString name = look.value("name").toString().trimmed(); !name.isEmpty() && name != was.value("name").toString())
        words = " NAME " + OvcpLine::quote(name) + words;
    if (!words.isEmpty())
        send("LANE SET " + addr + words, tr("Edit lane"));
}

void OvcpGameTypes::addLane(int ch, const QVariantMap &look) {
    const QList<Group> all = groups(m_game->channels());
    const QString addr = newLane(m_game->channels(), ch);
    if (addr.isEmpty()) {
        emit toast(tr("No buses set up: see default.toml on the server"));
        return;
    }
    // beside the music: a sound effect, one sound that every press has (#264)
    const bool sound = ch != all.first().ch;
    static const QVariantMap standard{{"color", ""}, {"icon", ""}, {"resume", false}, {"mix", 0}, {"cut", false}, {"with", QStringList()}};
    send("LANE ADD " + addr + " " + OvcpLine::quote(look.value("name").toString()) + (sound ? " LOOP ON" : "") + lookWords(standard, look), tr("Add lane"), [this, addr] {
        // last on the screen, whatever its layer; one that was there before may have been hidden
        QStringList order = laneOrder(), hidden = m_game->hiddenPads(), use = m_game->useOrder();
        use.removeAll(addr);
        order.removeAll(addr);
        hidden.removeAll(addr);
        m_game->setPadView(order << addr, hidden, use);
        emit added(addr);
    });
}

void OvcpGameTypes::removePad(const QString &addr) { send("LANE REMOVE " + addr, tr("Remove shortcut")); }

void OvcpGameTypes::setBuses(QList<int> shown) {
    std::sort(shown.begin(), shown.end());
    // all of them is what a game type that says nothing has
    if (shown.size() == groups(m_game->channels()).size())
        shown.clear();
    QJsonArray buses;
    for (const int ch : std::as_const(shown))
        buses << ch;
    if (buses.isEmpty())
        m_own.remove("buses");
    else
        m_own["buses"] = buses;
    m_game->setBuses(shown);
    keep();
    check();
}

void OvcpGameTypes::addBus(int ch) {
    QList<int> shown;
    for (const Group &g : groups(m_game->channels()))
        if (g.ch == ch || m_game->showsBus(g.ch))
            shown << g.ch;
    setBuses(shown);
}

void OvcpGameTypes::removeBus(int ch) {
    QList<int> shown;
    QString name;
    for (const Group &g : groups(m_game->channels())) {
        if (g.ch == ch)
            name = g.name;
        else if (m_game->showsBus(g.ch))
            shown << g.ch;
    }
    if (const qsizetype n = laneOrder(ch).size())
        emit toast(n == 1 ? tr("%1 has a lane: move or remove it first").arg(name) : tr("%1 has %2 lanes: move or remove them first").arg(name).arg(n));
    else if (shown.isEmpty())
        emit toast(tr("%1 is the only bus: it stays").arg(name));
    else
        setBuses(shown);
}

void OvcpGameTypes::rename(const QString &addr, const QString &name) {
    if (!name.trimmed().isEmpty())
        send(QString("LANE SET %1 NAME %2").arg(addr, OvcpLine::quote(name.trimmed())), tr("Name"));
}

void OvcpGameTypes::setFlag(const QString &addr, const QString &flag, bool on) {
    if (QStringList({"AUTO", "LOOP", "SHUFFLE", "HOLD", "RESUME"}).contains(flag))
        send(QString("LANE SET %1 %2 %3").arg(addr, flag, on ? "ON" : "OFF"), tr("Shortcut"));
}

void OvcpGameTypes::setThen(const QString &addr, const QString &to, int n, bool beat) {
    send(QString("LANE SET %1").arg(addr) + thenWords(to, n, beat), tr("Hand over"));
}

void OvcpGameTypes::setWith(const QString &addr, const QString &other, bool on) {
    QStringList with = m_game->lane(addr).value("with").toVariant().toStringList();
    with.removeAll(other);
    if (on)
        with << other;
    send(QString("LANE SET %1 WITH %2").arg(addr, with.isEmpty() ? "OFF" : with.join(' ')), tr("Shortcut"));
}
