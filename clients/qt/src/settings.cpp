#include "settings.h"
#include "language.h"

#include <QLocale>
#include <QFileInfo>

#include <QDir>

#include "deckmodels.h"
#include "util.h"

#include <QFile>
#include <QJsonDocument>
#include <QJsonObject>

static const QStringList SongViews{"list", "covers", "grid"}, SongSorts{"artist", "name", "length", "tempo", "added"};
static const QStringList SetupTabs{"server", "sound", "game", "venues", "controllers", "spotify", "look", "admin"};

Settings::Settings(QObject *parent)
    : QObject(parent), m_store(QSettings::IniFormat, QSettings::UserScope, "ovdj-desktop", "desktop") {
    m_language = m_store.value("language").toString();
    if (!Language::all().contains(m_language))
        m_language.clear();
    m_skin = m_store.value("skin").toString();
    if (!skins().contains(m_skin))
        m_skin = m_skin == "solarized-light" ? "light" : "dark";
    m_fullScreen = m_store.value("full-screen", false).toBool();
    m_tourSeen = m_store.value("tour-seen", false).toBool();
    m_covers = m_store.value("covers", true).toBool();
    m_timeline = m_store.value("timeline", false).toBool();
    m_library = m_store.value("library", true).toBool();
    m_mediaLanes = m_store.value("mediaLanes", true).toBool();
    m_songHeight = qBound(30, m_store.value("songHeight", 100).toInt(), 100);
    m_setupTab = m_store.value("setupTab").toString();
    if (QStringList{"deck", "controller", "shuttle"}.contains(m_setupTab)) // each had its own tab (before #435)
        m_setupTab = "controllers";
    if (!SetupTabs.contains(m_setupTab))
        m_setupTab = SetupTabs.first();
    m_songView = m_store.value("songView").toString();
    if (!SongViews.contains(m_songView))
        m_songView = "covers";
    m_songSort = m_store.value("songSort").toString();
    if (!SongSorts.contains(m_songSort))
        m_songSort = "artist";
    m_songDown = m_store.value("songDown", false).toBool();
    m_laneHeight = qBound(44, m_store.value("laneHeight", 120).toInt(), 260);
    controllersFromBefore();
    m_beat = m_store.value("beat", true).toBool();
    // the protocol was RCP before (#307): its two keys are taken over once
    for (const auto &[was, key] : {std::pair{"rcp", "ovcp"}, std::pair{"rcp-name", "ovcp-name"}}) {
        if (!m_store.contains(key) && m_store.contains(was))
            m_store.setValue(key, m_store.value(was));
        m_store.remove(was);
    }
    m_ovcp = m_store.value("ovcp", DefaultOvcp).toString().trimmed();
    if (!ovcpValid(m_ovcp))
        m_ovcp = DefaultOvcp;
    m_ovcpName = m_store.value("ovcp-name").toString().trimmed();
}

void Settings::setSkin(const QString &skin) {
    if (skin == m_skin || !skins().contains(skin))
        return;
    m_skin = skin;
    m_store.setValue("skin", skin);
    emit skinChanged();
}

void Settings::setLanguage(const QString &language) {
    if (language == m_language || (!language.isEmpty() && !Language::all().contains(language)))
        return;
    m_language = language;
    m_store.setValue("language", language);
    emit languageChanged();
}

QString Settings::computerLanguage() { return Language::of({}, QLocale::system().uiLanguages()); }

void Settings::setFullScreen(bool on) {
    if (on == m_fullScreen)
        return;
    m_fullScreen = on;
    m_store.setValue("full-screen", on);
    emit fullScreenChanged();
}

void Settings::setTourSeen(bool on) {
    if (on == m_tourSeen)
        return;
    m_tourSeen = on;
    m_store.setValue("tour-seen", on);
    emit tourSeenChanged();
}

void Settings::setCovers(bool on) {
    if (on == m_covers)
        return;
    m_covers = on;
    m_store.setValue("covers", on);
    emit coversChanged();
}

void Settings::setLaneHeight(int px) {
    px = qBound(44, px, 260);
    if (px == m_laneHeight)
        return;
    m_laneHeight = px;
    m_store.setValue("laneHeight", px);
    emit laneHeightChanged();
}

void Settings::setLibrary(bool on) {
    if (on == m_library)
        return;
    m_library = on;
    m_store.setValue("library", on);
    emit libraryChanged();
}

