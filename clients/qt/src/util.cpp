#include "util.h"

#include <QDateTime>
#include <QDesktopServices>
#include <QFile>
#include <QGuiApplication>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLocale>
#include <QRegularExpression>
#include <QStyleHints>
#if QT_VERSION >= QT_VERSION_CHECK(6, 12, 0)
#include <QAccessibilityHints>
#elif defined(Q_OS_WIN)
#include <qt_windows.h>
#endif
#include <QUrl>
#include <algorithm>
#include <cmath>
#include <limits>

void Util::openUrl(const QString &url) {
    m_lastOpened = url;
    emit opened();
    if (browser)
        QDesktopServices::openUrl(QUrl(url));
}

QString Util::fmt(double secs) {
    const qint64 s = qMax<qint64>(0, std::llround(secs));
    return QString("%1:%2").arg(s / 60).arg(s % 60, 2, 10, QChar('0'));
}

QString Util::fmt1(double secs) {
    secs = qMax(0.0, std::round(secs * 10) / 10);
    const qint64 m = qint64(secs) / 60;
    return QString("%1:%2").arg(m).arg(secs - m * 60, 4, 'f', 1, QChar('0'));
}

double Util::seconds(const QString &text) {
    static const QRegularExpression time(R"(^(?:(?:(\d+):)?(\d+):)?(\d+(?:[.,]\d*)?)\s*s?$)", QRegularExpression::CaseInsensitiveOption);
    const auto m = time.match(text.trimmed());
    if (!m.hasMatch())
        return -1;
    const double s = m.captured(3).replace(',', '.').toDouble();
    if (!m.captured(2).isEmpty() && s >= 60)
        return -1;
    return m.captured(1).toInt() * 3600 + m.captured(2).toInt() * 60 + s;
}

double Util::levelAt(const QVariantList &points, double db, double ms) {
    double a = 0, x = 0;
    bool any = false;
    for (const QVariant &v : points) {
        const QVariantList p = v.toList();
        if (p.size() != 2)
            continue;
        const double b = p[0].toDouble(), y = p[1].toDouble();
        if (ms < b) {
            x = any ? x + (y - x) * (ms - a) / (b - a) : y;
            break;
        }
        a = b;
        x = y;
        any = true;
    }
    return std::clamp(db + x, -20.0, 10.0);
}

double Util::decibels(const QString &text) {
    static const QRegularExpression level(R"(^([+-]?\d+(?:[.,]\d*)?)\s*(?:dB)?$)", QRegularExpression::CaseInsensitiveOption);
    const auto m = level.match(text.trimmed().replace(QChar(0x2212), '-'));
    return m.hasMatch() ? m.captured(1).replace(',', '.').toDouble() : std::numeric_limits<double>::quiet_NaN();
}

QString Util::when(qint64 secs) {
    return QLocale().toString(QDateTime::fromSecsSinceEpoch(secs), QLocale::ShortFormat);
}

QUrl Util::fileUrl(const QString &path) { return QUrl::fromLocalFile(path); }

QVariantMap Util::skin(const QString &name) {
    static const QJsonObject all = [] {
        QFile f(":/skins.json");
        if (!f.open(QIODevice::ReadOnly))
            return QJsonObject();
        return QJsonDocument::fromJson(f.readAll()).object();
    }();
    return all.value(all.contains(name) ? name : "lcars").toObject().toVariantMap();
}

static double luminance(const QColor &c) {
    auto ch = [](double x) { return x <= 0.03928 ? x / 12.92 : std::pow((x + 0.055) / 1.055, 2.4); };
    return 0.2126 * ch(c.redF()) + 0.7152 * ch(c.greenF()) + 0.0722 * ch(c.blueF());
}

double Util::contrast(const QColor &a, const QColor &b) {
    const double la = luminance(a), lb = luminance(b);
    return (qMax(la, lb) + 0.05) / (qMin(la, lb) + 0.05);
}

void Util::setAnimate(bool on) {
    if (m_animate != on) {
        m_animate = on;
        emit animateChanged();
    }
}

void Util::followMotion() {
    const auto set = [this](bool on) { setAnimate(on); };
#if QT_VERSION >= QT_VERSION_CHECK(6, 12, 0)
    const auto *hints = QGuiApplication::styleHints()->accessibility();
    connect(hints, &QAccessibilityHints::motionPreferenceChanged, this, [set](Qt::MotionPreference p) { set(p != Qt::MotionPreference::ReducedMotion); });
    set(hints->motionPreference() != Qt::MotionPreference::ReducedMotion);
#elif defined(Q_OS_WIN)
    BOOL on = TRUE;
    SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &on, 0);
    set(on);
#else
    set(true);
#endif
}

bool Util::parseAddress(const QString &text, QString *host, quint16 *port) {
    const QString t = text.trimmed();
    QString h = t;
    quint16 p = OvcpPort;
    const qsizetype colon = t.lastIndexOf(':');
    if (colon >= 0) {
        bool ok = false;
        const uint v = t.mid(colon + 1).toUInt(&ok);
        if (!ok || v == 0 || v > 65535)
            return false;
        h = t.left(colon);
        p = quint16(v);
    }
    if (h.isEmpty() || h.contains(':') || h.contains('/') || h.contains(' '))
        return false;
    if (host)
        *host = h;
    if (port)
        *port = p;
    return true;
}
