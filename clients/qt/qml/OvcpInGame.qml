import QtQuick
import QtQuick.Controls
import Ovdj.Core

// In-game on OVCP (issue #14, DC-21 to DC-33): the reference look of the approved mockups (design/ux/14-*.png), the
// behaviour of the web screen (clients/ovcp-web). It draws only from the server (OvcpGame); no layer numbers, channels
// or OVCP terms show (DC-22).
Rectangle {
    id: screen
    objectName: "ovcp-ingame"
    color: OvcpLook.light ? "#eee8d5" : "#0b1a20"
    focus: true
    /// Go to another view of the app (Planning, Tracks…), on the same server.
    signal go(string view)
    property alias bar: top
    /// What the bar at the bottom (#419) takes now. The shortcuts leave its room free always, so that none moves when music starts.
    property int barRoom: 0
    readonly property int barH: 52
    // the shortcuts come in one after the other (#236); they take presses all the while
    property real entering: 1
    NumberAnimation { id: come; target: screen; property: "entering"; from: 0; to: 1; duration: 150 }
    function enter() { if (Util.animate) come.restart() }
    /// How far shortcut `i` of `n` has come in, 0 to 1: each takes 90 ms, all of them 150.
    function came(i, n) { const q = Math.max(0, Math.min(1, (entering * 150 - i * Math.min(10, 60 / Math.max(1, n))) / 90)); return 1 - Math.pow(1 - q, 3) }
    Component.onCompleted: enter()
    // it is kept while another page is shown (#416), and rests
    property bool here: true
    onHereChanged: here ? enter() : leave()
    function leave() {
        GameTypes.editDone(true) // what was dragged is kept, as with Done
        for (let i = 0; i < 4 && escaped(); ++i) ; // nothing is open over it when it is shown again
    }
    /// Esc closes what is open over the screen first: the editing, as Cancel does (#255), the headphones' sliders or the
    /// score's editor (#216): true when it did.
    function escaped() {
        if (shortcut.escaped()) return true
        if (GameTypes.editing) { if (!editor.item || !editor.item.escaped()) GameTypes.editDone(false); return true }
        if (top.escaped()) return true
        const was = score.visible
        if (was) OvcpGame.closeScoreEditor()
        return was
    }
    readonly property bool small: height < 800
    readonly property bool offline: !OvcpGame.up

    // F1–F8 play the shortcuts, Space does what a press of the playing one does (#152), Esc stops the music
    Keys.onPressed: (e) => {
        if (e.modifiers & (Qt.ControlModifier | Qt.AltModifier)) return
        if (e.key >= Qt.Key_F1 && e.key <= Qt.Key_F8) { OvcpGame.tapSlot(e.key - Qt.Key_F1); e.accepted = true }
        else if (e.key === Qt.Key_Space) { OvcpGame.space(); e.accepted = true }
        else if (e.key === Qt.Key_Escape) { if (!screen.escaped()) OvcpGame.stopMusic(); e.accepted = true }
    }

    OvcpBackdrop { objectName: "ingame-background"; anchors.fill: parent }
    OvcpTopBar { id: top; width: parent.width; z: 6; open: true; edits: true }
    OvcpNav { id: nav; y: top.height; height: parent.height - y; z: 5; view: "in-game"; onGo: (v) => screen.go(v) }

    // ---------- what the arena hears, from Now playing up behind the bar ----------
    Item {
        visible: play.visible
        x: nav.width; width: parent.width - x; height: top.height + play.padT + np.height
        opacity: screen.offline ? .35 : 1
        Rectangle { x: -nav.width; width: screen.width; height: parent.height + 30
                    gradient: Gradient { GradientStop { position: 0; color: OvcpLook.bar } GradientStop { position: .6; color: OvcpLook.bar } GradientStop { position: 1; color: "transparent" } } }
        SoundLandscape { objectName: "ovcp-landscape"; source: Ovcp; light: OvcpLook.light
                         opacity: moving ? 1 : .3; Behavior on opacity { NumberAnimation { duration: 600 } }
                         x: play.padL + np.height; width: np.width - np.height - meter.width - 14; height: parent.height }
    }

    // ---------- the stage ----------
    Item {
        id: stage
        x: nav.width; y: top.height
        width: parent.width - x; height: parent.height - y
        Item {
            id: play
            width: parent.width
            height: !sheet.visible ? parent.height - 32 - screen.barH : sheet.mode === "collapsed" ? sheet.y - screen.barH : sheet.mode === "open" ? sheet.y : parent.height
            opacity: screen.offline ? .35 : 1
            enabled: !screen.offline
            visible: !(sheet.visible && sheet.mode === "max")
            readonly property int padL: 20
            readonly property int padT: screen.small ? 14 : 16
            readonly property int padB: screen.small ? 10 : 12

            // now playing
            Rectangle {
                id: np
                objectName: "ovcp-np"
                x: play.padL; y: play.padT; width: play.width - 2 * play.padL; height: 108
                color: "transparent"
                readonly property var n: OvcpGame.now
                OvcpFadeCover {
                    id: npCover
                    objectName: "ovcp-np-cover"
                    fade: () => np.n.fade || 0
                    visible: AppSettings.covers
                    anchors.verticalCenter: parent.verticalCenter; width: visible ? 96 : 0; height: 96; radius: 10; side: 96
                    song: np.n.has ? np.n.clip : ""
                    Rectangle { anchors.fill: parent; radius: 10; visible: !np.n.has; color: OvcpLook.light ? "#e6dfc8" : Qt.rgba(26 / 255, 49 / 255, 56 / 255, .8) }
                }
                // how loud the arena is (#109): not for Spotify, whose sound is never measured
                LevelMeter {
                    id: meter
                    objectName: "ovcp-meter"
                    source: Ovcp; channel: OvcpGame.music; light: OvcpLook.light
                    target: OvcpGame.loudnessOn ? OvcpGame.loudness : 0
                    width: 118; height: 118; anchors.right: parent.right; anchors.verticalCenter: npCover.verticalCenter
                    visible: !(np.n.has && (np.n.clip || "").match(/^(spotify|venue):/))
                    scale: !screen.visible ? 1 : 1 + .035 * (Pulse.frame, Pulse.at(np.n.addr || "")) // on the beat (#406)
                }
                Item {
                    anchors.left: npCover.right; anchors.leftMargin: npCover.visible ? 18 : 0; anchors.right: meter.left; anchors.rightMargin: 14
                    anchors.top: parent.top; anchors.topMargin: 6; height: parent.height - 28
                    Row {
                        id: npTop
                        width: parent.width; spacing: 12
                        Text { id: npTitle; style: Text.Outline; styleColor: OvcpLook.bg; objectName: "ovcp-np-title"; text: np.n.title || qsTr("Nothing playing"); textFormat: Text.PlainText; elide: Text.ElideRight
                               width: Math.min(implicitWidth, parent.width - npLane.width - npRight.width - 40)
                               color: np.n.has ? OvcpLook.text : OvcpLook.mute; font.family: OvcpLook.font; font.pixelSize: 25; font.weight: np.n.has ? Font.Bold : Font.Medium }
                        Text { id: npLane; objectName: "ovcp-np-lane"; style: Text.Outline; styleColor: OvcpLook.bg; text: np.n.lane || ""; textFormat: Text.PlainText; color: OvcpLook.home; font.family: OvcpLook.font; font.pixelSize: 16
                               font.weight: Font.DemiBold; anchors.baseline: npTitle.baseline }
                    }
                    // what the scripts tell (#414): it covers no text and no key; a press closes it here, and it goes by itself
                    Row {
                        id: told
                        objectName: "ovcp-alerts"
                        readonly property int count: Math.min(2, Automations.alerts.length)
                        visible: count > 0
                        y: 38; spacing: 12
                        Repeater {
                            model: told.count
                            Rectangle {
                                id: one
                                required property int index
                                readonly property var is: Automations.alerts[index] || ({})
                                property string text: is.text || ""
                                objectName: "ovcp-alert-" + index
                                width: Math.min((told.parent.width - 12 * (told.count - 1)) / told.count, 16 + 34 + alText.implicitWidth + (alTime.visible ? alTime.width + 14 : 0) + 40)
                                height: 46; radius: 10
                                color: shut.containsMouse ? Qt.lighter(OvcpLook.home, 1.08) : OvcpLook.home
                                OvcpIcon { x: 14; anchors.verticalCenter: parent.verticalCenter; size: 22; stroke: 2; name: "bell"; color: OvcpLook.bg }
                                Text { id: alTime; objectName: "ovcp-alert-time-" + one.index; x: 46; anchors.verticalCenter: parent.verticalCenter; visible: text !== ""; text: one.is.time || ""
                                       color: OvcpLook.bg; font.family: OvcpLook.font; font.pixelSize: 26; font.weight: Font.Bold; font.features: ({ "tnum": 1 }) }
                                Text { id: alText; x: alTime.visible ? alTime.x + alTime.width + 14 : 46; width: one.width - x - 38; height: parent.height; verticalAlignment: Text.AlignVCenter
                                       text: one.text; textFormat: Text.PlainText; elide: Text.ElideRight; color: OvcpLook.bg; font.family: OvcpLook.font; font.weight: Font.Bold
                                       font.pixelSize: 19; fontSizeMode: Text.HorizontalFit; minimumPixelSize: 14 }
                                OvcpIcon { anchors.right: parent.right; anchors.rightMargin: 12; anchors.verticalCenter: parent.verticalCenter; size: 15; stroke: 2.6; name: "M6 6l12 12M18 6L6 18"; color: OvcpLook.bg }
                                Hit { id: shut; space: false; onClicked: Automations.closeAlert(one.is.id) }
                            }
                        }
                    }
                    Row {
                        id: npRight
                        anchors.right: parent.right; spacing: 12
                        Text { objectName: "ovcp-np-time"; style: Text.Outline; styleColor: OvcpLook.bg; text: np.n.time || ""; color: OvcpLook.text; font.family: OvcpLook.font; font.pixelSize: 20; font.weight: Font.DemiBold
                               anchors.verticalCenter: parent.verticalCenter }
                    }
                }
            }

            // the shortcuts (#351), on a grid of 6 × 3 cells, or 6 × 4: those that play, Announce and the transitions
            Item {
                id: grid
                objectName: "ovcp-pads"
                x: play.padL; y: np.y + np.height + 10
                width: play.width - 2 * play.padL; height: play.height - y - play.padB
                readonly property int gap: screen.small ? 12 : 14
                readonly property real cellW: (width - 5 * gap) / 6
                readonly property real cellH: (height - (OvcpGame.gridRows - 1) * gap) / OvcpGame.gridRows
                Repeater {
                    model: OvcpGame.pads
                    OvcpPad {
                        required property int index
                        required property real col
                        required property real row
                        required property real across
                        required property real down
                        x: col * (grid.cellW + grid.gap); y: row * (grid.cellH + grid.gap)
                        width: across * (grid.cellW + grid.gap) - grid.gap; height: down * (grid.cellH + grid.gap) - grid.gap
                        readonly property real came: screen.came(index, OvcpGame.pads.count)
                        opacity: came; transform: Translate { y: (1 - came) * 26 }
                    }
                }
                Repeater {
                    model: OvcpGame.buttons
                    OvcpButton {
                        // a quarter of a low row is too small to hit: the free one under it is its too (#419)
                        readonly property bool tall: small && below && grid.cellH < 110
                        most: tall ? 60 : 1000
                        required property real col
                        required property real row
                        required property real across
                        required property real down
                        x: col * (grid.cellW + grid.gap); y: row * (grid.cellH + grid.gap)
                        width: across * (grid.cellW + grid.gap) - grid.gap; height: (tall ? 1 : down) * (grid.cellH + grid.gap) - grid.gap
                    }
                }
                // a server with no pads (or no channels) says so; with channels, the standard game type in one click (#49)
                Rectangle {
                    objectName: "ovcp-nosetup"
                    visible: OvcpGame.setupNote !== ""
                    width: 4 * (grid.cellW + grid.gap) - grid.gap; height: 120; radius: 14
                    color: OvcpLook.panel; border.color: OvcpLook.line; border.width: 1.5
                    Column {
                        anchors.centerIn: parent; spacing: 14
                        Text { objectName: "ovcp-nosetup-text"; text: OvcpGame.setupNote; color: OvcpLook.text; font.family: OvcpLook.font; font.pixelSize: 19
                               anchors.horizontalCenter: parent.horizontalCenter }
                        OvcpPress {
                            objectName: "ovcp-loadstd"
                            visible: OvcpGame.empty
                            key: "loadstd"; radius: 10
                            width: std.implicitWidth + 40; height: 44
                            anchors.horizontalCenter: parent.horizontalCenter
                            property string text: std.text
                            onTapped: GameTypes.loadStandard()
                            Rectangle { anchors.fill: parent; radius: 10; color: OvcpLook.acc }
                            Text { id: std; anchors.centerIn: parent; text: qsTr("Load the standard game type"); color: OvcpLook.onacc
                                   font.family: OvcpLook.font; font.pixelSize: 17; font.weight: Font.DemiBold }
                        }
                    }
                }
            }

            Loader {
                id: editor
                active: GameTypes.editing
                x: play.padL; y: np.y; z: 20; width: play.width - 2 * play.padL; height: play.height - y - play.padB
                onLoaded: if (sheet.mode === "max") OvcpGame.setSheetMode("open") // else it is all behind the Game sheet
                sourceComponent: Component { EditInGame { under: grid.y - np.y; cellW: grid.cellW; gap: grid.gap
                    onDialog: id => id ? shortcut.openEdit(id) : shortcut.openNew(); onGo: view => screen.go(view) } }
            }
        }

        OvcpSheet {
            id: sheet
            visible: !!OvcpGame.sheet.show
            stage: stage
            ring: ring
            width: parent.width
            under: screen.barRoom
            y: mode === "max" ? 0 : parent.height - whole
            z: 3
            opacity: screen.offline ? .35 : 1
            Rectangle { visible: sheet.mode === "max"; anchors.fill: parent; z: -1
                gradient: Gradient { GradientStop { position: 0; color: Qt.rgba(15 / 255, 36 / 255, 43 / 255, .96) } GradientStop { position: 38 / sheet.height; color: "#0d1f26" } } }
        }
    }

    // no Game sheet: the score alone, where its strip would be
    Item {
        visible: !sheet.visible
        x: nav.width; width: parent.width - x; height: 32; y: parent.height - height; z: 4
        opacity: screen.offline ? .35 : 1; enabled: !screen.offline
        Loader { active: !sheet.visible; anchors.horizontalCenter: parent.horizontalCenter; anchors.bottom: parent.bottom; sourceComponent: Component { OvcpScoreTab { } } }
    }
    OvcpScoreEditor { id: score; z: 12; x: nav.width + (parent.width - nav.width - width) / 2
                     y: sheet.visible && sheet.mode === "max" ? top.height + 46 : stage.y + (sheet.visible ? sheet.y : stage.height - 32 - screen.barH) - height - 8 }

    // ---------- banners ----------
    Rectangle {
        id: down
        objectName: "ovcp-offline"
        visible: screen.offline
        readonly property bool stranger: Ovcp.access === "none"
        property string text: stranger ? qsTr("This computer is not paired with the server yet. Press here to pair it.") : OvcpGame.wasUp ? qsTr("Offline — reconnecting… The screen shows what it last knew.") : qsTr("Connecting to %1… The screen shows what it last knew.").arg(Names.product)
        anchors.horizontalCenter: parent.horizontalCenter; y: 84; z: 20
        width: dt.implicitWidth + 56; height: dt.implicitHeight + 28; radius: 8; color: "#e8dcb3"
        Text { id: dt; anchors.centerIn: parent; text: down.text; color: "#2e2717"; font.family: OvcpLook.font; font.pixelSize: 18; font.weight: Font.Bold }
        Hit { space: false; enabled: down.stranger; onClicked: { AppSettings.setupTab = "server"; screen.go("settings") } }
    }
    // The sound output: red while it is lost (with the standby's button, #60), calm while on standby (with the
    // button to switch back once the main output is back).
    Rectangle {
        id: sb
        objectName: "ovcp-sound-banner"
        visible: !screen.offline && (OvcpGame.sound.banner || "") !== ""
        property string text: OvcpGame.sound.banner || ""
        readonly property bool calm: OvcpGame.sound.kind === "standby"
        readonly property bool hasButton: (OvcpGame.sound.button || "") !== ""
        anchors.horizontalCenter: parent.horizontalCenter; y: 84; z: 20
        width: Math.min(sbt.implicitWidth + 40 + (hasButton ? sbb.width + 18 : 0), screen.width * .7)
        height: Math.max(sbt.implicitHeight, hasButton ? sbb.height : 0) + 18; radius: 8; color: calm ? "#e8dcb3" : OvcpLook.danger
        Text { id: sbt; anchors.left: parent.left; anchors.leftMargin: 20; anchors.verticalCenter: parent.verticalCenter
               width: Math.min(implicitWidth, sb.width - 40 - (sb.hasButton ? sbb.width + 18 : 0)); elide: Text.ElideRight; textFormat: Text.PlainText
               text: sb.text; color: sb.calm ? "#2e2717" : "white"; font.family: OvcpLook.font; font.pixelSize: 16; font.weight: Font.Bold }
        OvcpPress {
            id: sbb
            objectName: "ovcp-sound-button"
            visible: sb.hasButton
            key: OvcpGame.sound.press === "back" ? "standby-back" : "standby"; radius: 8
            property string text: OvcpGame.sound.button || ""
            anchors.right: parent.right; anchors.rightMargin: 12; anchors.verticalCenter: parent.verticalCenter
            width: sbbt.implicitWidth + 32; height: 40
            onTapped: OvcpGame.standbyPress(OvcpGame.sound.press)
            Rectangle { anchors.fill: parent; radius: 8; color: sb.calm ? "transparent" : "white"; border.color: sb.calm ? "#2e2717" : "white"; border.width: 1.5 }
            Text { id: sbbt; anchors.centerIn: parent; text: sbb.text; textFormat: Text.PlainText; color: sb.calm ? "#2e2717" : "#8a2420"
                   font.family: OvcpLook.font; font.pixelSize: 16; font.weight: Font.Bold }
        }
    }

    ShortcutDialog { id: shortcut; anchors.fill: parent; z: 45; onClosed: screen.forceActiveFocus(); onRemoved: id => { if (editor.item) editor.item.remove(id) } }
    OvcpRing { id: ring; z: 50 }

    Toast { id: toast; objectName: "ovcp-toast"; anchors.centerIn: parent; z: 60 }
    Connections { target: OvcpGame; enabled: screen.here; function onToast(t) { toast.show(t) } }
}
