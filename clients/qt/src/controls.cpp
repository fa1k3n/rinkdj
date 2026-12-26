#include "controls.h"

#include "controller.h"
#include "deckdevice.h"
#include "mididevice.h"
#include "ovcpclient.h"
#include "ovcpgame.h"
#include "ovcpgametypes.h"
#include "pulse.h"
#include "settings.h"
#include "shuttle.h"
#include "shuttledevice.h"
#include "streamdeck.h"

#include <QJsonArray>
#include <QThread>
#include <algorithm>
#include <memory>
#include <utility>

namespace {
/// All of a kind that are plugged in now, also those in use here. `problem`: why none of it can be used on this computer, in words.
/// On any thread, but for kinds that are in memory (FakeBus).
QList<Plugged> pluggedIn(const QString &kind, QString *problem = nullptr) {
    QString none;
    QString &why = problem ? *problem : none;
    if (FakeBus::fakes(kind)) {
        QList<Plugged> all;
        for (const Plugged &p : FakeBus::bus().all())
            if (p.kind == kind)
                all << p;
        return all;
    }
    return kind == "deck" ? HidDeck::found(why) : kind == "midi" ? SystemMidi::found(why) : kind == "shuttle" ? HidShuttle::found(why) : QList<Plugged>();
}
} // namespace

QObject *Controls::One::driver() const { return deck ? static_cast<QObject *>(deck) : midi ? static_cast<QObject *>(midi) : shuttle; }

bool Controls::One::there() const { return deck ? deck->deckConnected() : midi ? midi->plugged() : shuttle->plugged(); }

void Controls::One::setEnabled(bool on) const {
    if (deck)
        deck->setEnabled(on);
    else if (midi)
        midi->setEnabled(on);
    else
        shuttle->setEnabled(on);
}

Controls::Controls(OvcpClient *ovcp, OvcpGame *game, Settings *settings, QObject *parent)
    : QObject(parent), m_ovcp(ovcp), m_game(game), m_settings(settings) {
    m_timer.setInterval(LookMs);
    connect(&m_timer, &QTimer::timeout, this, &Controls::look);
    for (const QString &kind : Devices::Kinds)
        if (FakeBus::fakes(kind)) {
            connect(&FakeBus::bus(), &FakeBus::changed, this, [this] {
                if (m_started && !wanted().isEmpty())
                    look();
            });
            break;
        }
}

void Controls::setPulse(Pulse *pulse) { m_pulse = pulse; }

Controls::~Controls() {
    stop();
    if (m_finder) {
        m_finder->wait();
        delete m_finder;
    }
}

void Controls::setGameTypes(OvcpGameTypes *types) {
    types->setDecks([this] {
        const QList<Control *> all = decks();
        return QList<OvcpGameTypes::DeckKeys *>(all.begin(), all.end());
    });
    connect(this, &Controls::decksChanged, types, &OvcpGameTypes::decksChanged);
    connect(this, &Controls::deckAdded, types, &OvcpGameTypes::deckAdded);
}

void Controls::start() {
    if (std::exchange(m_started, true))
        return;
    for (const QJsonValue &v : m_settings->controllers()) {
        const QJsonObject o = v.toObject();
        const QString kind = o["kind"].toString(), serial = o["serial"].toString();
        if (!Devices::Kinds.contains(kind)) {
            m_others << v;
            continue;
        }
        const auto same = [&](const One &a) { return a.control->id() == o["id"].toInt() || (a.control->kind() == kind && a.control->serial() == serial); };
        if (o["id"].toInt() <= 0 || std::any_of(m_all.cbegin(), m_all.cend(), same))
            continue;
        m_all << make(o);
        use(m_all.last());
    }
    tell();
    emit decksChanged();
    if (!wanted().isEmpty()) {
        look();
        m_timer.start();
    }
}

void Controls::stop() {
    m_timer.stop();
    for (const One &o : std::as_const(m_all))
        o.setEnabled(false);
}

