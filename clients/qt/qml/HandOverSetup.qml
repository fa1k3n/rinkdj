import QtQuick
import Ovdj.Core

// What a press of a shortcut starts, and the shortcut it goes over to (#220). In a lane's setup and in the deck's editor alike:
// it is the lane's own setting, kept with the game type. `named` begins its items' names.
Column {
    id: h
    property string addr
    property string named
    property bool brief: false // from a chip (#330): the hand-over alone, which has a button of its own to remove it
    readonly property var pad: OvcpViews.lanes.find(l => l.addr === addr) || null
    /// {then, with} of a dialog that is not saved yet (#313): changes are told by `edited`, not sent.
    property var draft: null
    signal edited(var what)
    readonly property var kept: pad && pad.then.to ? pad.then : null
    readonly property var then: !draft ? kept : draft.then.to ? draft.then : null
    readonly property var also: draft ? draft.with : pad ? pad.with : []
    // what the server says of it: once it has it
    readonly property bool known: !!then && !!kept && kept.to === then.to && kept.n === then.n && kept.beat === then.beat
    function setThen(to, n, beat) {
        if (draft) edited({ then: to ? { to: to, n: n, beat: beat } : {} })
        else GameTypes.setThen(addr, to, n, beat)
    }
    function setWith(other, on) {
        if (draft) edited({ "with": also.filter(a => a !== other).concat(on ? [other] : []) })
        else GameTypes.setWith(addr, other, on)
    }
    readonly property var others: OvcpViews.lanes.filter(l => l.addr !== addr)
    readonly property var goals: others
    /// Goes over to `to` as it is set now, else in a crossfade of 4 s.
    function go(to) { setThen(to, then ? then.n : 4000, !!then && then.beat) }
    /// Without a choice made: what comes back by itself after another (the music between), else the first there is.
    function begin() { const g = goals.find(l => l.resume) || goals[0]; if (g) go(g.addr) }
    spacing: 8

    component Head: Txt { px: 12; color: Rink.mute }

    Head { width: parent.width; text: h.brief && h.pad ? qsTr("When a song of %1 ends, it goes over to").arg(h.pad.name) : qsTr("Goes over to") }
    Flow {
        width: parent.width; spacing: 6
        Btn { objectName: h.named + "-then-none"; visible: !h.brief; height: 30; size: 13; text: qsTr("Nothing"); kind: h.then ? "" : "acc"; onClicked: h.setThen("", 0, false) }
        Repeater {
            model: h.goals
            Btn { required property var modelData
                  objectName: h.named + "-then-" + modelData.addr; height: 30; size: 13; text: modelData.name; mark: modelData.icon || "music"; tint: Rink.lane(modelData.color)
                  kind: h.then && h.then.to === modelData.addr ? "acc" : ""; onClicked: h.go(modelData.addr) }
        }
    }
    Flow {
        visible: !!h.then; width: parent.width; spacing: 6
        Btn { objectName: h.named + "-fade"; height: 30; size: 13; text: qsTr("Crossfade"); kind: h.then && !h.then.beat ? "acc" : ""
              onClicked: if (h.then.beat) h.setThen(h.then.to, 4000, false) }
        Btn { objectName: h.named + "-beat"; height: 30; size: 13; text: qsTr("On the beat"); kind: h.then && h.then.beat ? "acc" : ""
              onClicked: if (!h.then.beat) h.setThen(h.then.to, 8, true) }
        Item { width: 10; height: 30 }
        Repeater {
            model: h.then && h.then.beat ? [4, 8, 16, 32] : [0, 2000, 4000, 8000]
            Btn { required property int modelData
                  objectName: h.named + "-n-" + modelData; height: 30; size: 13
                  text: h.then && h.then.beat ? qsTr("%1 beats").arg(modelData) : modelData ? qsTr("%1 s").arg(modelData / 1000) : qsTr("At once")
                  kind: h.then && h.then.n === modelData ? "acc" : ""; onClicked: h.setThen(h.then.to, modelData, h.then.beat) }
        }
    }
    Txt { objectName: h.named + "-says"; visible: !!h.then; width: parent.width; wrapMode: Text.WordWrap; elide: Text.ElideNone; px: 12
          color: h.known && (!h.kept.can || h.kept.beat && !h.kept.onBeat) ? Rink.warn : Rink.mute
          text: !h.then ? "" : (!h.known ? (h.then.beat ? qsTr("When it is saved, it says how the songs that are next will meet. ") : "") : !h.kept.can ? h.kept.says + ". " : h.kept.beat ? qsTr("The songs that are next: %1. ").arg(h.kept.how) : "")
                + qsTr("It goes over at the end of the song.") }

    Head { visible: !h.brief; text: qsTr("A press also starts") }
    Flow {
        visible: !h.brief
        width: parent.width; spacing: 6
        Repeater {
            // the one it goes over to is only made ready
            model: h.others.filter(l => !h.then || l.addr !== h.then.to)
            Btn { required property var modelData
                  readonly property bool on: h.also.includes(modelData.addr)
                  objectName: h.named + "-with-" + modelData.addr; height: 30; size: 13; text: modelData.name; kind: on ? "acc" : ""
                  onClicked: h.setWith(modelData.addr, !on) }
        }
    }
}
