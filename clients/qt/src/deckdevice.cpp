#include "deckdevice.h"

#include "deckmodels.h"
#include "hid.h"

#include <QBuffer>
#include <QMetaObject>
#include <cstring>
#include <utility>
#ifdef Q_OS_WIN
#include <windows.h>
#include <tlhelp32.h>
#endif

namespace {
constexpr unsigned short Vendor = 0x0fd9;
/// How a model talks (#88): its USB product id, and how its key pictures go. Generation 2 takes JPEG in reports of
/// 1024 bytes with an 8-byte header and says its keys from byte 4; generation 1 (the Mini) takes BMP with a 16-byte
/// header and says its keys from byte 1. Only the XL could be tried on hardware: the others are as Elgato's
/// protocol is documented (python-elgato-streamdeck).
struct Hw {
    unsigned short pid;
    const char *model;
    int gen;
    /// Turned this many degrees anticlockwise, then mirrored left-right and top-bottom.
    int rotate;
    bool flipX, flipY;
};
constexpr Hw Known[] = {
    {0x006c, "xl", 2, 0, true, true},    {0x008f, "xl", 2, 0, true, true},    {0x00ba, "xl", 2, 0, true, true},
    {0x006d, "mk2", 2, 0, true, true},   {0x0080, "mk2", 2, 0, true, true},   {0x00a5, "mk2", 2, 0, true, true},
    {0x00b9, "mk2", 2, 0, true, true},   {0x009a, "neo", 2, 0, true, true},   {0x0063, "mini", 1, 90, false, true},
    {0x0090, "mini", 1, 90, false, true}, {0x0086, "pedal", 2, 0, false, false},
};
const Hw *known(unsigned short pid) {
    for (const Hw &h : Known)
        if (h.pid == pid)
            return &h;
    return nullptr;
}
/// A key's picture as the model takes it.
QByteArray native(const QImage &img, const Hw &hw, int px) {
    QImage i = img.scaled(px, px, Qt::IgnoreAspectRatio, Qt::SmoothTransformation);
    if (hw.rotate)
        i = i.transformed(QTransform().rotate(-hw.rotate));
    i = i.flipped((hw.flipX ? Qt::Horizontal : Qt::Orientations()) | (hw.flipY ? Qt::Vertical : Qt::Orientations()));
    QByteArray out;
    QBuffer buf(&out);
    buf.open(QIODevice::WriteOnly);
    if (hw.gen == 1)
        i.convertToFormat(QImage::Format_RGB888).save(&buf, "BMP");
    else
        i.save(&buf, "JPG", 90);
    return out;
}
constexpr int LookMs = 2000;
/// How long a read waits for a key before the pictures are brought up to date.
constexpr int PollMs = 20;
/// So many pictures go out before the keys are read again: a press does not wait for a whole deck (#398).
constexpr int AtOnce = 8;
constexpr int ReportLen = 1024, HeaderLen = 8;
} // namespace

DeckDevice *DeckDevice::make(const QString &serial) {
    if (!FakeBus::fakes("deck"))
        return new HidDeck(serial);
    auto *fake = new FakeDeck;
    fake->follow(serial);
    return fake;
}

QList<Plugged> HidDeck::found(QString &problem) {
    if (!Hid::begin()) {
        problem = tr("Cannot use USB HID on this computer: no Stream Deck and no ShuttlePRO can be used");
        return {};
    }
    QList<Plugged> all;
    {
        QMutexLocker shared(&Hid::lock());
        for (const Hid::Unit &u : Hid::units("deck", Vendor, 0, [](unsigned short p) { return known(p) != nullptr; })) {
            const Deck::Model &m = Deck::model(known(u.product)->model);
            all << Plugged{"deck", u.serial, m.name, m.id};
        }
    }
    Hid::end();
    return all;
}

QByteArray HidDeck::picture(const QString &model, const QImage &image) {
    for (const Hw &h : Known)
        if (h.model == model)
            return native(image, h, Deck::model(model).px);
    return {};
}

HidDeck::HidDeck(const QString &serial, QObject *parent) : DeckDevice(parent), m_serial(serial) {
    for (int i = 0; i < Deck::Keys; ++i) {
        m_images << QImage();
        m_dirty << false;
    }
    m_thread = QThread::create([this] { run(); });
    m_thread->setObjectName("deck");
    m_thread->start();
}

HidDeck::~HidDeck() { close(); }

void HidDeck::setImage(int key, const QImage &image) {
    if (key < 0 || key >= Deck::Keys)
        return;
    QMutexLocker l(&m_lock);
    m_images[key] = image;
    m_dirty[key] = true;
}

