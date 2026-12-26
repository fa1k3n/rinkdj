cmake_minimum_required(VERSION 3.24)
project(ovdj-desktop VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
find_package(Qt6 6.8 REQUIRED COMPONENTS Core Gui Network Qml Quick QuickControls2 Test)
# the Stream Deck on USB: the system's hidapi (hidraw), and on Windows, which has none, its source built in (#143)
if(WIN32)
    include(FetchContent)
    set(BUILD_SHARED_LIBS OFF)
    set(HIDAPI_INSTALL_TARGETS OFF)
    FetchContent_Declare(hidapi SYSTEM
        URL https://github.com/libusb/hidapi/archive/refs/tags/hidapi-0.16.0.tar.gz
        URL_HASH SHA256=bc599d295792fe515778f19ce86a49760b0ea5fc114e5258245d470609632bbf)
    FetchContent_MakeAvailable(hidapi)
    set(HIDAPI_LIB hidapi::winapi)
else()
    find_package(PkgConfig REQUIRED)
    pkg_check_modules(HIDAPI REQUIRED IMPORTED_TARGET hidapi-hidraw)
    set(HIDAPI_LIB PkgConfig::HIDAPI)
endif()
qt_standard_project_setup(REQUIRES 6.8)
# a qmldir in qml/ too, so the views there see the Rink singleton
qt_policy(SET QTP0004 NEW)

# Everything but QML and main(): the unit tests link it too.
qt_add_library(ovdj_desktop_core STATIC
    src/settings.h src/settings.cpp src/language.h src/language.cpp src/words.h
    src/util.h src/util.cpp src/names.h
    src/automation.h src/automation.cpp
    src/spotifycatcher.h src/spotifycatcher.cpp
    src/ovcpline.h src/ovcpline.cpp
    src/ovcpclient.h src/ovcpclient.cpp
    src/ovcplog.h src/ovcplog.cpp
    src/ovcpcompleter.h src/ovcpcompleter.cpp
    src/ovcprules.h src/ovcprules.cpp
    src/keyedmodel.h src/keyedmodel.cpp
    src/ovcpgame.h src/ovcpgame.cpp
    src/desksound.h src/desksound.cpp
    src/localplay.h src/localplay.cpp
    src/ovcpviews.h src/ovcpviews.cpp
    src/ovcpgametypes.h src/ovcpgametypes.cpp
    src/shortcuts.h src/shortcuts.cpp
    src/ovcpvenues.h src/ovcpvenues.cpp
    src/ovcpadmin.h src/ovcpadmin.cpp
    src/ovcpautomation.h src/ovcpautomation.cpp
    src/ovcpart.h src/ovcpart.cpp
    src/pulse.h src/pulse.cpp
    src/landscape.h src/landscape.cpp src/levelmeter.h src/levelmeter.cpp
    src/deckkeys.h src/deckkeys.cpp
    src/deckrender.h src/deckrender.cpp
    src/deckgreet.h src/deckgreet.cpp
    src/devices.h src/devices.cpp
    src/deckdevice.h src/deckdevice.cpp
    src/control.h src/control.cpp src/controls.h src/controls.cpp
    src/streamdeck.h src/streamdeck.cpp
    src/mididevice.h src/mididevice.cpp
    src/controller.h src/controller.cpp
    src/announcer.h src/announcer.cpp src/hid.h src/hid.cpp
    src/shuttledevice.h src/shuttledevice.cpp src/shuttle.h src/shuttle.cpp)
target_include_directories(ovdj_desktop_core PUBLIC src)
# the names people see are written once, in the web screen's names.js (#254)
set(NAMES_JS ${CMAKE_CURRENT_SOURCE_DIR}/../ovcp-web/names.js)
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${NAMES_JS})
foreach(name PRODUCT LONG_NAME PROTOCOL)
    file(STRINGS ${NAMES_JS} line REGEX "^const ${name} = '.+';$")
    if(NOT line MATCHES "'(.+)'")
        message(FATAL_ERROR "no ${name} in ${NAMES_JS}")
    endif()
    set(OVDJ_${name} "${CMAKE_MATCH_1}")
    target_compile_definitions(ovdj_desktop_core PUBLIC "OVDJ_${name}=\"${CMAKE_MATCH_1}\"")
endforeach()

