#include "streamdeck.h"

#include "deckdevice.h"
#include "deckgreet.h"
#include "deckrender.h"
#include "ovcpclient.h"
#include "ovcpgame.h"
#include "pulse.h"
#include "ovcprules.h"
#include "control.h"

StreamDeck::StreamDeck(OvcpClient *ovcp, OvcpGame *game, Control *settings, QObject *parent)
    : QObject(parent), m_ovcp(ovcp), m_game(game), m_settings(settings), m_factory([this] { return DeckDevice::make(m_settings->serial()); }) {
    m_ticker.setInterval(TickMs);
    m_flash.start();
    connect(&m_ticker, &QTimer::timeout, this, &StreamDeck::tick);
    m_greetTimer.setInterval(GreetMs);
    m_greetTimer.setTimerType(Qt::PreciseTimer);
    connect(&m_greetTimer, &QTimer::timeout, this, &StreamDeck::greetOn);
    connect(m_ovcp, &OvcpClient::connectedChanged, this, [this] {
        // what was not answered before the connection went is sent again on the next one
        ++m_release;
        m_unanswered = 0;
        emit changed();
        draw();
    });
    connect(m_game, &OvcpGame::changed, this, [this] {
        bringBack();
        emit changed();
        draw();
    });
    connect(m_settings, &Control::skinChanged, this, &StreamDeck::draw);
    connect(m_settings, &Control::announceChanged, this, &StreamDeck::draw);
    connect(m_settings, &Control::keysChanged, this, [this] {
        // the key held may not be Announce any more
        announceUp();
        m_failed.clear();
        emit gridChanged();
        draw();
    });
    connect(m_settings, &Control::meterChanged, this, &StreamDeck::gridChanged);
    connect(m_settings, &Control::meterChanged, this, &StreamDeck::followLevel);
    connect(m_ovcp, &OvcpClient::loudness, this, [this](int channel, double, double peak) { hear(channel, peak); });
    connect(this, &StreamDeck::gridChanged, this, &StreamDeck::meterRowsChanged);
    connect(m_settings, &Control::brightnessChanged, this, [this] {
        if (m_device)
            m_device->setBrightness(m_settings->brightness());
    });
}

StreamDeck::~StreamDeck() { stop(); }

void StreamDeck::setPulse(Pulse *pulse) {
    m_pulse = pulse;
    connect(pulse, &Pulse::moved, this, &StreamDeck::draw);
}

// ---- the level meter (#406) ----

void StreamDeck::followLevel() {
    if (m_device && m_settings->meter() > 0)
        m_ovcp->listen();
    draw();
}

void StreamDeck::hear(int channel, double peak) {
    if (!m_device || m_settings->meter() <= 0 || channel != m_game->music())
        return;
    m_peak = std::isnan(peak) ? Deck::MeterLow : std::max(Deck::MeterLow, peak);
    m_heard.start();
    draw();
}

void StreamDeck::settle() {
    const double s = m_settled.isValid() ? m_settled.restart() / 1000.0 : (m_settled.start(), 0.0);
    if (!m_heard.isValid() || m_heard.elapsed() > QuietMs || !ovcpConnected())
        m_peak = Deck::MeterLow;
    m_level = std::max({Deck::MeterLow, m_peak, m_level - MeterFall * s});
    if (m_level >= m_top) {
        m_top = m_level;
        m_topAt.start();
    } else if (!m_topAt.isValid() || m_topAt.elapsed() > PeakHoldMs) {
        m_top = std::max(m_level, m_top - MeterFall / 4 * s);
    }
}

QVariantList StreamDeck::meterRows() const {
    QVariantList out;
    if (Deck::model(model()).px)
        for (int r = 1; r <= std::min(rows(), Deck::model(model()).rows); ++r)
            out << QVariantMap{{"row", r}, {"free", m_free.contains(r)}};
    return out;
}

