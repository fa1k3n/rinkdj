#include "control.h"

#include "deckmodels.h"
#include "devices.h"

#include <algorithm>

QJsonObject Control::added(int id, const Plugged &p) {
    return {{"id", id}, {"kind", p.kind}, {"serial", p.serial}, {"device", p.name}, {"model", p.model}, {"on", true}};
}

void Control::keep(const QString &key, const QJsonValue &v) {
    v.isUndefined() ? m_kept.remove(key) : void(m_kept[key] = v);
    emit edited();
}

QString Control::shownSerial() const { return Devices::shown(serial()); }

void Control::bind(const Plugged &p) {
    m_kept["serial"] = p.serial;
    m_kept["device"] = p.name;
    keep("model", p.model);
}

void Control::setName(const QString &name) {
    if (const QString n = name.simplified().left(40); n != this->name())
        keep("name", n);
}

void Control::setOn(bool on) {
    if (on == this->on())
        return;
    keep("on", on);
    emit onChanged();
}

void Control::setAnnounce(const QString &how) {
    if (how == announce() || (how != "hold" && how != "toggle"))
        return;
    keep("announce", how);
    emit announceChanged();
}

QString Control::skin() const {
    const QString s = m_kept["skin"].toString();
    return skins().contains(s) ? s : skins().first();
}

void Control::setSkin(const QString &skin) {
    if (skin == this->skin() || !skins().contains(skin))
        return;
    keep("skin", skin);
    emit skinChanged();
}

void Control::setBrightness(int percent) {
    percent = qBound(0, percent, 100);
    if (percent == brightness())
        return;
    keep("brightness", percent);
    emit brightnessChanged();
}

void Control::setGreet(bool on) {
    if (on == greet())
        return;
    keep("greet", on);
    emit greetChanged();
}

void Control::setMeter(int row) {
    row = qBound(0, row, 8);
    if (row == meter())
        return;
    keep("meter", row);
    emit meterChanged();
}

QSize Control::size() const {
    const QStringList v = m_kept["size"].toString().split('x');
    const QSize s(v.value(0).toInt(), v.value(1).toInt());
    return s.isEmpty() ? QSize() : s.boundedTo({Deck::Cols, Deck::Rows});
}

void Control::setSize(const QSize &size) {
    const QSize s = size.isEmpty() ? QSize() : size.boundedTo({Deck::Cols, Deck::Rows});
    if (s == this->size())
        return;
    keep("size", s.isEmpty() ? QJsonValue(QJsonValue::Undefined) : QJsonValue(QString("%1x%2").arg(s.width()).arg(s.height())));
    emit keysChanged();
}

void Control::setKeys(const QJsonObject &keys) {
    if (keys == this->keys())
        return;
    keep("keys", keys);
    emit keysChanged();
}

QStringList Control::layoutBefore(const QString &model) const {
    const QString v = m_kept["layouts-before"].toObject()[model].toString();
    return v.isEmpty() ? QStringList() : v.split(',');
}

void Control::clearKeys() {
    m_kept.remove("layouts-before");
    keep("keys", QJsonValue::Undefined);
    emit keysChanged();
}

bool Control::fromBefore() const {
    const QList<Deck::Model> &all = Deck::models();
    return keys().isEmpty() && std::any_of(all.begin(), all.end(), [this](const Deck::Model &m) { return !layoutBefore(m.id).isEmpty(); });
}