# This computer's own sound (#90): the Rust library in sound/, built by cargo beside the server, whose crates it shares.
get_filename_component(REPO ${CMAKE_CURRENT_SOURCE_DIR}/../.. ABSOLUTE)
set(OVDJ_SOUND ${REPO}/target/release/${CMAKE_STATIC_LIBRARY_PREFIX}ovdj_desktop_sound${CMAKE_STATIC_LIBRARY_SUFFIX})
add_custom_target(ovdj_desktop_sound_lib
    COMMAND cargo build --release --locked --quiet -p ovdj-desktop-sound --lib --target-dir ${REPO}/target
    WORKING_DIRECTORY ${REPO} BYPRODUCTS ${OVDJ_SOUND} USES_TERMINAL VERBATIM)
add_library(ovdj_desktop_sound STATIC IMPORTED)
set_target_properties(ovdj_desktop_sound PROPERTIES IMPORTED_LOCATION ${OVDJ_SOUND} INTERFACE_INCLUDE_DIRECTORIES ${CMAKE_CURRENT_SOURCE_DIR}/sound)
add_dependencies(ovdj_desktop_sound ovdj_desktop_sound_lib)
if(WIN32)
    target_link_libraries(ovdj_desktop_sound INTERFACE ws2_32 userenv ntdll dbghelp ole32 oleaut32 uuid propsys avrt)
else()
    find_library(ASOUND asound REQUIRED)
    target_link_libraries(ovdj_desktop_sound INTERFACE ${ASOUND} pthread dl m)
endif()
target_link_libraries(ovdj_desktop_core PRIVATE ovdj_desktop_sound)
# a DJ controller over MIDI (#273): ALSA is linked for the sound already
if(WIN32)
    target_link_libraries(ovdj_desktop_core PRIVATE winmm)
endif()
# Qt6::Test: the automation port sends keys with modifiers through QTest, so shortcuts see them (DC-15, DC-17)
target_link_libraries(ovdj_desktop_core PUBLIC Qt6::Core Qt6::Gui Qt6::Network Qt6::Qml Qt6::Quick Qt6::Test PRIVATE ${HIDAPI_LIB})
qt_add_resources(ovdj_desktop_core "data" PREFIX "/" FILES skins.json)
qt_add_resources(ovdj_desktop_core "fonts" PREFIX "/fonts" BASE fonts FILES fonts/Antonio.ttf)
# what the server tells, in the other languages (#259): one file for this app and the web screen
qt_add_resources(ovdj_desktop_core "lang" PREFIX "/" BASE ../ovcp-web FILES ../ovcp-web/lang/engine.sv.json)
# the game types shipped with the app (#49): the web screen's, one source for both
qt_add_resources(ovdj_desktop_core "gametypes" PREFIX "/gametypes" BASE ../ovcp-web/gametypes FILES
    ../ovcp-web/gametypes/index.json ../ovcp-web/gametypes/standard.json
    ../ovcp-web/gametypes/normal-match.json ../ovcp-web/gametypes/f10-poolspel.json
    ../ovcp-web/gametypes/wrestling.json ../ovcp-web/gametypes/handball.json ../ovcp-web/gametypes/basketball.json)