void StreamDeck::setEnabled(bool on) {
    if (on == enabled())
        return;
    if (!on) {
        stop();
        emit changed();
        emit gridChanged();
        return;
    }
    m_device = m_factory();
    m_device->setParent(this);
    connect(m_device, &DeckDevice::connectedChanged, this, [this](bool on) {
        // another model may have come: every key is drawn again
        m_shown.clear();
        if (on) {
            greet();
        } else {
            m_greetTimer.stop();
            m_gone.start();
        }
        // a deck unplugged never says its key went up
        announceUp();
        if (std::exchange(m_listening, false)) // the key is not there to be let go
            m_game->holdListening(false);
        emit changed();
        emit gridChanged();
    });
    connect(m_device, &DeckDevice::key, this, &StreamDeck::key);
    m_device->setBrightness(m_settings->brightness());
    m_shown.clear();
    m_gone.invalidate();
    if (deckConnected())
        greet();
    followLevel();
    m_ticker.start();
    emit changed();
    emit gridChanged();
}

void StreamDeck::stop() {
    m_ticker.stop();
    m_greetTimer.stop();
    m_dark = false;
    if (!m_device)
        return;
    announceUp();
    if (std::exchange(m_listening, false)) // the key is not there to be let go
        m_game->holdListening(false);
    m_ovcp->flush();
    // the keys go blank first, so the deck does not show a stale state
    const QImage blank = Deck::image(Deck::Face{}, m_settings->skin());
    for (int k = 0; k < Deck::Keys; ++k)
        m_device->setImage(k, blank);
    m_device->close();
    delete m_device.data();
    m_shown.clear();
}

bool StreamDeck::ovcpConnected() const { return m_ovcp->connected() && m_game->up(); }

bool StreamDeck::deckConnected() const { return m_device && m_device->connected(); }

QString StreamDeck::error() const {
    if (auto *hid = qobject_cast<HidDeck *>(m_device.data()); hid && !hid->connected())
        return hid->problem();
    return {};
}

Deck::State StreamDeck::state() const {
    Deck::State st = Deck::State::from(m_game->channels());
    for (Deck::Lane &l : st.lanes)
        l.leaving = !m_game->leaving(l.addr()).isEmpty();
    for (const OvcpClient::Track &t : m_ovcp->tracks())
        st.titles.insert(t.clip, t.title);
    QStringList shown;
    // those that play or run something, as F1 to F8 have them: Announce, the transitions and the stops are functions of the deck's own
    for (const Shortcuts::Shortcut &s : m_game->padShortcuts()) {
        shown << s.id;
        if (s.id != s.lane() || s.actions.size() > 1 || !s.name.isEmpty() || !s.icon.isEmpty() || !s.color.isEmpty())
            st.own[s.id] = {s.lane(), s.name.isEmpty() && s.lane().isEmpty() ? m_game->automationName(s.actions.value(0).arg) : s.name,
                            s.icon.isEmpty() && s.lane().isEmpty() ? Shortcuts::iconOf({"run", {}}) : s.icon, s.color, s.actions.size() > 1};
    }
    st.shown = shown;
    st.position = [game = QPointer<OvcpGame>(m_game)](const QString &addr) { return game ? game->position(addr) : 0; };
    st.mixLeft = [game = QPointer<OvcpGame>(m_game)](const QString &addr) { return game ? game->left(addr) : std::nullopt; };
    return st;
}

Deck::View StreamDeck::view(const Deck::State &st) const {
    Deck::View v{&st, ovcpConnected(), m_game->duck(), m_settings->announce() == "hold" || m_game->talkReady(), grid()};
    const QVariantMap ears = m_game->headphones();
    v.ears = !ears.isEmpty();
    v.talks = m_game->talkReady();
    v.listening = m_game->listening();
    v.heard = ears.value("from").toString();
    v.hearing = !ears.value("clip").toString().isEmpty();
    const QVariantMap alert = m_alert ? m_alert() : QVariantMap();
    v.alert = alert.value("text").toString();
    v.alertTime = alert.value("time").toString();
    v.transition = QJsonObject::fromVariantMap(m_game->transition());
    // calm: half a second bright, half a second not
    v.flash = m_flash.isValid() && m_flash.elapsed() % 1000 < 500;
    return v;
}

QString StreamDeck::model() const { return m_device && m_device->connected() ? m_device->model() : QString(); }

