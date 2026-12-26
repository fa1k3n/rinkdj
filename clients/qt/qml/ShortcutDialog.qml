import QtQuick
import QtQuick.Controls.Basic
import Ovdj.Core

// A shortcut's setup (#351, `design/ux/351b-04` to `-07`): its name and look, and what it does when it is pressed. A draft until Save.
Item {
    id: d
    objectName: "shortcut-dialog"
    property string of // "": a new one
    property bool shown: false
    property var now: ({ name: "", icon: "", color: "", size: "S", actions: [] })
    property string open_: "" // "add", or which action's choices are open, by its place
    property string wrong: ""
    readonly property var icons: ["tcut", "tfade", "tbeat", "puck", "net", "whistle", "bolt", "pause", "loop", "horn", "drum", "bell", "crowd", "trophy", "flag", "star", "clock", "mic"]
    readonly property var colors: ["#f0a050", "#5fe0d4", "#e58bb7", "#f0c94a", "#a99cf0", "#4ad07a", "#f08a6a"]
    readonly property var runs: Automations.instances.filter(a => a.runs)
    readonly property var verbs: ({ play: [qsTr("Play a lane"), "music"], run: [qsTr("Run an automation"), "automation"], announce: [qsTr("Announce"), "mic"], arm: [qsTr("Arm a transition"), "tfade"],
                                    stop: [qsTr("Stop music"), "stop"], stopnow: [qsTr("Stop now"), "cut"] })
    // the lane it shows gives it its name and look, as long as it has none of its own
    readonly property var first: { const a = now.actions.find(x => x.kind === "play"); return a ? OvcpViews.lanes.find(l => l.addr === a.arg) || null : null }
    readonly property var look: ({ name: name.text.trim() || (first ? first.name : now.actions.length ? now.actions[0].kind === "run" ? choiceName(now.actions[0]) : now.actions[0].kind === "arm" ? OvcpLook.transition(now.actions[0].arg) : verbs[now.actions[0].kind][0] : ""),
                                   icon: now.icon || (first ? first.icon : now.actions.length ? iconOf(now.actions[0]) : "music"), color: now.color || (first ? first.color : "acc") })
    signal closed()

    function openNew() { of = ""; begin({ name: "", icon: "", color: "", size: "S", actions: [] }); open_ = "add" }
    function openEdit(id) { const b = GameTypes.blocks.find(x => x.id === id); if (!b) return; of = id; begin({ name: b.own, icon: b.ownIcon, color: b.ownColor, size: b.size, actions: b.actions }) }
    function begin(as) { now = as; open_ = ""; wrong = ""; shown = true; name.text = as.name; name.forceActiveFocus() }
    function set(what) { now = Object.assign({}, now, what); wrong = "" }
    function close() { if (!shown) return; shown = false; closed() }
    function escaped() { if (!shown) return false; if (open_) open_ = ""; else close(); return true }
    function save() { set({ name: name.text.trim() }); const why = GameTypes.setBlock(of, now); if (why) wrong = why; else close() }
    function choices(kind) {
        return kind === "play" ? OvcpViews.lanes.map(l => ({ arg: l.addr, name: l.name, icon: l.icon, color: l.color }))
             : kind === "run" ? runs.map(a => ({ arg: String(a.id), name: a.title, icon: "automation", color: "acc" }))
             : kind === "announce" ? [{ arg: "hold", name: qsTr("While held") }, { arg: "toggle", name: qsTr("On and off") }]
             : kind === "arm" ? [{ arg: "cut", name: qsTr("Cut"), icon: "tcut" }, { arg: "crossfade", name: qsTr("Crossfade"), icon: "tfade" }, { arg: "beat", name: qsTr("On the beat"), icon: "tbeat" }, { arg: "next", name: qsTr("The next in turn"), icon: "loop" }] : []
    }
    // a transition's length: its second word (#419)
    function lengths(a) { const is = a && a.kind === "arm" ? a.arg.split(" ")[0] : ""; return is === "crossfade" ? [1, 2, 4, 6, 8, 12].map(s => ({ arg: String(s * 1000), name: qsTr("%1 s").arg(s) })) : is === "beat" ? [4, 8, 16, 32].map(n => ({ arg: String(n), name: qsTr("%1 beats").arg(n) })) : [] }
    function lengthName(a) { const n = a.arg.split(" ")[1]; const l = lengths(a).find(x => x.arg === n); return l ? l.name : a.arg.startsWith("crossfade") ? qsTr("%1 s").arg(n / 1000) : qsTr("%1 beats").arg(n) }
    function iconOf(a) { const c = a.kind === "arm" ? choices("arm").find(x => x.arg === a.arg.split(" ")[0]) : null; return c ? c.icon : verbs[a.kind][1] }
    readonly property bool maySmall: now.actions.length > 0 && !now.actions.some(a => ["play", "announce", "stopnow"].indexOf(a.kind) >= 0)
    function choiceName(a) { const c = choices(a.kind).find(x => x.arg === (a.kind === "arm" ? a.arg.split(" ")[0] : a.arg)); return c ? c.name : a.kind === "run" ? qsTr("one that is gone") : "" }
    function add(kind) { const c = choices(kind); set({ actions: now.actions.concat([{ kind: kind, arg: kind === "announce" ? "toggle" : kind === "arm" ? "crossfade 4000" : c.length ? c[0].arg : "" }]), size: kind === "arm" && !of && !now.actions.length ? "XS" : now.size }); fits(); open_ = c.length > 1 ? String(now.actions.length - 1) : "" }
    function fits() { if (now.size === "XS" && !maySmall) set({ size: "S" }) }
    function setLength(i, n) { const a = now.actions.slice(); a[i] = { kind: "arm", arg: a[i].arg.split(" ")[0] + " " + n }; set({ actions: a }); open_ = "" }
    function put(i, arg) { if (now.actions[i].kind === "arm") arg = arg === "crossfade" ? "crossfade 4000" : arg === "beat" ? "beat 8" : arg
                           const a = now.actions.slice(); a[i] = { kind: a[i].kind, arg: arg }; set({ actions: a }); open_ = "" }
    function drop(i) { const a = now.actions.slice(); a.splice(i, 1); set({ actions: a }); fits(); open_ = "" }
    visible: shown
    Connections { target: GameTypes; function onDraftChanged() { if (d.shown && !GameTypes.editing) d.close() } }
    Keys.onEscapePressed: escaped()

    Rectangle { anchors.fill: parent; color: OvcpLook.bg; opacity: .6 }
    MouseArea { anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.AllButtons; onWheel: w => w.accepted = true }
    Rectangle {
        anchors.horizontalCenter: parent.horizontalCenter; y: Math.max(8, (parent.height - 84 - height) / 2); width: Math.min(866, parent.width - 24); height: Math.min(612, parent.height - 100); radius: 12; color: OvcpLook.menu; border.width: 1; border.color: OvcpLook.line
        MouseArea { anchors.fill: parent; onClicked: d.open_ = "" }
        Txt { objectName: "shortcut-title"; x: 20; y: 18; px: 21; font.weight: Font.Bold; color: Rink.strong; text: d.of ? qsTr("Edit shortcut") : qsTr("New shortcut") }
        Flickable {
            id: page
            x: 20; y: 56; width: 520; height: parent.height - y - 70; contentHeight: opened.visible ? Math.max(col.height, opened.y + opened.height + 4) : col.height; clip: true; boundsBehavior: Flickable.StopAtBounds
            // what is opened is seen whole: it is under the last lines
            Connections { target: d; function onOpen_Changed() { Qt.callLater(page.follow) } }
            onContentHeightChanged: Qt.callLater(page.follow)
            function follow() { contentY = d.open_ ? Math.max(0, contentHeight - height) : 0 }
            Column {
                id: col
                width: parent.width; spacing: 8
                Txt { text: qsTr("Name"); px: 12; color: Rink.mute }
                Field { id: name; objectName: "shortcut-name"; width: parent.width; maximumLength: 60; placeholderText: d.look.name || qsTr("Name"); onTextEdited: d.set({ name: text }); onAccepted: d.save(); Keys.onEscapePressed: d.escaped() }
                Txt { text: qsTr("Icon"); px: 12; color: Rink.mute; topPadding: 6 }
                Flow { width: 396; spacing: 6
                    Repeater { model: d.icons
                        Rectangle { required property string modelData
                            objectName: "shortcut-icon-" + modelData
                            readonly property bool on: d.look.icon === modelData
                            width: 38; height: 36; radius: 8; color: on ? OvcpLook.panel : "transparent"; border.width: 1; border.color: on ? OvcpLook.acc : OvcpLook.line
                            OvcpIcon { anchors.centerIn: parent; name: parent.modelData; size: 21; color: parent.on ? OvcpLook.tok(d.look.color) : OvcpLook.text }
                            Hit { onClicked: d.set({ icon: parent.modelData }) } } } }
                Txt { text: qsTr("Colour"); px: 12; color: Rink.mute; topPadding: 6 }
                Row { spacing: 12
                    Repeater { model: d.colors
                        Rectangle { required property string modelData
                            objectName: "shortcut-color-" + modelData.slice(1)
                            width: 28; height: 28; radius: 14; color: modelData; border.width: d.look.color === modelData ? 3 : 0; border.color: Rink.strong
                            Hit { onClicked: d.set({ color: parent.modelData }) } } } }
                Txt { text: qsTr("When it is pressed"); px: 12; color: Rink.mute; topPadding: 10 }
                Repeater {
                    model: Rows { of: d.now.actions.length }
                    Rectangle {
                        id: act
                        required property int index
                        readonly property var is: d.now.actions[index] || ({ kind: "stop", arg: "" })
                        readonly property bool timed: d.lengths(is).length > 0
                        readonly property bool picks: d.choices(is.kind).length > 0
                        width: col.width; height: 54; radius: 10; color: OvcpLook.bg; border.width: 1; border.color: OvcpLook.line
                        Txt { x: 12; anchors.verticalCenter: parent.verticalCenter; text: act.index + 1; color: Rink.mute }
                        OvcpIcon { x: 34; anchors.verticalCenter: parent.verticalCenter; name: d.iconOf(act.is); size: 21; color: act.is.kind === "stopnow" ? OvcpLook.stopnow : OvcpLook.acc }
                        Txt { objectName: "shortcut-action-" + act.index; x: 66; width: 156; anchors.verticalCenter: parent.verticalCenter; text: d.verbs[act.is.kind][0]; font.weight: Font.DemiBold; color: Rink.strong }
                        Rectangle {
                            objectName: "shortcut-action-" + act.index + "-choice"
                            property string text: d.choiceName(act.is)
                            visible: act.picks; x: 226; width: parent.width - x - 48 - (act.timed ? 98 : 0); height: 34; anchors.verticalCenter: parent.verticalCenter; radius: 8; color: OvcpLook.panel; border.width: 1; border.color: OvcpLook.line
                            Txt { x: 10; width: parent.width - 40; height: parent.height; text: parent.text; font.weight: Font.DemiBold; color: Rink.strong }
                            OvcpIcon { anchors.right: parent.right; anchors.rightMargin: 8; anchors.verticalCenter: parent.verticalCenter; name: "M7 10l5 5 5-5"; size: 17; color: OvcpLook.mute }
                            Hit { onClicked: d.open_ = d.open_ === String(act.index) ? "" : String(act.index) }
                        }
                        Rectangle {
                            objectName: "shortcut-action-" + act.index + "-length"
                            property string text: act.timed ? d.lengthName(act.is) : ""
                            visible: act.timed; anchors.right: parent.right; anchors.rightMargin: 48; width: 90; height: 34; anchors.verticalCenter: parent.verticalCenter; radius: 8; color: OvcpLook.panel; border.width: 1; border.color: OvcpLook.line
                            Txt { x: 10; width: parent.width - 34; height: parent.height; text: parent.text; font.weight: Font.DemiBold; color: Rink.strong }
                            OvcpIcon { anchors.right: parent.right; anchors.rightMargin: 6; anchors.verticalCenter: parent.verticalCenter; name: "M7 10l5 5 5-5"; size: 17; color: OvcpLook.mute }
                            Hit { onClicked: d.open_ = d.open_ === act.index + "n" ? "" : act.index + "n" }
                        }
                        Item { objectName: "shortcut-action-" + act.index + "-drop"; anchors.right: parent.right; width: 42; height: parent.height
                            OvcpIcon { anchors.centerIn: parent; name: "M6 6l12 12M18 6L6 18"; size: 16; color: OvcpLook.mute }
                            Hit { onClicked: d.drop(act.index) } }
                    }
                }
                Item { id: adds; width: parent.width; height: 34
                    Btn { id: plus; objectName: "shortcut-add"; height: 32; size: 13; text: qsTr("+ Add an action"); enabled: d.now.actions.length < 6; onClicked: d.open_ = d.open_ === "add" ? "" : "add" } }
            }
            // in the page itself, not hanging out of the line that opened it: what hangs out of one gets no clicks when it is shown later
            Pick {
                id: opened
                readonly property bool add: d.open_ === "add"
                readonly property int line: add ? -1 : parseInt(d.open_ || "-1")
                readonly property bool sub: d.open_.endsWith("n") // the length
                readonly property var is: d.now.actions[line] || null
                visible: add || !!is
                x: add ? 0 : sub ? col.width - 138 : 226; width: add ? 250 : sub ? 130 : col.width - 226 - 48
                y: add ? adds.y + 36 : adds.y - (d.now.actions.length - line) * (54 + col.spacing) + 46
                named: add ? "shortcut-add" : "shortcut-pick"; at: !is ? "" : is.kind !== "arm" ? is.arg : is.arg.split(" ")[sub ? 1 : 0] || ""
                of: is ? (sub ? d.lengths(is) : d.choices(is.kind)) : ["play", "run", "announce", "arm", "stop", "stopnow"].filter(k => (k !== "run" || d.runs.length) && (k === "play" || k === "run" || !d.now.actions.some(a => a.kind === k)))
                    .map(k => ({ arg: k, name: d.verbs[k][0], icon: d.verbs[k][1], color: k === "stopnow" ? String(OvcpLook.stopnow) : "acc" }))
                onPicked: arg => { if (add) d.add(arg); else if (sub) d.setLength(line, arg); else d.put(line, arg) }
            }
        }
        Column {
            x: 580; y: 56; width: parent.width - x - 24; spacing: 8
            Txt { text: qsTr("As it looks in In-game"); px: 12; color: Rink.mute }
            Rectangle {
                readonly property bool mini: d.now.size === "XS"
                width: mini ? 74 : d.now.size === "S" ? Math.min(194, parent.width) : parent.width; height: mini ? 74 : d.now.size === "L" ? 230 : 144; radius: 13; color: OvcpLook.panel; border.width: 1.5; border.color: OvcpLook.line; clip: true
                OvcpFadeCover { visible: !!song && AppSettings.covers; anchors.right: parent.right; side: parent.height; soft: "left"; radius: 11; readonly property var next: d.first ? d.first.mixes.find(m => m.st !== "x") : null; song: next && next.songs.length ? next.songs[0].clip : ""; fade: () => 0 }
                OvcpIcon { x: parent.mini ? 17 : 14; y: parent.mini ? 17 : 13; name: d.look.icon; size: parent.mini ? 40 : 28; color: parent.mini && !d.now.color ? OvcpLook.text : OvcpLook.tok(d.look.color) }
                Row { anchors.right: parent.right; anchors.top: parent.top; anchors.margins: 9; spacing: 5
                    Repeater { model: d.now.actions.filter((a, i) => d.first ? i !== d.now.actions.findIndex(x => x.kind === "play") : i > 0); OvcpIcon { required property var modelData; name: d.iconOf(modelData); size: 17; color: OvcpLook.text } } }
                Text { objectName: "shortcut-preview"; visible: !parent.mini; x: 14; width: parent.width - 28; anchors.bottom: parent.bottom; anchors.bottomMargin: 12; elide: Text.ElideRight; textFormat: Text.PlainText; text: d.look.name; color: OvcpLook.text; font.family: OvcpLook.font; font.pixelSize: 21; font.weight: Font.Bold }
            }
            Item { width: parent.width; height: 40
                Txt { anchors.verticalCenter: parent.verticalCenter; text: qsTr("Size"); px: 12; color: Rink.mute }
                SizeChoice { anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter; named: "shortcut-size"; size: d.now.size; can: ({ XS: d.maySmall, S: true, M: true, L: true }); onChosen: z => d.set({ size: z }) } }
            Txt { width: parent.width; wrapMode: Text.WordWrap; elide: Text.ElideNone; px: 13; color: Rink.mute
                  text: d.now.actions.some(a => a.kind === "announce") ? qsTr("Announce lowers the music to the level set in Setup, and brings it back. With this computer's microphone on it is always held.")
                      : d.now.actions.some(a => a.kind === "arm") ? qsTr("The next shortcut you press comes in this way. It is lit while it is armed, and stays armed until another is.") + (d.now.size === "XS" ? "\n\n" + qsTr("XS shows the symbol only. S has the name too.") : "")
                      : d.now.actions.length > 1 ? qsTr("It shows the first lane it plays. The small signs say what else it does. Everything starts at the same moment.")
                      : d.first ? qsTr("It shows the first lane it plays: the cover, what is next, and when it plays.") : "" }
            Txt { objectName: "shortcut-wrong"; visible: d.wrong !== ""; width: parent.width; wrapMode: Text.WordWrap; elide: Text.ElideNone; px: 14; color: Rink.warn; text: d.wrong }
        }
        Btn { objectName: "shortcut-remove"; visible: d.of !== ""; x: 20; anchors.bottom: parent.bottom; anchors.bottomMargin: 16; border.color: Rink.danger; text: qsTr("Remove from In-game"); onClicked: { const id = d.of; d.close(); d.removed(id) } }
        Row { anchors.right: parent.right; anchors.bottom: parent.bottom; anchors.margins: 16; spacing: 10
            Btn { objectName: "shortcut-cancel"; text: qsTr("Cancel"); onClicked: d.close() }
            Btn { objectName: "shortcut-save"; kind: "acc"; enabled: d.now.actions.length > 0; text: qsTr("Save"); onClicked: d.save() } }
    }
    signal removed(string id)

    // a list to choose from, under what opened it
    component Pick: Rectangle {
        id: pick
        property string named
        property var of: []
        property string at
        signal picked(string arg)
        height: Math.min(200, list.height + 12); radius: 10; color: OvcpLook.menu; border.width: 1; border.color: OvcpLook.acc
        Flickable {
            anchors.fill: parent; anchors.margins: 6; clip: true; boundsBehavior: Flickable.StopAtBounds; contentHeight: list.height
            ScrollBar.vertical: ScrollBar { width: 6; policy: list.height > pick.height ? ScrollBar.AlwaysOn : ScrollBar.AlwaysOff }
            Column {
                id: list
                width: parent.width
                Repeater { model: pick.of
                    Rectangle {
                        required property var modelData
                        objectName: pick.named + "-" + modelData.arg
                        property string text: modelData.name
                        width: list.width; height: 36; radius: 7; color: pm.containsMouse ? OvcpLook.panel : "transparent"
                        OvcpIcon { visible: !!parent.modelData.icon; x: 8; anchors.verticalCenter: parent.verticalCenter; name: parent.modelData.icon || "music"; size: 19; color: OvcpLook.tok(parent.modelData.color || "acc") }
                        Txt { x: parent.modelData.icon ? 36 : 10; width: parent.width - x - 8; height: parent.height; text: parent.text; color: Rink.strong; font.weight: parent.modelData.arg === pick.at ? Font.Bold : Font.Medium }
                        Hit { id: pm; onClicked: pick.picked(parent.modelData.arg) }
                    }
                }
            }
        }
    }
}
