import QtQuick
import QtQuick.Controls
import Ovdj.Core

// The Game sheet (DC-27 to DC-30): a dock at the bottom of In-game with the game's events and line-ups from OVR, on
// khaki paper. Tabs on its top-left edge; on its right the link's state and collapse, default size and maximize.
Item {
    id: sheet
    objectName: "ovcp-sheet"
    property OvcpRing ring: null
    readonly property var s: OvcpGame.sheet
    readonly property string mode: s.mode || "open"
    readonly property string tab: s.tab || ""
    /// The stage it sits in (for its height).
    property Item stage: parent
    readonly property int stripH: 32
    /// The bar at the bottom of the page (#419) is under an open sheet, whose top stays where it is.
    property int under: 0
    // open: the strip and the paper together are the sheet's height, as on the web screen
    readonly property int whole: mode === "collapsed" ? stripH : mode === "max" ? stage.height : (s, OvcpGame.sheetHeight(stage.height, Window.window ? Window.window.height : 800)) // `s`: asked again when its handle is dragged
    height: whole - (mode === "collapsed" ? 0 : under)

    component Tab: Rectangle {
        id: t
        property string tabName
        property string label
        property string small: ""
        property bool dot: false
        property int badge: 0
        readonly property bool on: sheet.tab === tabName
        objectName: "ovcp-tab-" + tabName
        property string text: label
        width: row.implicitWidth + 30; height: on ? 31 : 29
        anchors.bottom: parent.bottom
        radius: 9
        color: on ? OvcpLook.paper : OvcpLook.brown
        border.color: OvcpLook.brownline; border.width: 1
        Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 10; color: parent.color; border.width: 0 } // square bottom
        Row {
            id: row
            anchors.centerIn: parent; anchors.verticalCenterOffset: 1
            spacing: 9
            Text { text: t.label; color: t.on ? OvcpLook.ink : OvcpLook.brownt; font.family: OvcpLook.mono; font.pixelSize: 15; font.weight: Font.Bold
                   anchors.verticalCenter: parent.verticalCenter }
            Text { visible: t.small !== ""; text: t.small; color: t.on ? OvcpLook.ink : OvcpLook.brownt; opacity: .75
                   font.family: OvcpLook.mono; font.pixelSize: 12; anchors.verticalCenter: parent.verticalCenter }
            Rectangle { visible: t.dot; width: 8; height: 8; radius: 4; color: "#d8a24a"; anchors.verticalCenter: parent.verticalCenter }
            Rectangle {
                objectName: "ovcp-badge"
                property string text: String(t.badge)
                visible: t.badge > 0; height: 21; width: Math.max(21, bt.implicitWidth + 12); radius: 11; color: OvcpLook.danger
                anchors.verticalCenter: parent.verticalCenter
                Text { id: bt; anchors.centerIn: parent; text: t.badge; color: "white"; font.family: OvcpLook.font; font.pixelSize: 13; font.weight: Font.Bold }
            }
        }
        Hit { space: false; onClicked: OvcpGame.selectTab(t.tabName) }
    }

    component SizeButton: Rectangle {
        id: b
        property string size
        objectName: "ovcp-sheet-" + size
        width: 32; height: 28; radius: 5
        color: sheet.mode === size ? "#4a3f2a" : hover.hovered ? "#3c3322" : "transparent"
        HoverHandler { id: hover }
        Rectangle {
            anchors.centerIn: parent; width: 16; height: 14; radius: 2; color: "transparent"; border.color: OvcpLook.brownt; border.width: 1.6
            Rectangle { visible: b.size !== "collapsed"; anchors.bottom: parent.bottom; width: parent.width; height: b.size === "max" ? parent.height : 6
                        radius: 1; color: OvcpLook.brownt }
            Rectangle { visible: b.size === "collapsed"; x: 3; y: 10; width: 10; height: 2; color: OvcpLook.brownt }
        }
        Hit { space: false; onClicked: OvcpGame.setSheetMode(b.size) }
    }

    // ---------- the strip: tabs, grip, the controls ----------
    Item {
        id: strip
        width: parent.width; height: sheet.stripH
        Row {
            id: tabs
            x: 20; height: parent.height; spacing: 5
            Tab { tabName: "events"; label: qsTr("Events"); badge: sheet.s.badge || 0 }
            Tab { tabName: "home"; label: qsTr("Home"); small: sheet.s.homeCode || ""; dot: !!sheet.s.homeDot }
            Tab { tabName: "away"; label: qsTr("Away"); small: sheet.s.awayCode || ""; dot: !!sheet.s.awayDot }
            Tab { tabName: "officials"; label: qsTr("Officials") }
        }
        Rectangle {
            id: grip
            objectName: "ovcp-sheet-grip"
            visible: sheet.mode === "open"
            // between the score and the controls
            readonly property real room: ctl.x - (score.x + score.width * score.scale)
            x: ctl.x - room / 2 - width / 2; anchors.bottom: parent.bottom
            opacity: room > 44 ? 1 : 0
            width: Math.max(24, Math.min(84, room - 12)); height: 16; radius: 8; color: OvcpLook.brown; border.color: OvcpLook.brownline
            Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 8; color: parent.color }
            Column { anchors.centerIn: parent; spacing: 3
                Rectangle { width: grip.width * .4; height: 2; radius: 1; color: "#b8aa80" } Rectangle { width: grip.width * .4; height: 2; radius: 1; color: "#b8aa80" } }
            MouseArea { anchors.fill: parent; cursorShape: Qt.SizeVerCursor; property real y0; property int h0
                onPressed: (m) => { y0 = mapToItem(null, m.x, m.y).y; h0 = sheet.whole }
                onPositionChanged: (m) => OvcpGame.setSheetHeight(Math.round(h0 - (mapToItem(null, m.x, m.y).y - y0))) }
        }
        OvcpScoreTab {
            id: score
            readonly property real from: tabs.x + tabs.width + 10
            readonly property real room: ctl.x - 10 - from
            scale: Math.min(1, room / width); transformOrigin: Item.BottomLeft
            x: from + Math.max(0, Math.min((room - width) / 2, strip.width / 2 - width / 2 - from)); anchors.bottom: parent.bottom
        }
        Rectangle {
            id: ctl
            anchors.right: parent.right; anchors.rightMargin: 20; anchors.bottom: parent.bottom
            height: 30; width: ctlRow.implicitWidth + 20; radius: 9
            color: OvcpLook.brown; border.color: OvcpLook.brownline
            Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 10; color: parent.color }
            Row {
                id: ctlRow
                anchors.verticalCenter: parent.verticalCenter; x: 14
                spacing: 4
                // a dot only when something is missing: the connection is told of once, in the bar
                Rectangle { visible: OvcpGame.live.startsWith("wait"); width: 8; height: 8; radius: 4; anchors.verticalCenter: parent.verticalCenter; color: "#d8b24a" }
                Text { objectName: "ovcp-sheet-live"; text: OvcpGame.live.split("|")[1] || ""; color: "#cfc29a"; leftPadding: 4; rightPadding: 8
                       font.family: OvcpLook.mono; font.pixelSize: 14; font.weight: Font.DemiBold; anchors.verticalCenter: parent.verticalCenter }
                SizeButton { size: "collapsed"; anchors.verticalCenter: parent.verticalCenter }
                SizeButton { size: "open"; anchors.verticalCenter: parent.verticalCenter }
                SizeButton { size: "max"; anchors.verticalCenter: parent.verticalCenter }
            }
        }
    }

    // ---------- the paper ----------
    Rectangle {
        id: paper
        anchors.top: strip.bottom; anchors.bottom: parent.bottom
        width: parent.width
        color: OvcpLook.paper
        Rectangle { width: parent.width; height: 1; color: "#e6dcb8" }
        // the top edge drags too
        MouseArea { visible: sheet.mode === "open"; width: parent.width; height: 7; y: -3; z: 5; cursorShape: Qt.SizeVerCursor
            property real y0; property int h0
            onPressed: (m) => { y0 = mapToItem(null, m.x, m.y).y; h0 = sheet.whole }
            onPositionChanged: (m) => OvcpGame.setSheetHeight(Math.round(h0 - (mapToItem(null, m.x, m.y).y - y0))) }

        // Events
        Item {
            id: eventsPane
            visible: sheet.tab === "events"
            anchors.fill: parent
            ListView {
                id: rows
                objectName: "ovcp-events"
                anchors.top: parent.top; anchors.bottom: foot.top; width: parent.width
                clip: true
                model: OvcpGame.events
                boundsBehavior: Flickable.StopAtBounds
                // newest at the bottom: few rows sit at the bottom
                topMargin: Math.max(0, height - contentHeight)
                ScrollBar.vertical: ScrollBar { }
                onCountChanged: Qt.callLater(positionViewAtEnd)
                onHeightChanged: Qt.callLater(positionViewAtEnd)
                Component.onCompleted: positionViewAtEnd()
                delegate: OvcpSheetRow {
                    id: er
                    required property string eid
                    required property string clock
                    required property string type
                    required property string team
                    required property string who
                    required property string more
                    required property string tag
                    required property string change
                    required property bool read
                    required property bool next
                    objectName: "ovcp-row-" + eid
                    property string text: [clock, type, team, who, more].join(" ")
                    width: rows.width
                    rowKey: "e:" + eid
                    ring: sheet.ring
                    struck: read; cursorRow: next
                    rowh: 46
                    readonly property int fs: (Window.window && Window.window.height < 800) ? 20 : 21
                    Row {
                        x: 38; height: parent.height; width: parent.width - 56
                        clip: true
                        Text { width: 86; text: er.clock; anchors.verticalCenter: parent.verticalCenter; font.strikeout: er.read
                               color: OvcpLook.ink; font.family: OvcpLook.mono; font.pixelSize: er.fs; font.weight: Font.Bold }
                        Text { width: 150; text: er.type; anchors.verticalCenter: parent.verticalCenter; font.strikeout: er.read; font.letterSpacing: 1.2
                               color: OvcpLook.ink; font.family: OvcpLook.mono; font.pixelSize: er.fs; font.weight: Font.Bold }
                        Text { width: 78; text: er.team; anchors.verticalCenter: parent.verticalCenter; font.strikeout: er.read
                               color: OvcpLook.ink; font.family: OvcpLook.mono; font.pixelSize: er.fs; font.weight: Font.Bold }
                        Text { text: er.who; anchors.verticalCenter: parent.verticalCenter; font.strikeout: er.read; textFormat: Text.PlainText
                               color: OvcpLook.ink; font.family: OvcpLook.mono; font.pixelSize: er.fs; font.weight: Font.Bold }
                        Text { text: er.more ? (er.who ? " " : "") + er.more : ""; anchors.verticalCenter: parent.verticalCenter; font.strikeout: er.read
                               textFormat: Text.PlainText; color: "#4a3f2a"; font.family: OvcpLook.mono; font.pixelSize: er.fs; font.weight: Font.Medium }
                        Text { visible: er.next; text: "▌"; leftPadding: 4; color: OvcpLook.ink; font.pixelSize: er.fs; anchors.verticalCenter: parent.verticalCenter }
                        Item { width: er.tag ? 10 : 0; height: 1 }
                        Rectangle { visible: er.tag !== ""; anchors.verticalCenter: parent.verticalCenter; height: 20; width: tg.implicitWidth + 12; radius: 4
                                    color: "transparent"; border.color: OvcpLook.ink; border.width: 1.5
                            Text { id: tg; anchors.centerIn: parent; text: er.tag; color: OvcpLook.ink; font.family: OvcpLook.mono; font.pixelSize: 12; font.weight: Font.Bold } }
                        Item { width: er.change ? 10 : 0; height: 1 }
                        Rectangle { visible: er.change !== ""; anchors.verticalCenter: parent.verticalCenter; height: 20; width: ch.implicitWidth + 12; radius: 4
                                    color: OvcpLook.brown
                            Text { id: ch; anchors.centerIn: parent; text: er.change; color: OvcpLook.brownt; font.family: OvcpLook.mono; font.pixelSize: 12; font.weight: Font.Bold } }
                    }
                }
            }
            Text { visible: rows.count === 0; x: 38; y: 14; text: sheet.s.empty || ""; color: OvcpLook.inkmute; font.family: OvcpLook.mono; font.pixelSize: 15 }
            Rectangle {
                id: foot
                anchors.bottom: parent.bottom; width: parent.width; height: 31; color: "transparent"
                Rectangle { width: parent.width; height: 1; color: OvcpLook.rule }
                Text { x: 18; anchors.verticalCenter: parent.verticalCenter; text: qsTr("Newest at the bottom. Click a row when it has been read out · hold 3 s to undo.")
                       color: OvcpLook.brownline; font.family: OvcpLook.mono; font.pixelSize: 13; font.weight: Font.DemiBold }
                Text { objectName: "ovcp-unread"; anchors.right: parent.right; anchors.rightMargin: 18; anchors.verticalCenter: parent.verticalCenter
                       text: qsTr("%1 not read").arg(sheet.s.unread || 0); color: OvcpLook.brownline; font.family: OvcpLook.mono; font.pixelSize: 13; font.weight: Font.DemiBold }
            }
        }

        // A line-up: Home, Away or Officials
        Item {
            id: luPane
            visible: sheet.tab !== "" && sheet.tab !== "events"
            anchors.fill: parent
            readonly property var msg: sheet.s.msg || ({})
            readonly property bool hasRows: OvcpGame.lineup.count > 0
            Flickable {
                id: luFlick
                visible: luPane.hasRows
                anchors.top: parent.top; anchors.bottom: luFoot.top; width: parent.width
                clip: true
                contentHeight: Math.max(col0.height, col1.height)
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: ScrollBar { }
                Repeater {
                    model: 2
                    Column {
                        id: colItem
                        required property int index
                        x: index * luFlick.width / 2
                        width: sheet.mode === "max" ? luFlick.width / 2 : luFlick.width
                        visible: index === 0 || sheet.mode === "max"
                        Component.onCompleted: { if (index === 0) luFlick.col0 = colItem; else luFlick.col1 = colItem }
                        Repeater {
                            model: OvcpGame.lineup
                            Item {
                                id: lr
                                required property string key
                                required property string kind
                                required property string label
                                required property string number
                                required property string name
                                required property string pos
                                required property bool read
                                required property bool next
                                required property int col
                                readonly property bool mine: col === colItem.index || sheet.mode !== "max"
                                width: colItem.width
                                height: mine ? (kind === "grp" ? 34 : sheet.mode === "max" ? 42 : 46) : 0
                                visible: mine
                                Item {
                                    visible: lr.kind === "grp"; anchors.fill: parent
                                    Text { x: 38; anchors.bottom: parent.bottom; anchors.bottomMargin: 5; text: lr.label; color: OvcpLook.inkmute
                                           font.family: OvcpLook.mono; font.pixelSize: 14; font.weight: Font.Bold; font.letterSpacing: 2 }
                                    Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 1; color: OvcpLook.rule }
                                }
                                OvcpSheetRow {
                                    visible: lr.kind === "row"
                                    objectName: lr.kind === "row" ? "ovcp-lu-" + lr.key : ""
                                    property string text: lr.number + " " + lr.name
                                    width: parent.width; rowh: parent.height
                                    rowKey: lr.key; struck: lr.read; cursorRow: lr.next; ring: sheet.ring
                                    Text { x: 38; width: 78; anchors.verticalCenter: parent.verticalCenter; text: lr.number; font.strikeout: lr.read
                                           color: OvcpLook.ink; font.family: OvcpLook.mono; font.pixelSize: 21; font.weight: Font.Bold }
                                    Text { x: 116; anchors.verticalCenter: parent.verticalCenter; text: lr.name + (lr.next ? " ▌" : ""); font.strikeout: lr.read
                                           width: parent.width - 116 - 170; elide: Text.ElideRight; textFormat: Text.PlainText
                                           color: OvcpLook.ink; font.family: OvcpLook.mono; font.pixelSize: 21; font.weight: Font.Bold }
                                    Text { anchors.right: parent.right; anchors.rightMargin: 18; width: 150; horizontalAlignment: Text.AlignRight
                                           anchors.verticalCenter: parent.verticalCenter; text: lr.pos; font.strikeout: lr.read; textFormat: Text.PlainText
                                           color: "#5a4c30"; font.family: OvcpLook.mono; font.pixelSize: 21; font.weight: Font.Medium }
                                }
                            }
                        }
                    }
                }
                Rectangle { visible: sheet.mode === "max"; x: luFlick.width / 2 - 1; width: 2; height: Math.max(luFlick.height, luFlick.contentHeight); color: OvcpLook.rule }
                property Item col0: Item {}
                property Item col1: Item {}
            }
            // no line-up yet
            Rectangle {
                id: luMsg
                objectName: "ovcp-lu-msg"
                property string text: (luPane.msg.title || "") + " " + (luPane.msg.text || "")
                visible: !luPane.hasRows
                anchors.top: parent.top; anchors.bottom: luFoot.top; width: parent.width
                color: "transparent"
                Rectangle { visible: !!luPane.msg.missing; width: 10; height: parent.height; color: "#b07a2a" }
                Column {
                    anchors.verticalCenter: parent.verticalCenter; x: 40; width: parent.width - 80; spacing: 10
                    Row {
                        spacing: 10
                        Rectangle { visible: !!luPane.msg.code; height: 24; width: kc.implicitWidth + 18; radius: 5; color: OvcpLook.brown; anchors.verticalCenter: parent.verticalCenter
                            Text { id: kc; anchors.centerIn: parent; text: luPane.msg.code || ""; color: OvcpLook.brownt; font.family: OvcpLook.mono; font.pixelSize: 14; font.weight: Font.Bold } }
                        Text { text: luPane.msg.title || ""; color: OvcpLook.ink; font.family: OvcpLook.mono; font.pixelSize: luPane.msg.missing ? 30 : 26; font.weight: Font.Bold }
                    }
                    Text { width: Math.min(parent.width, 900); wrapMode: Text.WordWrap; text: luPane.msg.text || ""; color: "#5a4c30"
                           font.family: OvcpLook.mono; font.pixelSize: 16; font.weight: Font.Medium; lineHeight: 1.3 }
                }
            }
            Rectangle {
                id: luFoot
                anchors.bottom: parent.bottom; width: parent.width; height: 31; color: "transparent"
                Rectangle { width: parent.width; height: 1; color: OvcpLook.rule }
                Text { x: 18; anchors.verticalCenter: parent.verticalCenter
                       text: luPane.hasRows ? qsTr("Click a row when it has been read out · hold 3 s to undo.") : (sheet.s.checked || "")
                       color: OvcpLook.brownline; font.family: OvcpLook.mono; font.pixelSize: 13; font.weight: Font.DemiBold }
                Text { anchors.right: parent.right; anchors.rightMargin: 18; anchors.verticalCenter: parent.verticalCenter
                       text: luPane.hasRows ? qsTr("%1 not read").arg(sheet.s.luUnread || 0) : (sheet.s.drop || "")
                       color: OvcpLook.brownline; font.family: OvcpLook.mono; font.pixelSize: 13; font.weight: Font.DemiBold }
            }
        }
    }
}