Controls::One Controls::make(const QJsonObject &kept) {
    One o;
    o.control = new Control(kept, this);
    connect(o.control, &Control::edited, this, [this] {
        keep();
        tell();
    });
    connect(o.control, &Control::onChanged, this, [this, c = o.control] {
        for (const One &a : std::as_const(m_all))
            if (a.control == c)
                use(a);
        tell();
    });
    if (o.control->kind() == "deck") {
        o.deck = new StreamDeck(m_ovcp, m_game, o.control, o.control);
        if (m_pulse)
            o.deck->setPulse(m_pulse);
        o.deck->setAlert(m_alert, m_closeAlert);
        connect(o.deck, &StreamDeck::changed, this, &Controls::tell);
        connect(o.control, &Control::keysChanged, this, &Controls::decksChanged);
    } else if (o.control->kind() == "midi") {
        o.midi = new Controller(m_ovcp, m_game, o.control, o.control);
        connect(o.midi, &Controller::changed, this, &Controls::tell);
        connect(o.midi, &Controller::toast, this, &Controls::toast);
        connect(o.midi, &Controller::browsed, this, &Controls::browsed);
        connect(o.midi, &Controller::loadPressed, this, &Controls::loadPressed);
    } else {
        Shuttle *s = o.shuttle = new Shuttle(m_game, o.control, o.control);
        connect(s, &Shuttle::changed, this, &Controls::tell);
        connect(s, &Shuttle::toast, this, &Controls::toast);
        // the song is heard by the one that moves it
        connect(s, &Shuttle::jogged, this, [this, s](int steps) {
            m_hand = s;
            emit jogged(steps);
        });
        connect(s, &Shuttle::rolled, this, [this, s](double sec) {
            m_hand = s;
            emit rolled(sec);
        });
        connect(s, &Shuttle::rested, this, &Controls::rested);
        connect(s, &Shuttle::pressed, this, &Controls::pressed);
        connect(s, &Shuttle::positionChanged, this, &Controls::positionChanged);
    }
    return o;
}

/// Opened when it is on and known which one it is.
void Controls::use(const One &o) const { o.setEnabled(o.control->on() && !o.control->serial().isEmpty()); }

void Controls::keep() {
    QJsonArray all;
    for (const One &o : std::as_const(m_all))
        all << o.control->json();
    for (const QJsonValue &v : std::as_const(m_others))
        all << v;
    m_settings->setControllers(all);
}

/// The drivers say often that something changed; the pages hear only what does here.
void Controls::tell() {
    QVariantList list;
    bool wrong = false, deckThere = false, learning = false;
    for (const One &o : std::as_const(m_all)) {
        const Control *c = o.control;
        const bool there = o.there();
        list << QVariantMap{{"id", c->id()}, {"kind", c->kind()}, {"name", c->name()}, {"device", c->device()}, {"serial", c->shownSerial()}, {"on", c->on()}, {"there", there},
                            {"error", o.deck ? o.deck->error() : o.midi ? o.midi->error() : o.shuttle->error()}};
        wrong |= c->on() && !there;
        deckThere |= o.deck && there;
        learning |= (o.midi && !o.midi->learning().isEmpty()) || (o.shuttle && !o.shuttle->learning().isEmpty());
    }
    if (list == m_list && wrong == m_wrong && deckThere == m_deckThere && learning == m_learning)
        return;
    m_list = list;
    m_wrong = wrong;
    m_deckThere = deckThere;
    m_learning = learning;
    emit changed();
}

// ---------- what is plugged in ----------

QStringList Controls::wanted() const {
    if (m_looking)
        return Devices::Kinds;
    QStringList kinds;
    for (const One &o : m_all)
        if (o.control->serial().isEmpty())
            kinds << o.control->kind();
    return kinds;
}

void Controls::setLooking(bool on) {
    if (on == m_looking)
        return;
    m_looking = on;
    emit lookingChanged();
    if (wanted().isEmpty())
        return m_timer.stop();
    if (m_started) {
        look();
        m_timer.start();
    }
}

void Controls::look() {
    if (m_finder)
        return; // still at it
    QList<Plugged> here;
    QStringList real;
    for (const QString &kind : wanted())
        FakeBus::fakes(kind) ? void(here << pluggedIn(kind)) : void(real << kind);
    if (real.isEmpty())
        return seen(here, {});
    struct Seen {
        QList<Plugged> all;
        QStringList problems;
    };
    auto is = std::make_shared<Seen>(Seen{here, {}});
    m_finder = QThread::create([real, is] {
        for (const QString &kind : real) {
            QString problem;
            is->all << pluggedIn(kind, &problem);
            if (!problem.isEmpty())
                is->problems << problem;
        }
    });
    m_finder->setObjectName("controllers");
    connect(m_finder, &QThread::finished, this, [this, is] {
        m_finder->wait();
        delete std::exchange(m_finder, nullptr);
        seen(is->all, is->problems.join("\n"));
    });
    m_finder->start();
}

