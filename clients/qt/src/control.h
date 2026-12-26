#pragma once
// One controller the user added in Setup › Controllers (#435), and all that is set for it: a Stream Deck's look and keys, what a
// MIDI controller's or a ShuttlePRO's controls do, its name, and whether it is used. Kept by Controls, in the app's settings.

#include "ovcpgametypes.h"

#include <QJsonObject>
#include <QObject>
#include <QSize>
#include <QStringList>
#include <optional>

struct Plugged;

class Control : public QObject, public OvcpGameTypes::DeckKeys {
    Q_OBJECT
    Q_PROPERTY(int id READ id CONSTANT)
    Q_PROPERTY(QString kind READ kind CONSTANT)
    /// The name the user gave it, "" for none; what it calls itself; and its serial number, "" when it has none.
    Q_PROPERTY(QString name READ name WRITE setName NOTIFY edited)
    Q_PROPERTY(QString device READ device NOTIFY edited)
    Q_PROPERTY(QString shownSerial READ shownSerial NOTIFY edited)
    Q_PROPERTY(bool on READ on WRITE setOn NOTIFY onChanged)
    /// How its Announce button works: "hold" (the music is low while it is down) or "toggle" (a press lowers it, the next brings
    /// it back).
    Q_PROPERTY(QString announce READ announce WRITE setAnnounce NOTIFY announceChanged)
    // ---- a Stream Deck's ----
    Q_PROPERTY(QString skin READ skin WRITE setSkin NOTIFY skinChanged)
    Q_PROPERTY(int brightness READ brightness WRITE setBrightness NOTIFY brightnessChanged)
    Q_PROPERTY(bool greet READ greet WRITE setGreet NOTIFY greetChanged)
    /// The row that shows how loud the arena is (#406), from 1; 0: none.
    Q_PROPERTY(int meter READ meter WRITE setMeter NOTIFY meterChanged)

public:
    /// `kept`: as json() gave it. What is missing or not understood is as from the start.
    explicit Control(const QJsonObject &kept = {}, QObject *parent = nullptr) : QObject(parent), m_kept(kept) {}
    /// A new one, for what is plugged in; switched on.
    static QJsonObject added(int id, const Plugged &p);
    QJsonObject json() const { return m_kept; }

    int id() const { return m_kept["id"].toInt(); }
    QString kind() const { return m_kept["kind"].toString(); }
    /// What it is known by (Plugged::serial). "": it was set before there was a list, and is the first of its kind that is found.
    QString serial() const override { return m_kept["serial"].toString(); }
    QString shownSerial() const;
    QString device() const { return m_kept["device"].toString(); }
    QString model() const { return m_kept["model"].toString(); }
    /// This is the one that is meant.
    void bind(const Plugged &p);
    QString name() const { return m_kept["name"].toString(); }
    void setName(const QString &name);
    bool on() const { return m_kept["on"].toBool(); }
    void setOn(bool on);
    QString announce() const { return m_kept["announce"].toString() == "toggle" ? "toggle" : "hold"; }
    void setAnnounce(const QString &how);

    /// The looks of a deck's keys.
    static QStringList skins() { return {"lcars", "solarized-dark", "solarized-light"}; }
    QString skin() const;
    void setSkin(const QString &skin);
    /// 0–100.
    int brightness() const { return qBound(0, m_kept["brightness"].toInt(70), 100); }
    void setBrightness(int percent);
    /// A short animation when it is connected (#398).
    bool greet() const { return m_kept["greet"].toBool(true); }
    void setGreet(bool on);
    int meter() const { return qBound(0, m_kept["meter"].toInt(), 8); }
    void setMeter(int row);
    /// The deck editor's grid, columns × rows; empty (not chosen): as the deck.
    QSize size() const override;
    void setSize(const QSize &size) override;
    /// What the grid's keys do as set in the editor: "column,row" → a Deck::Binding's JSON, also for keys a smaller grid leaves
    /// out. Empty: the standard layout.
    QJsonObject keys() const override { return m_kept["keys"].toObject(); }
    void setKeys(const QJsonObject &keys) override;
    /// A model's layout from before there was one grid (#88): a function per key.
    QStringList layoutBefore(const QString &model) const;
    /// The standard layout again.
    void clearKeys() override;
    bool fromBefore() const override;

    /// A MIDI controller's layout (Controller::layoutOf).
    QJsonObject layout() const { return m_kept["layout"].toObject(); }
    void setLayout(const QJsonObject &layout) { keep("layout", layout); }
    /// A ShuttlePRO's {function: button}; none: as from the start.
    std::optional<QJsonObject> buttons() const { return m_kept["buttons"].isObject() ? std::optional(m_kept["buttons"].toObject()) : std::nullopt; }
    void setButtons(const QJsonObject &buttons) { keep("buttons", buttons); }

signals:
    /// Something of it changed, and is to be kept.
    void edited();
    void onChanged();
    void announceChanged();
    void skinChanged();
    void brightnessChanged();
    void greetChanged();
    void meterChanged();
    /// The deck's size or keys.
    void keysChanged();

private:
    void keep(const QString &key, const QJsonValue &v);
    QJsonObject m_kept;
};