void HidDeck::setBrightness(int percent) {
    QMutexLocker l(&m_lock);
    m_brightness = qBound(0, percent, 100);
    m_brightnessDirty = true;
}

void HidDeck::close() {
    if (!m_thread)
        return;
    m_stop = true;
    m_thread->wait();
    delete m_thread;
    m_thread = nullptr;
}

QString HidDeck::model() const {
    QMutexLocker l(&m_lock);
    return m_connected ? m_model : QString();
}

QString HidDeck::cannotOpen() {
#ifdef Q_OS_WIN
    return tr("Another program has the Stream Deck. Close the Stream Deck app to use the deck here.");
#else
    // usually permissions: the udev rule (60-ovdj-streamdeck.rules) is missing
    return tr("A Stream Deck is plugged in but cannot be opened (is the udev rule installed?)");
#endif
}

bool HidDeck::runs(const QString &program) {
    bool found = false;
#ifdef Q_OS_WIN
    const HANDLE all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if (all == INVALID_HANDLE_VALUE)
        return false;
    PROCESSENTRY32W p = {};
    p.dwSize = sizeof p;
    for (BOOL more = Process32FirstW(all, &p); more && !found; more = Process32NextW(all, &p))
        found = QString::fromWCharArray(p.szExeFile).compare(program, Qt::CaseInsensitive) == 0;
    CloseHandle(all);
#else
    Q_UNUSED(program)
#endif
    return found;
}

QString HidDeck::problem() const {
    QMutexLocker l(&m_lock);
    return m_problem;
}

