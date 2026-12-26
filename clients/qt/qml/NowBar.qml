import QtQuick
import Ovdj.Core

// The bar at the bottom of every page (#419, `design/ux/419-*.png`): what is heard in the arena, the time left, and Pause, Stop
// music and Stop now, always in the same place. There only while something is heard: a song, a sound effect, or a fade that is
// not over; a paused song too, as Resume is here. Stopping never depends on it: Esc and the decks stop without it.
Item {
    id: bar
    objectName: "now-bar"
    readonly property var n: OvcpGame.now
    readonly property bool shown: OvcpGame.up && !!n.heard
    /// What a page has to leave free for it.
    readonly property int room: shown ? height : 0
    property real gone: shown ? 0 : 1
    Behavior on gone { enabled: Util.animate; NumberAnimation { duration: 150 } }
    height: 52
    visible: gone < 1
    opacity: 1 - gone
    transform: Translate { y: bar.gone * 24 }

    Rectangle { anchors.fill: parent; color: OvcpLook.light ? "#f3ecd8" : "#0a161b" }
    MouseArea { anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.AllButtons; onWheel: w => w.accepted = true } // no press goes to the page behind
    Rectangle { width: parent.width; height: 1; color: OvcpLook.line }
    Rectangle { objectName: "now-bar-line"; y: -1; height: 3; width: parent.width * (bar.n.fraction || 0); color: OvcpLook.home }

    OvcpFadeCover { id: cover; visible: AppSettings.covers; x: 20; anchors.verticalCenter: parent.verticalCenter; width: visible ? 40 : 0; side: 40; radius: 7
                    song: bar.n.has ? bar.n.clip : bar.n.goesClip || ""; fade: () => bar.n.fade || 0 }
    Row {
        id: words
        x: cover.x + cover.width + 12; width: left.x - x - 16; height: parent.height; spacing: 12
        Text { id: title; objectName: "now-bar-title"; anchors.verticalCenter: parent.verticalCenter; width: Math.min(implicitWidth, words.width - lane.width - state.width - 24); elide: Text.ElideRight; textFormat: Text.PlainText
               text: (bar.n.has ? bar.n.title : bar.n.goes) || ""; color: OvcpLook.text; font.family: OvcpLook.font; font.pixelSize: 18; font.weight: Font.Bold }
        Text { id: lane; objectName: "now-bar-lane"; anchors.verticalCenter: parent.verticalCenter; width: Math.min(implicitWidth, words.width * .35); elide: Text.ElideRight; textFormat: Text.PlainText
               text: (bar.n.has ? bar.n.name : bar.n.goesLane) || ""; color: OvcpLook.tok(bar.n.color || "acc"); font.family: OvcpLook.font; font.pixelSize: 15; font.weight: Font.DemiBold }
        Text { id: state; objectName: "now-bar-state"; anchors.verticalCenter: parent.verticalCenter
               text: (!bar.n.has ? qsTr("Fades out") : bar.n.paused ? qsTr("Paused") : qsTr("Playing")).toUpperCase(); color: OvcpLook.home; font.family: OvcpLook.font; font.pixelSize: 12; font.weight: Font.Bold; font.letterSpacing: 1.2 }
    }
    Text { id: left; objectName: "now-bar-left"; anchors.right: keys.left; anchors.rightMargin: 20; anchors.verticalCenter: parent.verticalCenter
           text: bar.n.has ? qsTr("%1 left").arg(bar.n.left) : ""; color: OvcpLook.text; font.family: OvcpLook.font; font.pixelSize: 20; font.weight: Font.Bold; font.features: ({ "tnum": 1 }) }

    // capsules: no other control has this shape, as no other is on every page and cannot be moved
    component Capsule: OvcpPress {
        id: c
        property string text
        property string icon
        property bool cuts: false
        readonly property bool longer: text.length > 11
        width: 126; height: 44; radius: 22
        Rectangle {
            anchors.fill: parent; radius: 22
            color: c.cuts ? (OvcpLook.light ? "#ad1c17" : "#7a2326") : OvcpLook.light ? "#cfdcd8" : "#34525b"
            border.width: c.cuts ? 2 : 1; border.color: c.cuts ? (OvcpLook.light ? "#8a1512" : OvcpLook.danger) : OvcpLook.light ? "#9fb3ad" : "#46666f"
        }
        Rectangle { anchors.fill: parent; radius: 22; color: "white"; opacity: over.hovered ? .1 : 0 }
        HoverHandler { id: over }
        Row {
            anchors.centerIn: parent; spacing: c.longer ? 5 : 8; opacity: c.enabled ? 1 : .45
            readonly property color ink: c.cuts ? "#ffffff" : OvcpLook.text
            OvcpIcon { anchors.verticalCenter: parent.verticalCenter; name: c.icon; size: c.longer ? 15 : 19; stroke: 2.6; color: parent.ink }
            Text { anchors.verticalCenter: parent.verticalCenter; text: c.text; color: parent.ink; font.family: OvcpLook.font; font.pixelSize: c.longer ? 13 : 15; font.weight: Font.Bold }
        }
    }
    Row {
        id: keys
        anchors.right: parent.right; anchors.rightMargin: 20; anchors.verticalCenter: parent.verticalCenter; spacing: 12
        Capsule { objectName: "ovcp-pause"; key: "pause"; enabled: !!bar.n.has; icon: bar.n.paused ? "M8 6l11 6-11 6z" : "M9 6v12M15 6v12"; text: bar.n.paused ? qsTr("Resume") : qsTr("Pause"); onTapped: OvcpGame.pauseResume() }
        Capsule { objectName: "ovcp-stop"; key: "stop"; icon: "stop"; text: qsTr("Stop music"); onTapped: OvcpGame.stopMusic() }
        Capsule { objectName: "ovcp-stopnow"; key: "stopnow"; icon: "cut"; cuts: true; text: qsTr("Stop now"); onTapped: OvcpGame.stopNow() }
    }
}
