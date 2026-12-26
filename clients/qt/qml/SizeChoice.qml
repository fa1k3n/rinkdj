import QtQuick
import Ovdj.Core

// XS (#419, where it is offered), S, M and L (#351): how many cells a shortcut takes. One there is no room for is grey.
Row {
    id: s
    property string named
    property string size: "S"
    property var can: ({ S: true, M: true, L: true })
    signal chosen(string size)
    Repeater {
        model: (s.can.XS || s.size === "XS" ? ["XS"] : []).concat(["S", "M", "L"])
        Rectangle {
            required property string modelData
            readonly property bool on: s.size === modelData
            readonly property bool may: on || !!s.can[modelData]
            objectName: s.named + "-" + modelData
            property string text: modelData
            width: 32; height: 32; color: on ? OvcpLook.acc : OvcpLook.menu; border.width: 1; border.color: OvcpLook.line
            Text { anchors.centerIn: parent; text: parent.modelData; color: parent.on ? OvcpLook.onacc : OvcpLook.text; opacity: parent.may ? 1 : .3; font.family: OvcpLook.font; font.pixelSize: 14; font.weight: Font.Bold }
            Hit { enabled: parent.may; onClicked: if (!parent.on) s.chosen(parent.modelData) }
        }
    }
}