void HidDeck::run() {
    if (!Hid::begin()) {
        QMutexLocker l(&m_lock);
        m_problem = tr("Cannot use USB HID: the Stream Deck is off");
        qWarning("Stream Deck: cannot use USB HID");
        return;
    }
    bool told = false;
    hid_device *dev = nullptr;
    QByteArray path;
    const Hw *hw = nullptr;
    int count = 0, px = 0;
    int next = 0;      // the key whose picture is looked at first, so that all have their turn
    bool more = false; // pictures wait for the next round
    QList<bool> keys(Deck::Keys, false);
    auto setConnected = [this](bool on) {
        m_connected = on;
        QMetaObject::invokeMethod(this, [this, on] { emit connectedChanged(on); }, Qt::QueuedConnection);
    };
    /// Shows the pictures that changed, AtOnce at most; false when the deck went away.
    auto flush = [&]() -> bool {
        QList<QPair<int, QImage>> todo;
        int brightness = -1;
        {
            QMutexLocker l(&m_lock);
            more = false;
            for (int i = 0, first = next; i < count; ++i) {
                const int k = (first + i) % count;
                if (!m_dirty[k] || m_images[k].isNull())
                    continue;
                if (todo.size() == AtOnce) {
                    more = true;
                    break;
                }
                if (px)
                    todo << qMakePair(k, m_images[k]);
                m_dirty[k] = false;
                next = (k + 1) % count;
            }
            if (m_brightnessDirty) {
                brightness = m_brightness;
                m_brightnessDirty = false;
            }
        }
        if (brightness >= 0 && px) {
            if (hw->gen == 1) {
                unsigned char buf[17] = {0x05, 0x55, 0xaa, 0xd1, 0x01, (unsigned char)brightness};
                if (hid_send_feature_report(dev, buf, sizeof buf) < 0)
                    return false;
            } else {
                unsigned char buf[32] = {0x03, 0x08, (unsigned char)brightness};
                if (hid_send_feature_report(dev, buf, sizeof buf) < 0)
                    return false;
            }
        }
        for (const auto &[key, image] : todo) {
            const QByteArray data = native(image, *hw, px);
            int page = 0;
            for (qsizetype at = 0; at < data.size(); ++page) {
                unsigned char buf[ReportLen] = {};
                if (hw->gen == 1) {
                    // 02 01, the page, 00, last page or not, the key from 1
                    const int len = int(std::min<qsizetype>(ReportLen - 16, data.size() - at));
                    const unsigned char head[] = {0x02, 0x01, (unsigned char)page, 0x00, (unsigned char)(at + len == data.size()), (unsigned char)(key + 1)};
                    memcpy(buf, head, sizeof head);
                    memcpy(buf + 16, data.constData() + at, len);
                    at += len;
                } else {
                    // 02 07, the key, last page or not, this page's length and number
                    const int len = int(std::min<qsizetype>(ReportLen - HeaderLen, data.size() - at));
                    const unsigned char head[] = {0x02, 0x07, (unsigned char)key, (unsigned char)(at + len == data.size()),
                                                  (unsigned char)(len & 0xff), (unsigned char)(len >> 8),
                                                  (unsigned char)(page & 0xff), (unsigned char)(page >> 8)};
                    memcpy(buf, head, sizeof head);
                    memcpy(buf + HeaderLen, data.constData() + at, len);
                    at += len;
                }
                if (hid_write(dev, buf, ReportLen) < 0)
                    return false;
            }
        }
        return true;
    };
    auto drop = [&](const char *why) {
        hid_close(dev);
        dev = nullptr;
        Devices::release("deck", path);
        setConnected(false);
        qInfo("Stream Deck gone: %s", why);
    };

    while (!m_stop) {
        if (!dev) {
            QMutexLocker shared(&Hid::lock());
            path.clear();
            const Hw *found = nullptr;
            for (const Hid::Unit &u : Hid::units("deck", Vendor, 0, [](unsigned short p) { return known(p) != nullptr; }))
                if (u.serial == m_serial) {
                    found = known(u.product);
                    path = u.path;
                    break;
                }
            if (!path.isEmpty()) {
                // Windows lets two programs open it, and they would draw over each other: Elgato's own goes first
                dev = runs("StreamDeck.exe") ? nullptr : hid_open_path(path.constData());
                if (dev) {
                    Devices::hold("deck", path, m_serial);
                    told = false;
                    hw = found;
                    const Deck::Model &m = Deck::model(hw->model);
                    count = m.keys();
                    px = m.px;
                    {
                        QMutexLocker l(&m_lock);
                        m_model = m.id;
                        m_problem.clear();
                        // a deck plugged (back) in gets every picture
                        for (int k = 0; k < Deck::Keys; ++k)
                            m_dirty[k] = true;
                        m_brightnessDirty = true;
                    }
                    keys.fill(false);
                    qInfo("%s connected (%s)", qPrintable(m.name), path.constData());
                    setConnected(true);
                } else if (!told) {
                    told = true;
                    QMutexLocker l(&m_lock);
                    m_problem = cannotOpen();
                    qWarning("Stream Deck found but cannot be opened");
                }
            } else if (std::exchange(told, false)) {
                // pulled out: there is nothing to open any more
                QMutexLocker l(&m_lock);
                m_problem.clear();
            }
            shared.unlock();
            if (!dev) {
                for (int waited = 0; waited < LookMs && !m_stop; waited += 100)
                    QThread::msleep(100);
                continue;
            }
        }
        if (!flush()) {
            drop("cannot write");
            continue;
        }
        // key states: generation 2 01 00 20 00, then a byte per key; generation 1 01, then a byte per key
        const int from = hw->gen == 1 ? 1 : 4;
        unsigned char in[64] = {};
        const int n = hid_read_timeout(dev, in, from + count, more ? 0 : PollMs);
        if (n < 0) {
            drop("cannot read");
            continue;
        }
        if (n > from && in[0] != 0)
            for (int k = 0; k < count && from + k < n; ++k) {
                const bool down = in[from + k] != 0;
                if (down != keys[k]) {
                    keys[k] = down;
                    QMetaObject::invokeMethod(this, [this, k, down] { emit key(k, down); }, Qt::QueuedConnection);
                }
            }
    }
    if (dev) {
        // the pictures given last (blank keys at quit) go out before the deck is let go
        while (flush() && more) {
        }
        hid_close(dev);
        Devices::release("deck", path);
        m_connected = false;
    }
    Hid::end();
}

FakeDeck::FakeDeck(QObject *parent) : DeckDevice(parent) {
    for (int i = 0; i < Deck::Keys; ++i)
        images << QImage();
}

void FakeDeck::setImage(int key, const QImage &image) {
    if (key >= 0 && key < images.size()) {
        images[key] = image;
        ++sent;
    }
}

void FakeDeck::follow(const QString &serial) {
    const auto is = [this, serial] {
        const Plugged p = FakeBus::bus().at("deck", serial);
        if (!p.kind.isEmpty())
            setModel(p.model);
        plug(!p.kind.isEmpty());
    };
    is();
    connect(&FakeBus::bus(), &FakeBus::changed, this, is);
}

void FakeDeck::setModel(const QString &id) {
    if (id == m_model)
        return;
    m_model = Deck::model(id).id;
    if (m_connected) {
        m_connected = false;
        emit connectedChanged(false);
        m_connected = true;
        emit connectedChanged(true);
    }
}

void FakeDeck::plug(bool on) {
    if (on == m_connected)
        return;
    m_connected = on;
    emit connectedChanged(on);
}