void Controls::seen(const QList<Plugged> &all, const QString &problem) {
    const auto added = [this](const Plugged &p) {
        return std::any_of(m_all.cbegin(), m_all.cend(), [&](const One &o) { return o.control->kind() == p.kind && o.control->serial() == p.serial; });
    };
    // one that was set before there was a list: it is the first of its kind
    for (const One &o : std::as_const(m_all)) {
        if (!o.control->serial().isEmpty())
            continue;
        const auto is = std::find_if(all.cbegin(), all.cend(), [&](const Plugged &p) { return p.kind == o.control->kind() && !added(p); });
        if (is != all.cend()) {
            o.control->bind(*is);
            use(o);
        }
    }
    m_plugged = all;
    QVariantList found;
    for (const Plugged &p : all)
        if (!added(p))
            found << QVariantMap{{"kind", p.kind}, {"name", p.name}, {"serial", p.serial}, {"shown", Devices::shown(p.serial)}};
    if (wanted().isEmpty())
        m_timer.stop();
    if (found == m_found && problem == m_problem)
        return;
    m_found = found;
    m_problem = problem;
    emit foundChanged();
}

// ---------- the list ----------

bool Controls::add(const QString &kind, const QString &serial) {
    const auto p = std::find_if(m_plugged.cbegin(), m_plugged.cend(), [&](const Plugged &p) { return p.kind == kind && p.serial == serial; });
    if (p == m_plugged.cend() || serial.isEmpty())
        return false;
    int id = 1;
    for (const One &o : std::as_const(m_all)) {
        if (o.control->kind() == kind && o.control->serial() == serial)
            return false;
        id = std::max(id, o.control->id() + 1);
    }
    for (const QJsonValue &v : std::as_const(m_others))
        id = std::max(id, v.toObject()["id"].toInt() + 1);
    m_all << make(Control::added(id, *p));
    const One o = m_all.last();
    keep();
    use(o);
    seen(m_plugged, m_problem);
    tell();
    choose(id);
    if (o.deck) {
        emit deckAdded(o.control);
        emit decksChanged();
    }
    return true;
}

void Controls::remove(int id) {
    const auto is = std::find_if(m_all.begin(), m_all.end(), [&](const One &o) { return o.control->id() == id; });
    if (is == m_all.end())
        return;
    const One o = *is;
    if (m_chosen == o.control)
        choose(0);
    o.setEnabled(false);
    m_all.erase(is);
    // what the pages still have of it goes first
    disconnect(o.control, nullptr, this, nullptr);
    disconnect(o.driver(), nullptr, this, nullptr);
    o.control->deleteLater();
    if (o.shuttle)
        emit positionChanged();
    keep();
    seen(m_plugged, m_problem);
    tell();
    if (o.deck)
        emit decksChanged();
}

void Controls::setOn(int id, bool on) {
    for (const One &o : std::as_const(m_all))
        if (o.control->id() == id)
            return o.control->setOn(on);
}

void Controls::choose(int id) {
    Control *to = nullptr;
    for (const One &o : std::as_const(m_all))
        if (o.control->id() == id)
            to = o.control;
    if (to == m_chosen)
        return;
    stopLearning();
    m_chosen = to;
    emit chosenChanged();
}

QObject *Controls::driver() const {
    for (const One &o : m_all)
        if (m_chosen && o.control == m_chosen)
            return o.driver();
    return nullptr;
}

void Controls::stopLearning() {
    for (const One &o : std::as_const(m_all)) {
        if (o.midi && !o.midi->learning().isEmpty())
            o.midi->learn("");
        if (o.shuttle && !o.shuttle->learning().isEmpty())
            o.shuttle->learn("");
    }
}

int Controls::position() const {
    for (const One &o : m_all)
        if (o.shuttle && o.shuttle->position())
            return o.shuttle->position();
    return 0;
}

void Controls::hear(const QString &clip, double sec, const QString &lane) {
    if (m_hand)
        m_hand->hear(clip, sec, lane);
}

QList<Control *> Controls::decks() const {
    QList<Control *> all;
    for (const One &o : m_all)
        if (o.deck)
            all << o.control;
    return all;
}

Control *Controls::control(const QString &kind, int n) const {
    for (const One &o : m_all)
        if (o.control->kind() == kind && n-- == 0)
            return o.control;
    return nullptr;
}

QObject *Controls::driverOf(const QString &kind, int n) const {
    const Control *c = control(kind, n);
    for (const One &o : m_all)
        if (c && o.control == c)
            return o.driver();
    return nullptr;
}