QVariantMap StreamDeck::plugged() const {
    if (!deckConnected())
        return {};
    const Deck::Model &m = Deck::model(model());
    return {{"name", m.name}, {"cols", m.cols}, {"rows", m.rows}};
}

bool StreamDeck::sized() const { return !m_settings->size().isEmpty(); }

QSize StreamDeck::size() const {
    if (sized())
        return m_settings->size();
    // not plugged in: as large as it was when it was added
    const Deck::Model &m = Deck::model(deckConnected() ? model() : m_settings->model());
    return {m.cols, m.rows};
}

QVariantList StreamDeck::keys() const {
    QVariantList out;
    for (const Deck::Binding &b : grid())
        out << QVariantMap{{"fn", b.fn}, {"name", b.name}, {"icon", b.icon}, {"commands", b.commands}};
    return out;
}

QString StreamDeck::laneOn(int key) const { 
    const Deck::State st = state();
    const Deck::Lane *l = st.laneOf(Deck::pads(st, grid()).value(key));
    return l ? l->addr() : QString();
}

QVariantList StreamDeck::functions() const {
    QVariantList out;
    for (const QString &f : Deck::Fns)
        out << QVariantMap{{"fn", f}, {"name", Deck::fnName(f)}};
    return out;
}

Deck::Bindings StreamDeck::grid() const {
    const QSize s = size();
    const QJsonObject kept = m_settings->keys();
    if (kept.isEmpty()) {
        for (const Deck::Model &m : Deck::models())
            if (QSize(m.cols, m.rows) == s)
                if (const Deck::Bindings b = Deck::fromBefore(m.id, m_settings->layoutBefore(m.id)); !b.isEmpty())
                    return b;
        Deck::Bindings b = Deck::standard(s.width(), s.height());
        // a level meter was on a row that is free: the transitions leave it there (#419)
        if (const int row = m_settings->meter(); row > 2 && row <= s.height())
            for (int i = (row - 1) * s.width(); i < row * s.width(); ++i)
                if (b[i].fn.startsWith("arm-"))
                    b[i] = "pad";
        return b;
    }
    Deck::Bindings out;
    for (int r = 0; r < s.height(); ++r)
        for (int c = 0; c < s.width(); ++c)
            out << Deck::Binding::from(kept.value(QString("%1,%2").arg(c).arg(r)).toObject());
    return out;
}

void StreamDeck::keep(const Deck::Bindings &grid) {
    QJsonObject kept = m_settings->keys();
    const int w = cols();
    for (int i = 0; i < grid.size(); ++i)
        kept[QString("%1,%2").arg(i % w).arg(i / w)] = grid[i].json();
    m_settings->setKeys(kept);
}

void StreamDeck::setSize(int cols, int rows) { m_settings->setSize(cols > 0 && rows > 0 ? QSize(cols, rows) : QSize()); }

void StreamDeck::setKey(int key, const QString &fn) {
    Deck::Bindings g = grid();
    if (key < 0 || key >= g.size() || !Deck::Fns.contains(fn))
        return;
    g[key].fn = fn;
    keep(g);
}

void StreamDeck::setCommands(int key, const QString &name, const QString &icon, const QString &commands) {
    Deck::Bindings g = grid();
    if (key < 0 || key >= g.size() || g[key].fn != "commands")
        return;
    g[key].name = name.trimmed();
    g[key].icon = Deck::icon(icon).value_or("");
    g[key].commands = commands;
    keep(g);
}

void StreamDeck::swapKeys(int a, int b) {
    Deck::Bindings g = grid();
    if (a < 0 || b < 0 || a >= g.size() || b >= g.size() || a == b)
        return;
    g.swapItemsAt(a, b);
    keep(g);
}

void StreamDeck::resetLayout() { m_settings->clearKeys(); }

int StreamDeck::onGrid(int key) const {
    const int w = Deck::model(model()).cols, c = key % w, r = key / w;
    return key >= 0 && c < cols() && r < rows() ? r * cols() + c : -1;
}

QJsonArray StreamDeck::facesJson() const {
    QJsonArray a;
    for (const Deck::Face &f : m_shown)
        a << f.json();
    return a;
}

