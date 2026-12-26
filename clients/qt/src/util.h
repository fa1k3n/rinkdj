#pragma once
// Small things the views need, kept in C++ so they can be unit tested.

#include <QColor>
#include <QObject>
#include <QUrl>
#include <QVariant>

class Util : public QObject {
    Q_OBJECT
    /// The last address openUrl was given (for tests).
    Q_PROPERTY(QString lastOpened READ lastOpened NOTIFY opened)
    /// The splash at start (#131): off when tests drive the app, unless they ask for it (--splash).
    Q_PROPERTY(bool splash MEMBER splash CONSTANT)
    /// The first-time tour (#295) may start by itself: off when tests drive the app, unless they ask for it (--tour).
    Q_PROPERTY(bool tour MEMBER tour CONSTANT)
    /// Pages move when they are changed (#236): not when the system is set to reduce animation, nor in tests that do not ask.
    Q_PROPERTY(bool animate READ animate NOTIFY animateChanged)
public:
    using QObject::QObject;

    /// Open a web page in the browser; with browser false (tests) only remember it.
    Q_INVOKABLE void openUrl(const QString &url);
    QString lastOpened() const { return m_lastOpened; }
    bool browser = true;
    bool splash = true;
    bool tour = true;
    bool animate() const { return m_animate; }
    /// Follow the system's setting for animations from now on.
    void followMotion();
    void setAnimate(bool on);

    /// The port an OVCP server listens on when no other is said.
    static constexpr quint16 OvcpPort = 5270;
    /// "host:port" or "host" (port 5270); false when it cannot be an address.
    static bool parseAddress(const QString &text, QString *host = nullptr, quint16 *port = nullptr);

    /// 75.4 → "1:15"
    Q_INVOKABLE static QString fmt(double secs);
    /// 75.4 → "1:15.4"
    Q_INVOKABLE static QString fmt1(double secs);
    /// What is typed as a time, s: "1:15.4", "75.4", "17,5 s"; −1 when it is none.
    Q_INVOKABLE static double seconds(const QString &text);
    /// A song's level at `ms`, dB (#133): its own, `db`, and what its points [[ms, dB], …] say there; −20 to +10, as the server has it.
    Q_INVOKABLE static double levelAt(const QVariantList &points, double db, double ms);
    /// What is typed as a level, dB: "+3", "−2,5 dB"; NaN when it is none.
    Q_INVOKABLE static double decibels(const QString &text);
    /// Seconds since 1970 → a short local date and time.
    Q_INVOKABLE static QString when(qint64 secs);
    /// A file's or folder's address for a file dialog: file:///home/…, and on Windows file:///C:/….
    Q_INVOKABLE static QUrl fileUrl(const QString &path);
    /// The tokens of a skin from skins.json (lcars when unknown).
    Q_INVOKABLE static QVariantMap skin(const QString &name);
    /// WCAG contrast ratio of two colours.
    Q_INVOKABLE static double contrast(const QColor &a, const QColor &b);

signals:
    /// Setup › Look asks for the first-time tour (#295).
    void showTour();
    void opened();
    void animateChanged();

private:
    bool m_animate = false;
    QString m_lastOpened;
};
