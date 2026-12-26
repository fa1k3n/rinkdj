// ovdj-desktop: the desktop app for OV DJ Engine (ovdj-engine), over OVCP.

#include "automation.h"
#include "spotifycatcher.h"
#include "desksound.h"
#include "localplay.h"
#include "ovcpclient.h"
#include "ovcpcompleter.h"
#include "landscape.h"
#include "levelmeter.h"
#include "ovcpart.h"
#include "ovcpgame.h"
#include "pulse.h"
#include "ovcpgametypes.h"
#include "ovcpvenues.h"
#include "ovcpadmin.h"
#include "ovcpautomation.h"
#include "ovcpviews.h"
#include "keyedmodel.h"
#include "language.h"
#include "ovcplog.h"
#include "settings.h"
#include "controls.h"
#include "covers.h"
#include "names.h"
#include "util.h"

#include <QCommandLineParser>
#include <QDeadlineTimer>
#include <QFontDatabase>
#include <QGuiApplication>
#include <QIcon>
#include <QQmlApplicationEngine>
#include <QQuickStyle>
#include <QQuickWindow>
#include <QStandardPaths>

int main(int argc, char **argv) {
    QGuiApplication app(argc, argv);
    app.setOrganizationName("ovdj-desktop");
    app.setApplicationName("desktop");
    app.setApplicationDisplayName(Names::desktop());
    // the window belongs to ovdj-desktop.desktop: its icon in the task switcher and the dock (Wayland app id)
    app.setDesktopFileName("ovdj-desktop");
    app.setApplicationVersion(PROJECT_VERSION_STRING);
    app.setWindowIcon(QIcon(":/assets/ovdj-256.png"));
    // the files of the old names, once (#136, #254), before anything reads them
    for (const QString &m : moveOldNames(settingsFolder(), QStandardPaths::writableLocation(QStandardPaths::DocumentsLocation)))
        qInfo("moved %s (this is %s now)", qPrintable(m), qPrintable(Names::desktop()));

    QCommandLineParser cli;
    cli.setApplicationDescription(Names::desktop() + ": the desktop controller of the engine (" + Names::protocol() + ")");
    cli.addHelpOption();
    cli.addVersionOption();
    QCommandLineOption autoOpt("automation", "Let tests drive the client from 127.0.0.1 on this port.", "port");
    // the options have the protocol's old name too, RCP (#307)
    QCommandLineOption ovcpOpt({"ovcp", "rcp"}, "The server, for this run only (host or host:port; 127.0.0.1:5270 by default).", "address");
    QCommandLineOption termOpt({"ovcp-terminal", "rcp-terminal"}, "Open the terminal at start.");
    termOpt.setFlags(QCommandLineOption::HiddenFromHelp); // hidden, as the terminal is (DC-17)
    QCommandLineOption splashOpt("splash", "Show the splash also with --automation (for its tests).");
    splashOpt.setFlags(QCommandLineOption::HiddenFromHelp);
    QCommandLineOption tourOpt("tour", "Let the first-time tour start also with --automation (for its tests).");
    tourOpt.setFlags(QCommandLineOption::HiddenFromHelp);
    QCommandLineOption moveOpt("animate", "Move between the pages also with --automation (for its tests).");
    moveOpt.setFlags(QCommandLineOption::HiddenFromHelp);
    QCommandLineOption checkOpt("check", "Load every page, say what is wrong with them, and exit (for the tests): 0 when nothing is.");
    checkOpt.setFlags(QCommandLineOption::HiddenFromHelp);
    cli.addOptions({autoOpt, ovcpOpt, termOpt, splashOpt, tourOpt, moveOpt, checkOpt});
    cli.process(app);

    QFontDatabase::addApplicationFont(":/fonts/Antonio.ttf");
    for (const char *w : {"Regular", "Medium", "SemiBold", "Bold"})
        QFontDatabase::addApplicationFont(QString(":/ovcp/fonts/Barlow-%1.ttf").arg(w));
    QQuickStyle::setStyle("Basic");

    Settings settings;
    Language language; // before anything makes a text (DC-110)
    if (!language.use(settings.language()))
        qWarning("the texts in this language are not built in: English");
    Util util;
    Names names;
    // the browser comes back from the Spotify sign in to 127.0.0.1:8898: pass it on to the server (SP-03)
    SpotifyCatcher catcher;
    if (cli.isSet(autoOpt))
        util.browser = false; // tests: never open a browser
    util.splash = !(cli.isSet(autoOpt) || cli.isSet(checkOpt)) || cli.isSet(splashOpt); // tests start at once, unless they test the splash
    util.tour = !(cli.isSet(autoOpt) || cli.isSet(checkOpt)) || cli.isSet(tourOpt);

    if (!cli.isSet(autoOpt) || cli.isSet(moveOpt))
        util.followMotion();

    // the app's one OVCP connection (DC-16), the log of its lines and the completion of the hidden terminal (DC-17 to DC-20)
    OvcpClient ovcp;
    Covers covers(&ovcp);
    OvcpLog ovcpLog;
    ovcpLog.attach(&ovcp);
    OvcpLogView ovcpView(&ovcpLog);
    OvcpCompleter completer(&ovcp);
    QString ovcpAddress = settings.ovcpAddress();
    if (cli.isSet(ovcpOpt)) {
        ovcpAddress = cli.value(ovcpOpt).trimmed();
        if (!Settings::ovcpValid(ovcpAddress)) {
            qCritical("--ovcp: not a server address: %s", qPrintable(ovcpAddress));
            return 2;
        }
    }
    ovcp.setPairingFile(settingsFolder() + "/ovdj-desktop/paired.json");
    ovcp.setAddress(ovcpAddress);
    if (!settings.ovcpName().isEmpty())
        ovcp.setName(settings.ovcpName());
    // In-game (#14), the other views (#23) and the game types (#49, #65, #88, #351)
    OvcpGame ovcpGame(&ovcp);
    OvcpViews ovcpViews(&ovcp, &ovcpGame);
    OvcpGameTypes gameTypes(&ovcp, &ovcpGame);
    // the Set list's undo puts a lane back too (#315)
    QObject::connect(&gameTypes, &OvcpGameTypes::placed, &ovcpViews, &OvcpViews::lanePlaced);
    QObject::connect(&ovcpViews, &OvcpViews::placeLane, &gameTypes, &OvcpGameTypes::placeLane);
    OvcpVenues venues(&ovcp);
    OvcpAdmin admin(&ovcp);
    QObject::connect(&admin, &OvcpAdmin::refused, &ovcpViews, &OvcpViews::toast);
    OvcpAutomation automations(&ovcp);
    ovcpGame.setAutomations([&automations](int id) {
        for (const QVariant &v : automations.instances())
            if (v.toMap().value("id").toInt() == id)
                return v.toMap().value("title").toString();
        return QString();
    });
    QObject::connect(&automations, &OvcpAutomation::refused, &ovcpViews, &OvcpViews::toast);
    // the Spotify sign in through the OVCP server (SP-03): the browser's address goes to it
    QObject::connect(&ovcpViews, &OvcpViews::changed, &catcher, [&] { catcher.setActive(ovcpViews.spotify().value("state").toString() == "login"); });
    QObject::connect(&catcher, &SpotifyCatcher::redirected, &ovcpViews, [&](const QString &u) { ovcpViews.spotifyCode(u); });
    QObject::connect(&ovcpViews, &OvcpViews::openLogin, &util, [&](const QString &u) { util.openUrl(u); });

    // the headphones on this computer, over the network (#90)
    DeskSound deskSound(&ovcp, &ovcpGame, &settings);
    // a few songs of this computer's own, for when the box is gone (#404)
    LocalPlay localPlay(&ovcp, &ovcpGame, &settings);

    // the beat, and a goal's burst (#406)
    Pulse pulse(&ovcp, &ovcpGame, &settings, &util);
    // the controllers added in Setup (#435): Stream Decks (SD-11), DJ controllers over MIDI (#273) and ShuttlePROs (#384), driven
    // from the In-game view on the same connection
    Controls controls(&ovcp, &ovcpGame, &settings);
    controls.setPulse(&pulse);
    controls.setAlert([&] { return automations.deckAlert(); }, [&] { automations.closeAlert(automations.deckAlert().value("id").toString()); });
    QObject::connect(&app, &QCoreApplication::aboutToQuit, &controls, &Controls::stop);
    QObject::connect(&controls, &Controls::toast, &ovcpViews, &OvcpViews::toast);
    controls.setGameTypes(&gameTypes);
    // Settings › Server: another OVCP server
    QObject::connect(&settings, &Settings::ovcpAddressChanged, &ovcp, [&] { ovcp.setAddress(settings.ovcpAddress()); });

    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "AppSettings", &settings);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "Util", &util);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "Names", &names);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "Ovcp", &ovcp);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "Covers", &covers);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "Controls", &controls);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "OvcpLog", &ovcpView);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "OvcpCompletion", &completer);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "OvcpGame", &ovcpGame);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "OvcpViews", &ovcpViews);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "DeskSound", &deskSound);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "LocalPlay", &localPlay);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "GameTypes", &gameTypes);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "Venues", &venues);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "Admin", &admin);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "Automations", &automations);
    qmlRegisterSingletonInstance("Ovdj.Core", 1, 0, "Pulse", &pulse);
    qmlRegisterType<SoundLandscape>("Ovdj.Core", 1, 0, "SoundLandscape");
    qmlRegisterType<LevelMeter>("Ovdj.Core", 1, 0, "LevelMeter");
    qmlRegisterUncreatableType<KeyedModel>("Ovdj.Core", 1, 0, "KeyedModel", "made by OvcpGame");

    QQmlApplicationEngine qml;
    qml.addImageProvider("ovcpart", new OvcpArtProvider);
    qml.addImageProvider("ovcpmark", new OvcpMarkProvider);
    qml.addImageProvider("ovcpicon", new OvcpIconProvider);
    qml.addImageProvider("ovcpcrest", new OvcpCrestProvider);
    qml.addImageProvider("ovcpbg", new OvcpBackgroundProvider);
    QObject::connect(&settings, &Settings::languageChanged, &qml, [&] {
        language.use(settings.language());
        qml.retranslate();
        ovcpGame.retell(); // and the views and the deck, which follow it
        ovcp.askState(); // what the server told, in this language
    });
    int wrong = 0; // what the engine warns of, for --check; it prints it itself
    QObject::connect(&qml, &QQmlEngine::warnings, &app, [&](const QList<QQmlError> &l) { wrong += int(l.size()); });
    qml.loadFromModule("Ovdj", "Main");
    if (qml.rootObjects().isEmpty())
        return 1;
    if (cli.isSet(checkOpt)) {
        for (const char *view : {"in-game", "planning", "tracks", "mixer", "automation", "sessions", "settings", "in-game"}) {
            qml.rootObjects().first()->setProperty("view", view);
            for (QDeadlineTimer t(200); !t.hasExpired();)
                app.processEvents(QEventLoop::AllEvents, 20);
        }
        if (wrong)
            qCritical("--check: %d faults in the pages", wrong);
        return wrong ? 1 : 0;
    }
    auto *window = qobject_cast<QQuickWindow *>(qml.rootObjects().first());

    std::unique_ptr<Automation> automation;
    if (cli.isSet(autoOpt)) {
        bool ok = false;
        const quint16 port = cli.value(autoOpt).toUShort(&ok);
        automation = std::make_unique<Automation>(window, &settings);
        automation->util = &util;
        automation->ovcp = &ovcp;
        automation->ovcpLog = &ovcpView;
        automation->controls = &controls;
        if (!ok || !automation->listen(port)) {
            qCritical("--automation: cannot listen on 127.0.0.1:%s", qPrintable(cli.value(autoOpt)));
            return 2;
        }
        qInfo("automation: 127.0.0.1:%d", automation->port());
    }

    ovcp.start();
    controls.start();
    if (cli.isSet(termOpt))
        QMetaObject::invokeMethod(window, "toggleTerminal");
    return app.exec();
}