bool StreamDeck::greets() const { return m_settings->greet() && (!m_gone.isValid() || m_gone.elapsed() >= m_awayMs); }

void StreamDeck::greet() {
    m_dark = false;
    // the Pedal has no pictures; and a deck may say twice that it is there
    if (greeting() || !greets() || !Deck::model(model()).px)
        return;
    ++m_greeted;
    m_greetShown.clear();
    m_greetSince.start();
    m_greetTimer.start();
    draw(); // what the keys end with
    greetOn();
}

void StreamDeck::greetOn() {
    const double t = m_greetSince.elapsed() / 1000.0;
    if (t >= Deck::GreetSeconds || !m_settings->greet()) {
        greetEnd();
        return;
    }
    QList<QImage> keys;
    for (const Deck::Face &f : m_shown)
        keys << Deck::image(f, m_shownSkin);
    const QList<QImage> now = Deck::greeting(Deck::model(model()), t, m_shownSkin, keys);
    for (int k = 0; k < now.size(); ++k)
        if (now[k] != m_greetShown.value(k))
            m_device->setImage(k, now[k]);
    m_greetShown = now;
}

void StreamDeck::greetEnd() {
    if (!greeting())
        return;
    m_greetTimer.stop();
    m_greetShown.clear();
    m_shown.clear();
    draw();
}

void StreamDeck::draw() {
    if (!m_device)
        return;
    // the deck shows what it was given last as soon as it is there: nothing, when it is greeted then. It stays so until greet(),
    // as the deck is there a moment before it says so
    if (!m_dark && !deckConnected() && greets()) {
        m_dark = true;
        for (int k = 0; k < Deck::Keys; ++k)
            m_device->setImage(k, Deck::image(Deck::Face{}, m_settings->skin()));
    } else if (m_dark && !m_settings->greet()) {
        m_dark = false;
        m_shown.clear();
    }
    const Deck::State st = state();
    QList<Deck::Face> grid = Deck::faces(view(st));
    if (const QList<int> free = Deck::freeRows(grid, cols()); free != m_free) {
        m_free = free;
        emit meterRowsChanged();
    }
    if (m_pulse && m_pulse->moving()) {
        const QStringList pads = Deck::pads(st, this->grid());
        for (int i = 0; i < grid.size(); ++i)
            if (const Deck::Lane *l = st.laneOf(pads.value(i))) {
                const double burst = m_pulse->burst(l->addr());
                grid[i].beat = qRound(4 * m_pulse->at(l->addr()));
                grid[i].burst = burst < 0 ? 0 : qBound(1, qRound(burst * 10), 10);
            }
    }
    // a row with keys in use keeps them: the meter waits until it is free
    if (const int row = m_settings->meter(); m_free.contains(row)) {
        settle();
        const int wide = std::min(cols(), Deck::model(model()).cols);
        for (int c = 0; c < wide; ++c)
            grid[(row - 1) * cols() + c] = Deck::meterFace(c, wide, m_level, m_top);
    }
    m_failed.removeIf([](const auto &f) { return f.value().since.elapsed() >= ErrorMs; });
    for (const auto &[key, failed] : m_failed.asKeyValueRange())
        if (key < grid.size()) {
            grid[key].lit = true;
            grid[key].color = "danger";
            grid[key].sub = failed.said;
        }
    QList<Deck::Face> keys;
    for (int k = 0; k < Deck::model(model()).keys(); ++k)
        keys << grid.value(onGrid(k));
    const QString skin = m_settings->skin();
    const bool all = skin != m_shownSkin || m_shown.size() != keys.size();
    for (int k = 0; k < keys.size(); ++k)
        if (!greeting() && !m_dark && (all || keys[k] != m_shown[k]))
            m_device->setImage(k, Deck::image(keys[k], skin));
    m_shown = keys;
    m_shownSkin = skin;
}

void StreamDeck::tick() {
    if (const QString e = error(); e != m_lastError) {
        m_lastError = e;
        emit changed();
    }
    draw();
}