void Settings::setMediaLanes(bool on) {
    if (on == m_mediaLanes)
        return;
    m_mediaLanes = on;
    m_store.setValue("mediaLanes", on);
    emit mediaLanesChanged();
}

void Settings::setSongHeight(int percent) {
    percent = qBound(30, percent, 100);
    if (percent == m_songHeight)
        return;
    m_songHeight = percent;
    m_store.setValue("songHeight", percent);
    emit songHeightChanged();
}

void Settings::setSetupTab(const QString &tab) {
    if (tab == m_setupTab || !SetupTabs.contains(tab))
        return;
    m_setupTab = tab;
    m_store.setValue("setupTab", tab);
    emit setupTabChanged();
}

void Settings::setSongView(const QString &view) {
    if (view == m_songView || !SongViews.contains(view))
        return;
    m_songView = view;
    m_store.setValue("songView", view);
    emit songViewChanged();
}

void Settings::setSongSort(const QString &sort) {
    if (sort == m_songSort || !SongSorts.contains(sort))
        return;
    m_songSort = sort;
    m_store.setValue("songSort", sort);
    emit songSortChanged();
}

void Settings::setSongDown(bool down) {
    if (down == m_songDown)
        return;
    m_songDown = down;
    m_store.setValue("songDown", down);
    emit songSortChanged();
}

void Settings::setTimeline(bool on) {
    if (on == m_timeline)
        return;
    m_timeline = on;
    m_store.setValue("timeline", on);
    emit timelineChanged();
}

void Settings::setBeat(bool on) {
    if (on == m_beat)
        return;
    m_beat = on;
    m_store.setValue("beat", on);
    emit beatChanged();
}

QJsonArray Settings::controllers() const { return QJsonDocument::fromJson(m_store.value("controllers").toString().toUtf8()).array(); }

void Settings::setControllers(const QJsonArray &all) { m_store.setValue("controllers", QString::fromUtf8(QJsonDocument(all).toJson(QJsonDocument::Compact))); }

/// Before there was a list (#435) there was one of each kind, with a switch and its settings: each that was on, or was set up,
/// becomes a controller. Which one it is, is known when one of its kind is found: it has no serial number until then.
void Settings::controllersFromBefore() {
    if (m_store.contains("controllers"))
        return;
    const auto object = [this](const char *key) { return QJsonDocument::fromJson(m_store.value(key).toString().toUtf8()); };
    const QString announce = m_store.value("deck-announce").toString() == "toggle" ? "toggle" : "hold";
    QJsonArray all;
    const auto add = [&](const char *kind, const char *key, QJsonObject o) {
        o["id"] = int(all.size()) + 1;
        o["kind"] = kind;
        o["on"] = m_store.value(key, false).toBool();
        o["announce"] = announce;
        all << o;
    };
    QJsonObject before;
    for (const Deck::Model &m : Deck::models())
        if (const QString v = m_store.value("deck-layout-" + m.id).toString(); !v.isEmpty())
            before[m.id] = v;
    const QJsonObject keys = object("deck-keys").object();
    if (m_store.value("deck", false).toBool() || !keys.isEmpty() || !before.isEmpty()) {
        // the deck's look was once the old helper's own file (before #81)
        QJsonObject old;
        if (QFile f(settingsFolder() + "/ovdj-desktop/deck.json"); !m_store.contains("deck-skin") && f.open(QIODevice::ReadOnly))
            old = QJsonDocument::fromJson(f.readAll()).object();
        QJsonObject o{{"skin", m_store.value("deck-skin", old.value("skin").toString("lcars")).toString()},
                      {"brightness", m_store.value("deck-brightness", old.value("brightness").toInt(70)).toInt()},
                      {"greet", m_store.value("deck-greet", true).toBool()},
                      {"meter", m_store.value("deck-meter", 0).toInt()}};
        if (const QString size = m_store.value("deck-size").toString(); !size.isEmpty())
            o["size"] = size;
        if (!keys.isEmpty())
            o["keys"] = keys;
        if (!before.isEmpty())
            o["layouts-before"] = before;
        add("deck", "deck", o);
    }
    if (const QJsonObject layout = object("controller-layout").object(); m_store.value("controller", false).toBool() || !layout.isEmpty())
        add("midi", "controller", {{"layout", layout}});
    if (const QJsonDocument buttons = object("shuttle-buttons"); m_store.value("shuttle", false).toBool() || buttons.isObject())
        add("shuttle", "shuttle", buttons.isObject() ? QJsonObject{{"buttons", buttons.object()}} : QJsonObject());
    setControllers(all);
    for (const char *key : {"deck", "deck-skin", "deck-brightness", "deck-greet", "deck-meter", "deck-announce", "deck-size", "deck-keys", "controller", "controller-layout", "shuttle", "shuttle-buttons"})
        m_store.remove(key);
    for (const Deck::Model &m : Deck::models())
        m_store.remove("deck-layout-" + m.id);
}

