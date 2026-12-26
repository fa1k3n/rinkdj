import QtQuick
import Ovdj.Core

// A shortcut of In-game that plays no lane (#351): Announce, a transition to arm (#419), Stop music or Stop now, as an S,
// an M or an L; or as an XS, a square with its symbol alone, which the free space round it presses too.
OvcpPress {
    id: b
    required property string sid
    required property string kind
    required property string arg
    required property string name
    required property string icon
    required property string color
    required property var more
    required property bool small
    required property bool below // the quarter under an XS is free
    required property bool lit // it is the transition that is armed
    objectName: "ovcp-" + sid
    key: kind === "announce" ? "ann" : "pad:" + sid
    property real most: 1000 // an XS is at most so large
    reach: small ? 6 : 0 // to the middle of the gap to the next
    readonly property bool talks: kind === "announce"
    readonly property bool on: talks && !!OvcpGame.announce.on
    readonly property bool arms: kind === "arm"
    readonly property bool cuts: kind === "stopnow"
    readonly property bool large: height >= 200
    readonly property color ink: on ? OvcpLook.onalert : lit ? OvcpLook.onarmed : cuts ? OvcpLook.stopnow : OvcpLook.text
    readonly property string title: talks ? (on || !name ? OvcpGame.announce.title || qsTr("Announce") : name) : name || (arms ? OvcpLook.transition(arg).split(",")[0] : cuts ? qsTr("Stop now") : qsTr("Stop music"))
    readonly property string sub: talks ? OvcpGame.announce.sub || "" : arms ? (lit && arg !== "next" ? qsTr("Armed") : arg === "next" ? OvcpLook.transition(OvcpGame.transition.kind || "cut").split(",")[0] : (OvcpLook.transition(arg).split(", ")[1] || qsTr("The new song at once"))) : cuts ? qsTr("Cuts all sound at once") : qsTr("Fades out")
    property string text: title
    // held (Announce while held, or with a microphone, #158): letting go is then no press of the same
    onPressedChanged: OvcpGame.hold(sid, pressed)
    onTapped: OvcpGame.press(sid)

    // XS
    Rectangle {
        objectName: b.objectName + "-xs"
        visible: b.small
        anchors.centerIn: parent; width: Math.min(b.width, b.height, b.most); height: width; radius: 11
        color: b.lit ? OvcpLook.armed : near.hovered ? Qt.lighter(OvcpLook.panel, 1.25) : OvcpLook.panel; border.width: 2; border.color: b.lit ? OvcpLook.armed : OvcpLook.line
        Rectangle { visible: b.lit; z: -1; anchors.fill: parent; anchors.margins: -5; radius: 16; color: OvcpLook.armed; opacity: .16 }
        OvcpIcon { objectName: b.small ? b.objectName + "-icon" : ""; anchors.centerIn: parent; name: b.icon || "stop"; size: Math.round(parent.width * .6); stroke: 2; color: b.lit ? OvcpLook.onarmed : b.color ? OvcpLook.tok(b.color) : OvcpLook.text }
    }
    HoverHandler { id: near }
    HoverTip { shown: b.small && near.hovered; text: b.name || (b.arms ? OvcpLook.transition(b.arg) : b.title) }
    Rectangle {
        visible: !b.small
        anchors.fill: parent; radius: 13
        border.width: b.talks ? 2 : 1.5
        border.color: b.on ? OvcpLook.alert : b.lit ? OvcpLook.armed : b.cuts ? Qt.rgba(224 / 255, 96 / 255, 90 / 255, .75) : b.talks ? OvcpLook.acc : OvcpLook.line
        gradient: Gradient {
            GradientStop { position: 0; color: b.on ? OvcpLook.alert : b.lit ? OvcpLook.armed : b.talks ? OvcpLook.annTop : b.cuts && over.hovered ? Qt.rgba(224 / 255, 96 / 255, 90 / 255, .18) : OvcpLook.panel }
            GradientStop { position: 1; color: b.on ? OvcpLook.alert : b.lit ? OvcpLook.armed : b.talks ? OvcpLook.annBottom : b.cuts && over.hovered ? Qt.rgba(224 / 255, 96 / 255, 90 / 255, .18) : OvcpLook.panel }
        }
        HoverHandler { id: over }
    }
    Column {
        visible: !b.small
        anchors.centerIn: parent; spacing: b.large ? 6 : 3
        OvcpIcon { objectName: b.objectName + "-icon"; visible: b.height >= 92; anchors.horizontalCenter: parent.horizontalCenter; size: b.large ? 48 : 26; stroke: b.large ? 1.6 : 1.9; color: b.ink
                   name: b.icon || (b.talks ? "mic" : b.cuts ? "cut" : "stop") }
        Text { anchors.horizontalCenter: parent.horizontalCenter; width: Math.min(implicitWidth, b.width - 16); elide: Text.ElideRight; textFormat: Text.PlainText
               text: b.title; color: b.ink; font.family: OvcpLook.font; font.pixelSize: b.large ? 30 : b.height < 60 ? 17 : 20; font.weight: Font.Bold }
        Text { objectName: b.objectName + "-sub"; visible: b.height >= 60; anchors.horizontalCenter: parent.horizontalCenter; width: Math.min(implicitWidth, b.width - 18)
               text: b.sub; textFormat: Text.PlainText; wrapMode: Text.WordWrap; maximumLineCount: 2; elide: Text.ElideRight; lineHeight: .95; horizontalAlignment: Text.AlignHCenter
               color: b.on || b.lit ? b.ink : b.cuts ? OvcpLook.stopnow2 : b.talks ? OvcpLook.annsub : OvcpLook.mute; font.family: OvcpLook.font; font.pixelSize: b.large ? 16 : 14 }
        // how late the arena hears it: from about 50 ms on it is hard to talk
        Text { objectName: b.talks ? "ovcp-voice-delay" : ""; visible: b.talks && !!OvcpGame.announce.talks && DeskSound.voiceDelay > 0; anchors.horizontalCenter: parent.horizontalCenter
               text: DeskSound.voiceDelay > 55 ? qsTr("Heard %1 ms late").arg(DeskSound.voiceDelay) : qsTr("Heard after %1 ms").arg(DeskSound.voiceDelay)
               color: OvcpLook.onalert; font.family: OvcpLook.font; font.pixelSize: 14; font.weight: DeskSound.voiceDelay > 55 ? Font.Bold : Font.Normal }
    }
    // what else it does
    Row {
        visible: !b.small
        anchors.right: parent.right; anchors.top: parent.top; anchors.margins: 8; spacing: 5
        Repeater { model: b.more; OvcpIcon { required property var modelData; name: modelData.icon; size: 17; color: OvcpLook.tok(modelData.color) } }
    }
    // the voice, so that a silent microphone is seen
    Rectangle {
        objectName: b.talks ? "ovcp-voice-level" : ""
        visible: b.talks && !!OvcpGame.announce.talks
        x: 14; width: parent.width - 28; height: 5; radius: 3; anchors.bottom: parent.bottom; anchors.bottomMargin: 10; color: Qt.alpha(OvcpLook.onalert, .25)
        Rectangle { height: 5; radius: 3; color: OvcpLook.onalert; opacity: DeskSound.micOpen ? 1 : .4; width: parent.width * Math.max(0, Math.min(1, (DeskSound.micLevel + 60) / 60)) }
    }
}
