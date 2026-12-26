#pragma once
// The Stream Deck XL on USB (SD-01, SD-06, SD-07, SD-09): found by its USB ids through hidapi (hidraw), on a thread of
// its own, so a slow USB write never holds up the app. Without a deck it looks again every two seconds; unplugged
// and plugged back it is found again. It shows the key pictures it is given (JPEG, as the XL takes them) and says
// when keys go down and up. Behind DeckDevice, so the tests and the automation port use a fake one.

#include "devices.h"

#include <QByteArray>
#include <QImage>
#include <QList>
#include <QMutex>
#include <QObject>
#include <QThread>
#include <atomic>

class DeckDevice : public QObject {
    Q_OBJECT
public:
    using QObject::QObject;
    /// The deck with this serial number (Plugged::serial), found when it is plugged in; one in memory with OVDJ_DECK_DEVICE=fake.
    static DeckDevice *make(const QString &serial);
    virtual bool connected() const = 0;
    /// The model plugged in (Deck::models), "" while none is.
    virtual QString model() const = 0;
    /// A key's picture (Deck::Size square, upright); shown at once, and again after the deck is plugged back.
    virtual void setImage(int key, const QImage &image) = 0;
    /// 0–100.
    virtual void setBrightness(int percent) = 0;
    /// Shows the pictures given so far, then lets the deck go (at quit, or when the deck is switched off).
    virtual void close() = 0;

signals:
    /// From the deck's thread, delivered on the owner's.
    void connectedChanged(bool on);
    void key(int key, bool down);
};

/// A Stream Deck on USB: the XL, the 15-key one (MK.2, Original v2), the Neo, the Mini or the Pedal (#88).
class HidDeck : public DeckDevice {
    Q_OBJECT
public:
    explicit HidDeck(const QString &serial, QObject *parent = nullptr);
    /// The decks plugged in now. On any thread.
    static QList<Plugged> found(QString &problem);
    /// A key's picture as this model takes it; empty for a model not known.
    static QByteArray picture(const QString &model, const QImage &image);
    ~HidDeck() override;
    bool connected() const override { return m_connected; }
    QString model() const override;
    void setImage(int key, const QImage &image) override;
    void setBrightness(int percent) override;
    void close() override;
    /// Why the deck cannot be used (no USB HID, a deck that cannot be opened), in words; empty when none.
    QString problem() const;
    /// What to do about a deck that is plugged in and cannot be opened.
    static QString cannotOpen();
    /// Whether this Windows program runs, as "StreamDeck.exe"; false on other systems.
    static bool runs(const QString &program);

private:
    void run();

    const QString m_serial;
    QThread *m_thread = nullptr;
    std::atomic<bool> m_stop{false};
    std::atomic<bool> m_connected{false};
    mutable QMutex m_lock;
    // guarded by m_lock
    QList<QImage> m_images;
    QString m_model;
    QList<bool> m_dirty;
    int m_brightness = 70;
    bool m_brightnessDirty = true;
    QString m_problem;
};

/// A deck in memory: plugged in until told otherwise, keeps the pictures, and presses keys when told (tests, --automation).
class FakeDeck : public DeckDevice {
    Q_OBJECT
public:
    explicit FakeDeck(QObject *parent = nullptr);
    bool connected() const override { return m_connected; }
    QString model() const override { return m_connected ? m_model : QString(); }
    /// It is the one with this serial on the FakeBus, from now on: there and gone, and the model, as that one.
    void follow(const QString &serial);
    /// Another model plugged in; the XL from the start.
    void setModel(const QString &id);
    void setImage(int key, const QImage &image) override;
    void setBrightness(int percent) override { brightness = percent; }
    void close() override { closed = true; }
    void plug(bool on);
    void press(int key, bool down) { emit this->key(key, down); }

    QList<QImage> images;
    int brightness = -1;
    bool closed = false;
    /// How many pictures were sent: a key whose picture did not change is not sent again.
    int sent = 0;

private:
    bool m_connected = true;
    QString m_model = "xl";
};