void Settings::setOvcpAddress(const QString &address) {
    QString host;
    quint16 port = 0;
    if (!ovcpValid(address) || !Util::parseAddress(address.trimmed(), &host, &port))
        return;
    // the same address again connects again
    const QString a = QString("%1:%2").arg(host).arg(port);
    m_ovcp = a;
    m_store.setValue("ovcp", a);
    emit ovcpAddressChanged();
}

void Settings::setLocalBreaks(const QStringList &files) {
    if (files == localBreaks())
        return;
    if (files.isEmpty())
        m_store.remove("local-breaks"); // an empty list is read back as one song without a name
    else
        m_store.setValue("local-breaks", files);
    emit localChanged();
}

void Settings::setLocalGoal(const QString &file) {
    if (file == localGoal())
        return;
    m_store.setValue("local-goal", file);
    emit localChanged();
}

void Settings::setLocalOutput(const QString &id, const QString &name) {
    if (id == localOutput())
        return;
    m_store.setValue("local-output", id);
    m_store.setValue("local-output-name", name);
    emit localChanged();
}

void Settings::setListenHere(bool on) {
    if (on == listenHere())
        return;
    m_store.setValue("listen", on);
    emit listenChanged();
}

void Settings::setListenOutput(const QString &id, const QString &name) {
    if (id == listenOutput())
        return;
    m_store.setValue("listen-output", id);
    m_store.setValue("listen-output-name", name);
    emit listenChanged();
}

void Settings::setMic(const QString &key, const QVariant &v) {
    if (m_store.contains(key) && m_store.value(key).toString() == v.toString())
        return;
    m_store.setValue(key, v);
    emit micChanged();
}

void Settings::setMicInput(const QString &id, const QString &name) {
    m_store.setValue("mic-input-name", name);
    setMic("mic-input", id);
}

bool Settings::ovcpValid(const QString &address) { return Util::parseAddress(address.trimmed()); }

QString settingsFolder() {
    // where Qt puts the file, not GenericConfigLocation: on Windows that is another folder (Local, not Roaming)
    const QSettings s(QSettings::IniFormat, QSettings::UserScope, "ovdj-desktop", "desktop");
    return QFileInfo(QFileInfo(s.fileName()).absolutePath()).absolutePath();
}

QStringList moveOldNames(const QString &configDir, const QString &documentsDir) {
    QStringList moved;
    const auto move = [&](const QString &from, const QString &to) {
        if (QFileInfo::exists(to) || !QFileInfo::exists(from))
            return;
        QDir().mkpath(QFileInfo(to).absolutePath());
        if (QDir().rename(from, to))
            moved << from + " to " + to;
        else
            qWarning("could not move %s to %s", qPrintable(from), qPrintable(to));
    };
    const QString own = configDir + "/ovdj-desktop", presets = documentsDir + "/OV DJ";
    move(configDir + "/puckspin", own);
    for (const char *f : {"desktop.ini", "deck.json"})
        move(configDir + "/rinkdj/" + f, own + "/" + f);
    for (const char *was : {"Puckspin", "RinkDJ"})
        move(documentsDir + "/" + was, presets);
    // the preset that is loaded, by its path; only when it is there now
    if (QFileInfo::exists(own + "/desktop.ini")) {
        QSettings s(own + "/desktop.ini", QSettings::IniFormat);
        const QString path = s.value("preset/path").toString();
        for (const char *was : {"Puckspin", "RinkDJ"}) {
            const QString old = documentsDir + "/" + was + "/", now = presets + "/" + path.mid(old.size());
            if (path.startsWith(old) && !QFileInfo::exists(path) && QFileInfo::exists(now))
                s.setValue("preset/path", now);
        }
    }
    return moved;
}
