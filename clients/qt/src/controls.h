#pragma once
// Setup › Controllers (#435): the controllers the user added, as many of a kind as there are, each with its own settings
// (Control) and what drives it (StreamDeck, Controller or Shuttle). Each physical one is in the list once, by its serial number.
// One that is switched off is not opened: it is neither read nor lit. The pages hear all of them here, whichever is used.

#include "control.h"
#include "devices.h"

#include <QJsonArray>
#include <QPointer>
#include <QTimer>
#include <QVariantList>
#include <functional>

class Controller;
class OvcpClient;
class OvcpGame;
class OvcpGameTypes;
class Pulse;
class QThread;
class Settings;
class Shuttle;
class StreamDeck;

class Controls : public QObject {
    Q_OBJECT
    /// Those added: [{id, kind, name, device, serial, on, there (plugged in, and can be used), error}].
    Q_PROPERTY(QVariantList list READ list NOTIFY changed)
    /// One is switched on and is not there.
    Q_PROPERTY(bool wrong READ wrong NOTIFY changed)
    /// A Stream Deck is there.
    Q_PROPERTY(bool deckThere READ deckThere NOTIFY changed)
    /// One waits for the control that is to do something.
    Q_PROPERTY(bool learning READ learning NOTIFY changed)
    /// Those plugged in that are not added yet: [{kind, name, serial, shown}]. Looked for while `looking`.
    Q_PROPERTY(QVariantList found READ found NOTIFY foundChanged)
    /// Why a kind cannot be used on this computer at all, in words; empty when each can.
    Q_PROPERTY(QString problem READ problem NOTIFY foundChanged)
    Q_PROPERTY(bool looking READ looking WRITE setLooking NOTIFY lookingChanged)
    /// The one whose settings are open, and what drives it; null for none.
    Q_PROPERTY(Control *chosen READ chosen NOTIFY chosenChanged)
    Q_PROPERTY(QObject *driver READ driver NOTIFY chosenChanged)
    /// Where the ring of a ShuttlePRO is, -7 to 7: 0 in the middle.
    Q_PROPERTY(int position READ position NOTIFY positionChanged)

public:
    /// How often it looks for what is plugged in, while that is wanted.
    static constexpr int LookMs = 2000;

    Controls(OvcpClient *ovcp, OvcpGame *game, Settings *settings, QObject *parent = nullptr);
    ~Controls() override;
    /// What every deck shows beside the lanes (StreamDeck::setPulse, setAlert). Before start().
    void setPulse(Pulse *pulse);
    void setAlert(std::function<QVariantMap()> now, std::function<void()> close) { m_alert = std::move(now), m_closeAlert = std::move(close); }
    /// What keeps the decks' keys with a game type. Before start().
    void setGameTypes(OvcpGameTypes *types);
    /// Uses those that are switched on; stop() lets them all go, at quit.
    void start();
    void stop();

    QVariantList list() const { return m_list; }
    bool wrong() const { return m_wrong; }
    bool deckThere() const { return m_deckThere; }
    bool learning() const { return m_learning; }
    QVariantList found() const { return m_found; }
    QString problem() const { return m_problem; }
    bool looking() const { return m_looking; }
    void setLooking(bool on);
    Control *chosen() const { return m_chosen; }
    QObject *driver() const;
    int position() const;

    /// Adds the one with this serial, switched on, and opens its settings. False when it is not plugged in, or added already.
    Q_INVOKABLE bool add(const QString &kind, const QString &serial);
    /// Off the list, with its settings.
    Q_INVOKABLE void remove(int id);
    Q_INVOKABLE void setOn(int id, bool on);
    /// Opens the settings of this one; 0 closes them.
    Q_INVOKABLE void choose(int id);
    /// No one waits for a control any more.
    Q_INVOKABLE void stopLearning();
    /// Shuttle::hear, of the one that was moved last.
    Q_INVOKABLE void hear(const QString &clip, double sec, const QString &lane = {});

    /// The Stream Decks, in the list's order.
    QList<Control *> decks() const;
    /// What drives the n-th of its kind, from 0; null when there are not so many. For the automation port and the tests.
    QObject *driverOf(const QString &kind, int n = 0) const;
    Control *control(const QString &kind, int n = 0) const;

signals:
    void changed();
    void foundChanged();
    void lookingChanged();
    void chosenChanged();
    void positionChanged();
    /// A deck was added or removed, or its size or keys changed.
    void decksChanged();
    void deckAdded(Control *deck);
    void toast(const QString &text);
    // Controller's
    void browsed(int songs);
    void loadPressed(const QString &lane);
    // Shuttle's
    void jogged(int steps);
    void rested();
    void rolled(double sec);
    void pressed(const QString &fn);

private:
    struct One {
        Control *control = nullptr;
        StreamDeck *deck = nullptr;
        Controller *midi = nullptr;
        Shuttle *shuttle = nullptr;
        QObject *driver() const;
        bool there() const;
        void setEnabled(bool on) const;
    };
    One make(const QJsonObject &kept);
    void use(const One &o) const;
    void keep();
    void tell();
    /// Looks for what is plugged in, on a thread of its own: some systems take their time.
    void look();
    void seen(const QList<Plugged> &all, const QString &problem);
    /// The kinds to look for: all while `looking`, else those of a controller that is not known yet which one it is.
    QStringList wanted() const;

    OvcpClient *m_ovcp;
    OvcpGame *m_game;
    Settings *m_settings;
    QPointer<Pulse> m_pulse;
    std::function<QVariantMap()> m_alert;
    std::function<void()> m_closeAlert;
    QList<One> m_all;
    /// Kept, of a kind this version does not know.
    QJsonArray m_others;
    QPointer<Control> m_chosen;
    QPointer<Shuttle> m_hand;
    QVariantList m_list, m_found;
    QList<Plugged> m_plugged;
    QString m_problem;
    QTimer m_timer;
    QThread *m_finder = nullptr;
    bool m_started = false, m_looking = false, m_wrong = false, m_deckThere = false, m_learning = false;
};