# The texts in Swedish (#259, DC-110): i18n/ovdj_sv.ts, made into the app. After new texts: cmake --build … -t update_translations.
find_package(Qt6 6.8 QUIET COMPONENTS LinguistTools)
if(Qt6LinguistTools_FOUND)
    file(GLOB texts CONFIGURE_DEPENDS src/*.cpp src/*.h qml/*.qml)
    qt_add_translations(TARGETS ovdj_desktop_core TS_FILES i18n/ovdj_sv.ts RESOURCE_PREFIX /i18n
        SOURCES ${texts} LUPDATE_OPTIONS -no-obsolete -locations none)
else()
    message(WARNING "Qt's translation tools are not here (Fedora: qt6-qttools-devel): the app is built in English only")
endif()

qt_add_executable(ovdj-desktop src/main.cpp)
if(WIN32)
    # no console beside the window, and the icon and version Explorer shows
    set_target_properties(ovdj-desktop PROPERTIES WIN32_EXECUTABLE ON)
    configure_file(${CMAKE_CURRENT_SOURCE_DIR}/../../packaging/windows/ovdj.rc.in ovdj.rc @ONLY)
    target_sources(ovdj-desktop PRIVATE ${CMAKE_CURRENT_BINARY_DIR}/ovdj.rc)
endif()
target_link_libraries(ovdj-desktop PRIVATE ovdj_desktop_core Qt6::QuickControls2)
target_compile_definitions(ovdj-desktop PRIVATE PROJECT_VERSION_STRING="${PROJECT_VERSION}")
set_source_files_properties(qml/Rink.qml qml/OvcpLook.qml PROPERTIES QT_QML_SINGLETON_TYPE TRUE)
qt_add_qml_module(ovdj-desktop
    URI Ovdj
    VERSION 1.0
    QML_FILES
        qml/Main.qml qml/Rink.qml qml/Txt.qml qml/Btn.qml qml/Icon.qml qml/Panel.qml
        qml/Hit.qml qml/Toggle.qml qml/Chooser.qml qml/Field.qml qml/Toast.qml
        qml/OvcpTerminal.qml
        qml/OvcpLook.qml qml/OvcpIcon.qml qml/ovcpicons.js qml/splashart.js qml/OvcpPress.qml qml/OvcpCover.qml qml/OvcpPad.qml
        qml/OvcpRing.qml qml/OvcpSheetRow.qml qml/OvcpSheet.qml qml/OvcpInGame.qml qml/OvcpButton.qml qml/NowBar.qml qml/SizeChoice.qml qml/EditInGame.qml qml/ShortcutDialog.qml
        qml/OvcpFadeCover.qml qml/OvcpScoreTab.qml qml/OvcpBackdrop.qml qml/OvcpTopBar.qml qml/OvcpNav.qml qml/OvcpScoreEditor.qml qml/OvcpPlanningView.qml qml/OvcpTimeline.qml qml/LanePlayer.qml qml/Transport.qml qml/OvcpBin.qml qml/LaneBar.qml qml/PlayingMark.qml qml/Splash.qml qml/LaneMode.qml qml/LaneModes.qml qml/LanePfl.qml qml/HandOverSetup.qml qml/LaneThen.qml qml/LocalPlayBar.qml qml/HandOverPop.qml qml/Rows.qml qml/LaneGroups.qml qml/GroupHead.qml qml/BusButton.qml qml/HoverTip.qml qml/OvcpMixerView.qml qml/MixerStrip.qml qml/BusAdd.qml qml/OvcpMediaView.qml qml/OvcpSessionsView.qml
        qml/OvcpSettingsView.qml qml/AutomationView.qml qml/PlayersList.qml qml/WhoScored.qml qml/AdminPanels.qml qml/ControllersTab.qml qml/DeckPanels.qml qml/ControllerPanels.qml qml/ShuttlePanels.qml qml/ShuttleScroll.qml qml/GameFormat.qml qml/GameTypesPanel.qml qml/GameTypePreview.qml qml/OvrGamePanel.qml qml/LaneChip.qml qml/DeckEditor.qml
        qml/Tour.qml qml/tour.js
        qml/SongWave.qml qml/Wave.qml qml/Slide.qml qml/LookTool.qml qml/ValueField.qml qml/Grip.qml qml/LaneHead.qml qml/LaneRemove.qml qml/LaneDialog.qml qml/LaneMenu.qml
        qml/SongList.qml qml/SongFilter.qml qml/RangeSlide.qml qml/SourceMark.qml qml/VenueSong.qml qml/OvcpEar.qml)
qt_add_resources(ovdj-desktop "assets" PREFIX "/" BASE ../.. FILES ../../assets/ovdj-64.png ../../assets/ovdj-256.png)
# The OVCP In-game screen's font (Barlow, SIL OFL) and the arena picture: the web screen's (clients/ovcp-web, CREDITS.md)
qt_add_resources(ovdj-desktop "ovcplook" PREFIX "/ovcp" BASE ../ovcp-web FILES ../ovcp-web/bg/hockey.jpg ../ovcp-web/bg/bandy.jpg ../ovcp-web/bg/skating.jpg
    ../ovcp-web/bg/wrestling.jpg ../ovcp-web/bg/handball.jpg ../ovcp-web/bg/basketball.jpg ../ovcp-web/bg/hall.jpg
    ../ovcp-web/fonts/Barlow-Regular.ttf ../ovcp-web/fonts/Barlow-Medium.ttf ../ovcp-web/fonts/Barlow-SemiBold.ttf ../ovcp-web/fonts/Barlow-Bold.ttf)

install(TARGETS ovdj-desktop RUNTIME DESTINATION bin)

include(CTest)
if(BUILD_TESTING)
    add_subdirectory(tests)
endif()
