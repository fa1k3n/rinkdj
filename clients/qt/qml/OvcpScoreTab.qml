import QtQuick
import Ovdj.Core

// The score in the Game sheet's strip (DC-59): the teams, the score, the period and its clock, power play and running
// penalties. A tap opens the score by hand.
Rectangle {
    id: tab
    objectName: "ovcp-score"
    readonly property var s: OvcpGame.score
    height: 32; width: row.implicitWidth + 32; radius: 9
    color: "#241d0c"; border.color: "#8a7440"
    Rectangle { anchors.bottom: parent.bottom; x: 1; width: parent.width - 2; height: 10; color: parent.color } // square bottom
    component Word: Text { textFormat: Text.PlainText; color: "#f4ecd2"; font.family: OvcpLook.font; anchors.verticalCenter: parent ? parent.verticalCenter : undefined }
    component Pen: Rectangle {
        property string text
        property bool pp: false
        height: 21; width: pt.implicitWidth + 14; radius: 5
        color: pp ? OvcpLook.brownt : "#e58bb7"
        anchors.verticalCenter: parent ? parent.verticalCenter : undefined
        Text { id: pt; anchors.centerIn: parent; text: parent.text; color: parent.pp ? OvcpLook.brown : "#2a1220"; font.family: OvcpLook.font; font.pixelSize: 12; font.weight: Font.Bold }
    }
    component Crest: Image {
        property string side
        property string code
        width: 24; height: 24; sourceSize: Qt.size(88, 88); anchors.verticalCenter: parent ? parent.verticalCenter : undefined
        source: "image://ovcpcrest/" + side + "/" + encodeURIComponent(code)
    }
    Row {
        id: row
        x: 16; height: parent.height; spacing: 11
        Pen { visible: !!tab.s.ppHome; pp: true; text: "PP" }
        Repeater { model: tab.s.penHome || []; Pen { required property string modelData; text: modelData } }
        Word { objectName: "ovcp-score-homecode"; text: tab.s.homeCode || qsTr("HOME"); font.pixelSize: 16; font.weight: Font.DemiBold }
        Crest { side: "home"; code: tab.s.homeCode || qsTr("HOME") }
        Word { objectName: "ovcp-score-home"; text: tab.s.home ?? 0; font.pixelSize: 21; font.weight: Font.Bold }
        Word { objectName: "ovcp-period"; text: tab.s.top || ""; color: "#cfc29a"; font.pixelSize: 13; font.weight: Font.Medium }
        Word { objectName: "ovcp-clock"; visible: text !== "––:––"; text: tab.s.clock || "––:––"; color: "#5fe0d4"; font.pixelSize: 19; font.weight: Font.DemiBold; font.features: { "tnum": 1 } }
        // where it comes from; yellow when OVR has not answered, and OVR's own score when it has another one
        Word { objectName: "ovcp-score-source"; text: tab.s.source || ""; color: tab.s.warn ? "#d8b24a" : "#a89c74"; font.pixelSize: 12
               font.weight: tab.s.warn ? Font.Bold : Font.Medium }
        Rectangle {
            visible: !!tab.s.record
            height: 21; width: rec.implicitWidth + 14; radius: 5; color: "transparent"; border.color: "#d8b24a"
            anchors.verticalCenter: parent.verticalCenter
            Text { id: rec; objectName: "ovcp-score-record"; anchors.centerIn: parent; text: tab.s.record || ""; color: "#d8b24a"; font.family: OvcpLook.font; font.pixelSize: 12; font.weight: Font.Bold }
        }
        Word { objectName: "ovcp-score-away"; text: tab.s.away ?? 0; font.pixelSize: 21; font.weight: Font.Bold }
        Crest { side: "away"; code: tab.s.awayCode || qsTr("AWAY") }
        Word { objectName: "ovcp-score-awaycode"; text: tab.s.awayCode || qsTr("AWAY"); font.pixelSize: 16; font.weight: Font.DemiBold }
        Repeater { model: tab.s.penAway || []; Pen { required property string modelData; text: modelData } }
        Pen { visible: !!tab.s.ppAway; pp: true; text: "PP" }
    }
    Hit { space: false; onClicked: OvcpGame.toggleScoreEditor() }
}