void StreamDeck::key(int key, bool down) {
    if (down)
        greetEnd(); // it never delays a key
    const int at = onGrid(key);
    if (!m_device || at < 0)
        return;
    const Deck::State st = state();
    const Deck::View v = view(st);
    // the release goes by how the press was taken, whatever the setting says by then
    if (v.fn(at) == "announce" && (m_announcing || m_settings->announce() == "hold" || m_game->talkReady()))
        down ? announceDown() : announceUp();
    else if (v.fn(at) == "headphones") {
        // held: the shortcuts are listened to; pressed alone: silence again
        if (!down && m_listening && !m_listened && v.hearing)
            m_game->stopHearing();
        m_listening = m_game->holdListening(down);
        m_listened = false;
    } else if (const QString pad = m_game->listening() ? Deck::pads(st, v.layout()).value(at) : QString(); !pad.isEmpty()) {
        if (const Deck::Lane *l = down ? st.laneOf(pad) : nullptr) {
            m_listened = true;
            m_game->hearPad(l->addr());
        }
    } else if (v.fn(at) == "alert") {
        if (down && m_closeAlert)
            m_closeAlert();
    } else if (const QString pad = Deck::pads(st, v.layout()).value(at); st.own.contains(pad)) {
        // with all it does, as on the screen: one that announces acts when it is let go of, as it can be held
        if (m_game->announces(pad)) {
            m_game->hold(pad, down);
            if (!down)
                m_game->press(pad);
        } else if (down) {
            m_game->press(pad);
        }
    } else if (down) {
        const QStringList does = Deck::action(v, at);
        // a goal shortcut may ask who scored first (#402), on the screen
        const QString play = does.size() == 1 && does[0].startsWith("PLAY ") && does[0].count(' ') == 1 ? does[0].mid(5) : QString();
        if (v.fn(at) == "commands" || play.isEmpty() || !m_game->askScorer(play)) {
            m_game->dropAsking();
            send(does, v.fn(at) == "commands" ? at : -1);
        }
    }
    draw();
}

void StreamDeck::announceDown() {
    if (!ovcpConnected())
        return;
    m_announcing = true;
    // with a microphone the server lowers the music for as long as it is talked into (#158)
    m_talks = m_game->talk(true);
    if (m_talks)
        return;
    m_game->setAnnounceHeld(true);
    m_bringBack = false;
    send(OvcpRules::duckCommands(m_game->channels(), qBound(0, m_game->duck(), 100), true));
}

void StreamDeck::announceUp() {
    if (!m_announcing)
        return;
    m_announcing = false;
    if (std::exchange(m_talks, false)) {
        m_game->talk(false);
        return;
    }
    m_game->setAnnounceHeld(false);
    m_bringBack = true;
    ++m_release;
    m_unanswered = 0;
    bringBack();
}

void StreamDeck::bringBack() {
    if (!m_bringBack || m_unanswered > 0 || !ovcpConnected())
        return;
    const QStringList commands = OvcpRules::duckCommands(m_game->channels(), 100, false);
    m_unanswered = int(commands.size());
    for (const QString &c : commands)
        m_ovcp->request(c, [this, self = QPointer<StreamDeck>(this), release = m_release](const OvcpMessage &) {
            if (self && release == m_release && --m_unanswered == 0)
                m_bringBack = false;
        });
}

void StreamDeck::send(const QStringList &commands, int key) {
    if (key >= 0)
        m_failed.remove(key);
    const int press = key >= 0 ? ++m_presses[key] : 0;
    for (const QString &c : commands)
        m_ovcp->request(c, [self = QPointer<StreamDeck>(this), c, key, press](const OvcpMessage &m) {
            if (m.ok())
                return;
            // the server said no: a key of one's own says so for a moment, with the first error; the others show the
            // state as it is
            qWarning("Stream Deck: %s: %s", qPrintable(c), qPrintable(m.head));
            if (self && key >= 0 && self->m_presses.value(key) == press && !self->m_failed.contains(key)) {
                Failed &f = self->m_failed[key];
                f.said = tr("Error %1").arg(m.code);
                f.since.start();
                self->draw();
            }
        });
}
