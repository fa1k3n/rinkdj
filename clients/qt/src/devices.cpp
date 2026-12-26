#include "devices.h"

#include "deckmodels.h"

#include <QHash>
#include <QMutex>
#include <QSet>
#include <algorithm>

namespace Devices {
namespace {
QMutex lock;
QHash<QString, QString> held; // by kind and place; guarded by lock
QString key(const QString &kind, const QString &place) { return kind + '\n' + place; }
} // namespace

QString shown(const QString &serial) {
    const QString own = serial.section('/', -1).section('#', 0, 0);
    return own;
}

QList<Unit> numbered(const QString &kind, QList<Unit> units) {
    std::sort(units.begin(), units.end(), [](const Unit &a, const Unit &b) { return a.place < b.place; });
    QMutexLocker l(&lock);
    QSet<QString> used;
    for (const Unit &u : units)
        if (const QString s = held.value(key(kind, u.place)); !s.isEmpty())
            used << s;
    for (Unit &u : units) {
        if (const QString s = held.value(key(kind, u.place)); !s.isEmpty()) {
            u.serial = s;
            continue;
        }
        // "/" ends a MIDI one's name: what comes after it is the serial number
        const bool none = u.serial.isEmpty() || u.serial.endsWith('/');
        QString is = none ? u.serial + "#1" : u.serial;
        for (int n = 2; used.contains(is); ++n)
            is = QString("%1#%2").arg(u.serial).arg(n);
        used << is;
        u.serial = is;
    }
    return units;
}

void hold(const QString &kind, const QString &place, const QString &serial) {
    QMutexLocker l(&lock);
    held[key(kind, place)] = serial;
}

void release(const QString &kind, const QString &place) {
    QMutexLocker l(&lock);
    held.remove(key(kind, place));
}
} // namespace Devices

FakeBus &FakeBus::bus() {
    static FakeBus b;
    return b;
}

bool FakeBus::fakes(const QString &kind) {
    return qEnvironmentVariable(kind == "deck" ? "OVDJ_DECK_DEVICE" : kind == "midi" ? "OVDJ_MIDI_DEVICE" : "OVDJ_SHUTTLE_DEVICE") == "fake";
}

FakeBus::FakeBus()
    : m_all{{"deck", "FAKE-DECK-1", Deck::model("xl").name, "xl"}, {"midi", "Test controller/FAKE-MIDI-1", "Test controller", {}}, {"shuttle", "FAKE-SHUTTLE-1", "ShuttlePRO v2", {}}} {}

Plugged FakeBus::at(const QString &kind, const QString &serial) const {
    for (const Plugged &p : m_all)
        if (p.kind == kind && p.serial == serial)
            return p;
    return {};
}

void FakeBus::plug(const Plugged &p) {
    const auto is = std::find_if(m_all.begin(), m_all.end(), [&](const Plugged &o) { return o.kind == p.kind && o.serial == p.serial; });
    is == m_all.end() ? void(m_all << p) : void(*is = p);
    emit changed();
}

void FakeBus::pull(const QString &kind, const QString &serial) {
    m_all.removeIf([&](const Plugged &p) { return p.kind == kind && p.serial == serial; });
    emit changed();
}
