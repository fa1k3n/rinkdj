import QtQuick
import QtQuick.Shapes
import Ovdj.Core

// A slot pad (DC-23): pictogram, state, cover, name and song; a tap plays it, or stops it while it plays (DC-24).
OvcpPress {
    id: pad
    required property string sid
    required property string kind
    required property var more
    required property string how // a press goes over from what plays with a crossfade, or on the beat (#419)
    required property string addr
    required property string name
    required property string st
    required property string label
    required property bool gone // the file of its next song is (#217)
    required property string song
    required property string title
    required property bool played
    required property string icon
    required property string color
    required property string then
    required property string thenIcon
    required property string thenColor
    required property bool beat
    required property bool next
    objectName: "ovcp-pad-" + sid
    key: "pad:" + sid
    property string text: name
    readonly property bool playing: st === "playing"
    // tall enough for a large cover: the state then stands over the name, out of its way
    readonly property bool roomy: height >= 180
    readonly property bool small: (Window.window ? Window.window.height : 800) < 800
    onPressedChanged: OvcpGame.hold(sid, pressed)
    onTapped: OvcpGame.press(sid)

    // the art runs out to the pad's edge and goes out softly under the words: to the left on a wide pad, else downwards
    readonly property bool across: width > height * 1.05
    Rectangle { anchors.fill: parent; radius: 13; color: OvcpLook.panel }
    Item {
        anchors.fill: parent; anchors.margins: 1.5; clip: true
        OvcpFadeCover {
            objectName: "ovcp-pad-cover-" + pad.addr
            visible: pad.song !== "" && AppSettings.covers
            anchors.right: parent.right
            side: Math.min(512, Math.round(pad.across ? parent.height : parent.width))
            // dark words on a light pad need it light under them; light words read on a cover as it is
            soft: !pad.across ? "down" : OvcpLook.light ? "corner" : "left"
            radius: 11
            song: pad.song; gray: pad.played
            fade: () => OvcpGame.fadeIn(pad.addr)
        }
    }
    Rectangle {
        visible: pad.playing
        x: 1; y: 1; height: parent.height - 2; radius: 12
        width: (parent.width - 2) * (OvcpGame.tick, OvcpGame.fill(pad.addr))
        color: Qt.rgba(240 / 255, 160 / 255, 80 / 255, .42)
    }
    Rectangle {
        anchors.fill: parent; radius: 13; color: "transparent"
        border.color: pad.playing ? OvcpLook.home : OvcpLook.line
        border.width: pad.st === "suspended" || pad.st === "coming" ? 0 : pad.playing ? 2 : 1.5
    }
    // the beat, softly, on its edge (#406)
    Rectangle {
        objectName: "ovcp-pad-beat-" + pad.addr
        readonly property real beat: pad.playing && pad.visible ? (Pulse.frame, Pulse.at(pad.addr)) : 0
        visible: beat > .01
        anchors.fill: parent; radius: 13; color: "transparent"
        border.color: OvcpLook.home; border.width: 6; opacity: .5 * beat
    }
    // a goal's song starts: one ring that grows and fades
    Rectangle {
        id: ring
        objectName: "ovcp-pad-burst-" + pad.addr
        readonly property real at: pad.visible ? (Pulse.frame, Pulse.burst(pad.addr)) : -1
        z: 20; visible: at >= 0
        anchors.centerIn: parent
        width: pad.width * (.5 + .53 * at); height: pad.height * (.5 + .55 * at); radius: 13 + 8 * at
        color: "transparent"; border.color: OvcpLook.home; border.width: 7 - 4 * at; opacity: 1 - at
    }
    // covered or paused, or a Spotify song on its way: a dashed edge
    Shape {
        visible: pad.st === "suspended" || pad.st === "coming"
        anchors.fill: parent
        preferredRendererType: Shape.CurveRenderer
        ShapePath {
            strokeColor: OvcpLook.home; strokeWidth: 1.5; fillColor: "transparent"
            strokeStyle: ShapePath.DashLine; dashPattern: [4, 3]
            PathRectangle { x: 0.75; y: 0.75; width: pad.width - 1.5; height: pad.height - 1.5; radius: 13 }
        }
    }

    // a mix: the covers of its songs overlap, the one that plays in front (DC-62)
    readonly property var mix: {
        const l = OvcpViews.lanes.find(x => x.addr === pad.addr), m = l ? l.mixes.find(x => x.st === "p") || l.mixes.find(x => x.st === "n") : null
        return m && m.songs.length > 1 ? m.songs : []
    }
    Row {
        objectName: "ovcp-pad-mix-" + pad.addr
        property int count: pad.mix.length
        visible: count > 0 && AppSettings.covers
        anchors.right: parent.right; anchors.top: parent.top; anchors.margins: 9; anchors.rightMargin: pad.how ? 52 : 9
        readonly property int side: pad.roomy ? 46 : 30
        spacing: -side * .4
        Repeater {
            model: pad.mix.slice(0, 5)
            OvcpCover {
                required property var modelData
                required property int index
                z: modelData.st === "p" ? 9 : -index
                song: modelData.clip; side: parent.side; radius: 7
                Rectangle { anchors.fill: parent; anchors.margins: -2; z: -1; radius: 9; color: parent.modelData.st === "p" ? OvcpLook.home : OvcpLook.panel }
            }
        }
    }

    // what else it does (#351)
    Row {
        objectName: "ovcp-pad-more-" + pad.sid
        property int count: pad.more.length
        visible: (count > 0 || pad.how !== "") && !inside.low
        z: 9; anchors.right: parent.right; anchors.top: parent.top; anchors.margins: 8; spacing: 5
        Rectangle { objectName: "ovcp-pad-how-" + pad.sid; property string text: pad.how; visible: pad.how !== ""; width: 36; height: 28; radius: 7; color: Qt.alpha(OvcpLook.panel, .95); border.width: 1; border.color: OvcpLook.text
            OvcpIcon { anchors.centerIn: parent; name: pad.how === "beat" ? "tbeat" : "tfade"; size: 19; color: OvcpLook.text } }
        Repeater { model: pad.more
            Rectangle { required property var modelData; width: 28; height: 28; radius: 7; color: Qt.alpha(OvcpLook.panel, .9)
                OvcpIcon { anchors.centerIn: parent; name: parent.modelData.icon; size: 17; color: OvcpLook.tok(parent.modelData.color) } } }
    }

    // what is next on it is in the headphones (#90, #215): a sign, not a button
    Rectangle {
        id: ear
        objectName: "ovcp-pad-heard-" + pad.addr
        z: 11
        visible: OvcpGame.headphones.from === pad.addr
        anchors.right: parent.right; anchors.bottom: parent.bottom; anchors.margins: 9
        width: 30; height: 30; radius: 15; color: OvcpLook.pfl
        OvcpIcon { anchors.centerIn: parent; size: 17; stroke: 2; name: "headphones"; color: OvcpLook.onpfl }
    }

    // what it goes over to, while it plays (#220, #330): beside its name where the pad is wide, else under it
    LaneThen {
        id: goes
        objectName: "ovcp-pad-then-" + pad.addr
        readonly property bool beside: pad.width > 380
        z: 10
        visible: pad.playing && pad.then !== "" && (beside || !inside.low)
        then: ({name: pad.then, onBeat: pad.beat, icon: pad.thenIcon, color: pad.thenColor}); most: beside ? 190 : pad.width - 60
        anchors.bottom: parent.bottom; anchors.bottomMargin: 8
        x: beside ? pad.width - width - 12 - (ear.visible ? ear.width + 6 : 0) : 10
    }

    Item {
        id: inside
        anchors.fill: parent
        anchors.leftMargin: pad.small ? 14 : 16; anchors.rightMargin: pad.small ? 14 : 16
        anchors.topMargin: low ? 2 : pad.small ? 10 : 11; anchors.bottomMargin: low ? 2 : pad.small ? 10 : 12
        // the icon stands out on a light cover too
        Rectangle { visible: !pad.across && pad.song !== "" && AppSettings.covers && !inside.low; anchors.centerIn: ic; width: 40; height: 40; radius: 11; color: OvcpLook.panel }
        // low and small: the state is on the song's line, so that the name is whole (#351)
        readonly property bool tight: low && pad.width < 300
        readonly property bool low: pad.height < 84 // many shortcuts: the icon, the name over the song, and the state, on a line (#264)
        OvcpIcon { id: ic; y: inside.low ? (inside.height - height) / 2 : 0; name: pad.icon; color: OvcpLook.tok(pad.color); size: inside.low ? 22 : 30 }
        Text {
            objectName: "ovcp-pad-state-" + pad.addr
            id: state
            x: inside.tight ? words.x : inside.low ? parent.width - width - (goes.visible ? goes.width + 8 : 0) : pad.roomy ? 0 : ic.width + 10
            y: inside.tight ? words.y + under.y + (under.height - height) / 2 : inside.low ? (parent.height - height) / 2 : pad.roomy ? words.y - height - 2 : 5
            visible: text !== ""
            style: inside.low ? Text.Outline : Text.Normal; styleColor: OvcpLook.panel
            text: pad.label // no time: that is the header's (#163)
            color: pad.gone ? OvcpLook.yellow : pad.next ? OvcpLook.violet : pad.st === "cued" ? OvcpLook.acc : OvcpLook.home
            width: Math.min(implicitWidth, inside.tight ? words.width : inside.low ? parent.width / 2 : parent.width - x); elide: Text.ElideRight
            font.family: OvcpLook.font; font.pixelSize: 12; font.weight: Font.Bold; font.letterSpacing: 1
        }
        Column {
            id: words
            anchors.left: parent.left; anchors.leftMargin: inside.low ? ic.width + 10 : 0
            anchors.right: parent.right; anchors.bottom: parent.bottom
            anchors.bottomMargin: inside.low ? (inside.height - height) / 2 : goes.visible && !goes.beside ? goes.height + 4 : 0
            anchors.rightMargin: Math.max(ear.visible ? ear.width : 0, inside.low && !inside.tight && state.visible ? inside.width - state.x + 6 : 0)
            spacing: 1
            Text {
                objectName: "ovcp-pad-name-" + pad.sid
                width: parent.width; elide: Text.ElideRight; textFormat: Text.PlainText; style: Text.Outline; styleColor: Qt.alpha(OvcpLook.panel, .7)
                text: pad.name
                color: pad.st === "empty" ? OvcpLook.emptyName : OvcpLook.text
                font.family: OvcpLook.font; font.pixelSize: inside.low ? OvcpLook.padName - 6 : pad.small ? OvcpLook.padName - 2 : OvcpLook.padName; font.weight: Font.Bold
            }
            Text {
                id: under
                objectName: "ovcp-pad-song-" + pad.addr
                width: parent.width; elide: Text.ElideRight; textFormat: Text.PlainText; style: Text.Outline; styleColor: Qt.alpha(OvcpLook.panel, .7)
                text: pad.title
                color: pad.playing ? OvcpLook.playingTrack : OvcpLook.mute
                opacity: inside.tight && state.visible ? 0 : pad.st === "empty" ? 0.75 : 1
                font.italic: pad.st === "empty"
                font.family: OvcpLook.font; font.pixelSize: inside.low ? OvcpLook.padTrack - 2 : OvcpLook.padTrack; font.weight: Font.Medium
            }
        }
    }
}
