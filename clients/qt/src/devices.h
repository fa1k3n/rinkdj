#pragma once
// The controllers plugged into this computer (#435): Stream Decks, MIDI controllers and ShuttlePROs, each known by its serial
// number, so that every one is told from the others of its kind. Two alike that have no serial number of their own are "#1" and "#2".

#include <QList>
#include <QObject>
#include <QString>
#include <QStringList>

struct Plugged {
    /// "deck", "midi" or "shuttle".
    QString kind;
    /// What it is known by: the USB serial number; for a MIDI one its name as well ("DDJ-400/ABC123").
    QString serial;
    /// What it is called ("Stream Deck Mini", "DDJ-400"), and a deck's model (Deck::models).
    QString name, model;
    bool operator==(const Plugged &) const = default;
};

namespace Devices {
inline const QStringList Kinds{"deck", "midi", "shuttle"};
/// The serial number to show: "" when it has none of its own.
QString shown(const QString &serial);

/// One as the system lists it: where it is, and its own serial number, "" for none.
struct Unit {
    QString place, serial;
    int at = 0; // the caller's own index
};
/// Gives each unit a serial of its own: one that has none, or the same as another, gets a number. A unit held (hold) keeps what
/// it was given while the others come and go.
QList<Unit> numbered(const QString &kind, QList<Unit> units);
void hold(const QString &kind, const QString &place, const QString &serial);
void release(const QString &kind, const QString &place);
} // namespace Devices

/// Controllers in memory, for the tests and the automation port: a kind is, with OVDJ_DECK_DEVICE, OVDJ_MIDI_DEVICE or
/// OVDJ_SHUTTLE_DEVICE set to "fake". One of each is plugged in from the start. On the app's own thread only.
class FakeBus : public QObject {
    Q_OBJECT
public:
    static FakeBus &bus();
    static bool fakes(const QString &kind);
    const QList<Plugged> &all() const { return m_all; }
    /// The one with this serial; its kind is empty when it is not plugged in.
    Plugged at(const QString &kind, const QString &serial) const;
    /// Plugs one in, in place of the one with the same serial.
    void plug(const Plugged &p);
    void pull(const QString &kind, const QString &serial);

signals:
    void changed();

private:
    FakeBus();
    QList<Plugged> m_all;
};
