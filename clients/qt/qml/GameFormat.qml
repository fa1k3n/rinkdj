import QtQuick
import Ovdj.Core

// How the game is played (#289): its periods, their length, the intermission, overtime and shootout. Chosen in Sessions,
// under the teams; the server's own formats and the venue's, which are made and changed here.
Column {
    id: f
    readonly property var now: OvcpViews.format
    // one that came with a game type, or is taken from the list, is still how this game is played (#454)
    readonly property var all: now.name && !OvcpViews.formats.some(o => o.name === now.name) ? OvcpViews.formats.concat([now]) : OvcpViews.formats
    /// The form is open; `was`: the format it changes, "" for a new one.
    property bool open: false
    property string was: ""
    property int periods: 3
    property string over: "open" // "none", "open" (there is one) or a length
    property bool shoot: true
    function edit(o) {
        was = o ? o.name : ""
        nameIn.text = was; lengthIn.text = o ? o.minutes : "20"; breakIn.text = o ? o.breakMinutes : "15"; overIn.text = o ? o.overMinutes : ""
        periods = o ? o.periods : 3; over = o && o.overtime === "none" ? "none" : "open"; shoot = o ? o.shootout : true
        open = true
        nameIn.forceActiveFocus()
    }
    spacing: 8

    component Line: Row {
        property alias label: word.text
        spacing: 8
        Txt { id: word; width: 100; px: 13; color: Rink.mute; height: 32; verticalAlignment: Text.AlignVCenter }
    }
    component Min: Txt { text: qsTr("min"); px: 13; height: 32; verticalAlignment: Text.AlignVCenter }

    Txt { text: qsTr("Game format"); u: true; px: 12; font.weight: Font.DemiBold; color: Rink.mute; topPadding: 14 }
    Flow {
        width: parent.width; spacing: 6
        Repeater {
            model: f.all.length
            Btn { required property int index
                  readonly property var o: f.all[index] || ({name: "", label: ""})
                  objectName: "format-" + index; height: 32; size: 13; text: o.label; kind: f.now.name === o.name ? "acc" : ""
                  onClicked: { f.open = false; OvcpViews.useFormat(o.name) } }
        }
        Btn { objectName: "format-own"; height: 32; size: 13; text: qsTr("+ Own…"); onClicked: f.edit(null) }
    }
    Txt { objectName: "format-says"; visible: text !== ""; width: parent.width; wrapMode: Text.WordWrap; elide: Text.ElideNone; px: 13; text: f.now.says || "" }
    Btn { objectName: "format-change"; visible: !f.open && f.now.own === true; height: 30; size: 13; text: qsTr("Change it…"); onClicked: f.edit(f.now) }
    Column {
        visible: f.open
        width: parent.width; spacing: 6
        Line { label: qsTr("Name"); Field { id: nameIn; objectName: "format-name"; width: f.width - 108; height: 32; maximumLength: 30; enabled: f.was === "" } }
        Line { label: qsTr("Periods")
            Repeater { model: 4; Btn { required property int index; objectName: "format-periods-" + (index + 1); height: 32; text: index + 1; kind: f.periods === index + 1 ? "acc" : ""; onClicked: f.periods = index + 1 } } }
        Line { label: qsTr("Each period"); Field { id: lengthIn; objectName: "format-length"; width: 60; height: 32; validator: IntValidator { bottom: 1; top: 60 } } Min {} }
        Line { label: qsTr("Intermission"); Field { id: breakIn; objectName: "format-break"; width: 60; height: 32; validator: IntValidator { bottom: 0; top: 60 } } Min {} }
        Line { label: qsTr("Overtime")
            Btn { objectName: "format-over-none"; height: 32; text: qsTr("None"); kind: f.over === "none" ? "acc" : ""; onClicked: f.over = "none" }
            Btn { objectName: "format-over-yes"; height: 32; text: qsTr("Yes"); kind: f.over !== "none" ? "acc" : ""; onClicked: f.over = "open" }
            Field { id: overIn; objectName: "format-over"; width: 60; height: 32; enabled: f.over !== "none"; validator: IntValidator { bottom: 1; top: 60 } } Min {} }
        Line { label: qsTr("Shootout")
            Btn { objectName: "format-shoot-none"; height: 32; text: qsTr("None"); kind: f.shoot ? "" : "acc"; onClicked: f.shoot = false }
            Btn { objectName: "format-shoot-yes"; height: 32; text: qsTr("Yes"); kind: f.shoot ? "acc" : ""; onClicked: f.shoot = true } }
        Row {
            spacing: 8
            Btn { objectName: "format-save"; height: 32; kind: "acc"; text: qsTr("Save and use"); enabled: nameIn.text.trim() !== "" && lengthIn.acceptableInput && breakIn.acceptableInput
                  onClicked: { f.open = false; OvcpViews.saveFormat(nameIn.text.trim(), f.periods, +lengthIn.text, +breakIn.text, f.over === "none" ? 0 : overIn.acceptableInput ? +overIn.text : -1, f.shoot) } }
            Btn { objectName: "format-remove"; visible: f.was !== ""; height: 32; text: qsTr("Remove"); onClicked: { f.open = false; OvcpViews.removeFormat(f.was) } }
            Btn { objectName: "format-cancel"; height: 32; text: qsTr("Cancel"); onClicked: f.open = false }
        }
    }
}
