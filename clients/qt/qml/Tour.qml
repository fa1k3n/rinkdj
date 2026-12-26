import QtQuick
import Ovdj.Core
import "tour.js" as Songs

// The first-time tour (#295): a card over the real app that dims all but the part it explains. What is done in it is
// real, and after it the desk is ready: the standard game type, songs in the main shortcuts, the game saved. It is never
// there while a lane plays.
Item {
    id: tour
    objectName: "tour"
    /// Show a page of the app.
    signal go(string view)
    signal closed()
    signal says(string text)

    property int step: 0
    property bool skipped: false
    readonly property int count: 7
    readonly property bool up: Ovcp.connected && OvcpGame.up
    readonly property bool bare: OvcpGame.empty
    readonly property bool named: !!OvcpViews.session.name
    /// The songs the tour put in: how many, in which shortcuts, and whether they are the demo clips.
    property var filled: ({ songs: 0, lanes: [], demo: false })
    property var asked: ({}) // the lanes it has sent songs to: their songs come a moment later
    property string note: ""
    readonly property var main: OvcpViews.lanes.filter(l => Songs.MAIN.indexOf(l.name.toLowerCase()) >= 0)
    readonly property var breaks: main.find(l => l.name.toLowerCase() === "break music") || null
    readonly property var first: main.find(l => l.name.toLowerCase() === "home goal") || null
    readonly property bool noSongs: { OvcpViews.songsRev; return up && !OvcpViews.library("").some(s => !s.spotify && !s.venue && !s.away) }
    readonly property var empty: main.filter(l => !l.songs.length)

    /// What is not ready yet, in words; empty when everything is.
    readonly property var undone: {
        const out = []
        if (!up) return [qsTr("find the music player")]
        if (bare) out.push(qsTr("load the standard game type"))
        if (bare || empty.length) out.push(bare ? qsTr("put songs in the shortcuts") : qsTr("put songs in %1").arg(empty.map(l => l.name).join(", ")))
        if (breaks && !breaks.auto) out.push(qsTr("let Break music play on by itself"))
        if (!named) out.push(qsTr("save the game"))
        return out
    }

    // view: the page; at: the parts shown, by objectName; open: they take presses; go: the button's text, and act: what it does
    readonly property var now: skipped ? { view: "", at: [], title: qsTr("The tour is closed"),
            text: (undone.length ? qsTr("What you did is kept. Left to do: %1.").arg(undone.join(", ")) : qsTr("Everything is ready to use."))
                  + "\n\n" + qsTr("To finish it later: Setup › Look › Show the tour again."), go: qsTr("Close") } : [
        { view: up ? "in-game" : "settings", at: up ? [] : ["view-settings"], open: !up, title: qsTr("Welcome to %1").arg(Names.product),
          // no word of servers here: a newcomer does not need to know that there is one (#428)
          text: up ? qsTr("%1 plays the music at your games. This short tour sets it up in a few minutes.").arg(Names.product)
                   : qsTr("%1 can't find its music player. Start it, or write its address here.").arg(Names.product),
          go: qsTr("Next") },
        { view: "in-game", at: [bare ? "ovcp-nosetup" : "ovcp-pads"], title: qsTr("The shortcuts"),
          text: bare ? qsTr("A game type is a set of shortcuts. The standard one has both goals, penalty, break music and intermission. Load it to begin.")
                     : qsTr("These are the shortcuts of your game type: one for each thing that happens in a game."),
          go: bare ? qsTr("Load it") : qsTr("Next"), act: () => { if (!bare) return true; GameTypes.loadStandard(); return false } },
        { view: "tracks", at: ["view-tracks"], open: true, title: qsTr("Put songs in them"),
          text: qsTr("Click a shortcut in the column Lanes, then a song, and press E: the song is on that shortcut. Or right-click the song and choose the shortcut.") + "\n\n"
                + (OvcpGame.reading ? OvcpGame.reading : noSongs && empty.length ? qsTr("There are no songs in the music folder yet. Those you put there show here, on the left.") : empty.length ? qsTr("Try it. The tour fills the ones you leave empty: %1.").arg(empty.map(l => l.name).join(", ")) : qsTr("All of the main ones have songs.")),
          go: empty.length && !noSongs ? qsTr("Fill the rest") : qsTr("Next"), act: () => { fill(); return true } },
        { view: "in-game", at: [first ? "ovcp-pad-" + first.addr : "ovcp-pads"], title: qsTr("During the game"),
          text: qsTr("Press a shortcut and its song plays. Press it again to stop. Space does the same for the one that plays.") + "\n\n"
                + qsTr("While something is heard, a bar at the bottom of every page has Pause, Stop music, which fades out, and Stop now, which is silent at once."), go: qsTr("Next") },
        { view: "planning", at: breaks ? ["plan-" + breaks.addr] : ["view-planning"], open: true, title: qsTr("The set list"),
          text: (filledSays ? filledSays + "\n\n" : "") + qsTr("Each shortcut has its songs in a row, in the order they play. Its switches say if it plays on by itself, takes songs at random, or starts over.")
                + (breaks && breaks.auto ? " " + qsTr("Break music plays on by itself.") : ""),
          go: qsTr("Next"), act: () => { fill(); return true } },
        { view: "sessions", at: ["view-sessions"], title: qsTr("Save the game"),
          text: named && !OvcpViews.session.modified ? qsTr("The game is saved as %1. Load it here another day.").arg(OvcpViews.session.name)
                : named ? qsTr("This game is %1. Save what you changed.").arg(OvcpViews.session.name)
                        : qsTr("A saved game keeps the shortcuts and their songs. Give it a name."),
          field: !named, go: named && !OvcpViews.session.modified ? qsTr("Next") : qsTr("Save"),
          act: () => {
              if (named && !OvcpViews.session.modified) return true
              if (!named && !sessionName.text.trim()) { note = qsTr("Write a name first."); return false }
              OvcpViews.sessionSave(named ? "" : sessionName.text, false)
              return false
          } },
        // the end: the one thing to do now, and it can be done at once (#428)
        { view: "in-game", at: [breaks ? "ovcp-pad-" + breaks.addr : "ovcp-pads"], open: true, title: undone.length ? qsTr("Almost ready") : qsTr("You are ready"),
          text: (undone.length ? qsTr("Left to do: %1.").arg(undone.join(", ")) + "\n\n" : "")
                + (empty.length ? qsTr("You put songs on the shortcuts in Media.")
                   : !breaks ? qsTr("Press a shortcut to hear its song, and once more to stop it.")
                   : Songs.areDemo(breaks.songs) ? qsTr("Press %1 to try it, and once more to stop it. The example songs make no sound: put your own there in Media.").arg(breaks.name)
                   : qsTr("Press %1 to hear it, and once more to stop it.").arg(breaks.name))
                + (first ? "\n\n" + qsTr("In the game, press %1 when your team scores.").arg(first.name) : "")
                + "\n\n" + qsTr("More in Setup."), go: qsTr("Done") }
    ][step]

    readonly property string filledSays: !filled.songs ? (empty.length && !bare ? qsTr("There are no songs in the music folder yet, so these are still empty: %1.").arg(empty.map(l => l.name).join(", ")) : "")
        : (filled.demo ? qsTr("There is no music folder yet, so the tour put example songs in %1. They are only names and make no sound.")
                       : qsTr("The tour put songs from the music folder in %1.")).arg(filled.lanes.join(", "))

    /// Songs in the main shortcuts that have none, and Break music plays on.
    function fill() {
        if (!up) return
        const songs = OvcpViews.library("").filter(s => !s.spotify && !s.venue && !s.away)
        const lanes = empty.filter(l => !asked[l.addr])
        const taken = []
        for (const l of OvcpViews.lanes) for (const s of l.songs) taken.push(s.clip)
        const plan = Songs.choose(lanes.map(l => l.name), songs, taken)
        const names = filled.lanes.slice()
        let n = filled.songs
        for (let i = 0; i < lanes.length; ++i) {
            if (!plan[i].length) continue
            asked[lanes[i].addr] = true
            names.push(lanes[i].name)
            for (const clip of plan[i]) { OvcpViews.dropSong(clip, lanes[i].addr, -1); ++n }
        }
        if (breaks && !breaks.auto) GameTypes.setFlag(breaks.addr, "AUTO", true)
        filled = { songs: n, lanes: names, demo: Songs.areDemo(songs) }
    }

    function show() {
        note = ""
        holes = []
        if (now.view) tour.go(now.view)
        tour.forceActiveFocus()
        look()
    }
    function next() {
        if (skipped) { closed(); return }
        if (!ahead.enabled || (now.act && !now.act())) return
        onward()
    }
    function onward() {
        if (step === count - 1) { AppSettings.tourSeen = true; closed(); return }
        step = step + 1
        show()
    }
    function back() { if (step > 0 && !skipped) { step = step - 1; show() } }
    function skip() { AppSettings.tourSeen = true; skipped = true; show() }

    Component.onCompleted: { if (OvcpViews.playing) stopFor(); else { OvcpViews.clearSongFilter(); show() } }
    /// A lane plays: the tour goes at once, and is not marked as seen.
    function stopFor() { says(qsTr("The tour closes while music plays. Setup › Look › Show the tour again.")); closed() }
    onUpChanged: if (now && step === 0 && !skipped) show() // without `now` it is still being made (#312)
    Connections {
        target: OvcpViews
        function onChanged() {
            if (!OvcpViews.playing) return
            // at the end it is what the tour asked for
            if (tour.step === tour.count - 1 && !tour.skipped) { AppSettings.tourSeen = true; tour.closed() } else tour.stopFor()
        }
        function onSaved() { if (tour.step === 5 && !tour.skipped) tour.onward() }
        function onNameTaken(name) { tour.note = qsTr("There is a game called %1 already. Write another name.").arg(name) }
    }
    // the keys are the tour's while it has the focus: F1 to F8 play nothing
    Keys.onPressed: (e) => {
        if (e.key === Qt.Key_Escape) { if (skipped) closed(); else skip() }
        else if (e.key === Qt.Key_Return || e.key === Qt.Key_Enter) next()
        e.accepted = true
    }

    // ---------- the parts shown ----------
    property var holes: []
    function find(item, name) {
        if (!item.visible || item === tour) return null
        if (item.objectName === name) return item
        for (let i = 0; i < item.children.length; ++i) { const f = find(item.children[i], name); if (f) return f }
        return null
    }
    function look() {
        const out = []
        for (const name of now.at) {
            const it = find(tour.Window.contentItem, name)
            if (!it) continue
            const r = it.mapToItem(tour, 0, 0, it.width, it.height)
            const x = Math.max(4, r.x - 8), y = Math.max(4, r.y - 8)
            out.push({ x: x, y: y, w: Math.min(width - 4, r.x + r.width + 8) - x, h: Math.min(height - 4, r.y + r.height + 8) - y })
        }
        if (JSON.stringify(out) !== JSON.stringify(holes)) holes = out
    }
    // pages load, lanes come and windows are resized: where the parts are is looked at again
    Timer { interval: 200; repeat: true; running: true; onTriggered: tour.look() }
    onHolesChanged: dim.requestPaint()

    Canvas {
        id: dim
        anchors.fill: parent
        property color shade: OvcpLook.light ? Qt.rgba(7 / 255, 54 / 255, 66 / 255, .55) : Qt.rgba(2 / 255, 8 / 255, 11 / 255, .74)
        onShadeChanged: requestPaint()
        function box(c, r) { c.beginPath(); c.roundedRect(r.x, r.y, r.w, r.h, 12, 12) }
        onPaint: {
            const c = getContext("2d")
            c.reset()
            c.fillStyle = shade
            c.fillRect(0, 0, width, height)
            for (const r of tour.holes) {
                c.globalCompositeOperation = "destination-out"
                c.fillStyle = "black"
                box(c, r); c.fill()
                c.globalCompositeOperation = "source-over"
                c.strokeStyle = OvcpLook.acc
                c.lineWidth = 2
                box(c, r); c.stroke()
            }
        }
    }
    MouseArea {
        anchors.fill: parent
        hoverEnabled: true
        acceptedButtons: Qt.AllButtons
        onWheel: (w) => w.accepted = true
        containmentMask: QtObject {
            function contains(p: point): bool {
                return !(tour.now.open && tour.holes.some(r => p.x >= r.x && p.x < r.x + r.w && p.y >= r.y && p.y < r.y + r.h))
            }
        }
    }

    // ---------- the card ----------
    Rectangle {
        id: card
        objectName: "tour-card"
        width: 400; height: col.height + 40
        radius: 14
        color: OvcpLook.menu; border.color: OvcpLook.acc; border.width: 1.5
        // beside the first part where there is room, else in its lower right corner
        readonly property point at: {
            const h = tour.holes[0], W = tour.width, H = tour.height, gap = 16
            const cx = x => Math.max(gap, Math.min(W - width - gap, x)), cy = y => Math.max(gap, Math.min(H - height - gap, y))
            if (!h) return Qt.point((W - width) / 2, (H - height) / 2)
            if (h.x + h.w + gap + width + gap <= W) return Qt.point(h.x + h.w + gap, cy(h.y))
            if (h.y + h.h + gap + height + gap <= H) return Qt.point(cx(h.x + h.w - width), h.y + h.h + gap)
            if (h.x - gap - width >= gap) return Qt.point(h.x - gap - width, cy(h.y))
            if (h.y - gap - height >= gap) return Qt.point(cx(h.x), h.y - gap - height)
            return Qt.point(cx(h.x + h.w - width - 20), cy(h.y + h.h - height - 20))
        }
        x: at.x; y: at.y
        MouseArea { anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.AllButtons; onWheel: (w) => w.accepted = true }
        Column {
            id: col
            x: 20; y: 20; width: parent.width - 40; spacing: 12
            Txt { objectName: "tour-step"; visible: !tour.skipped; px: 13; color: OvcpLook.mute; font.family: OvcpLook.font; text: qsTr("%1 of %2").arg(tour.step + 1).arg(tour.count) }
            Txt { objectName: "tour-title"; width: parent.width; px: 22; font.weight: Font.Bold; color: OvcpLook.text; font.family: OvcpLook.font; text: tour.now.title }
            Txt { objectName: "tour-text"; width: parent.width; px: 16; wrapMode: Text.WordWrap; elide: Text.ElideNone; color: OvcpLook.text; font.family: OvcpLook.font; text: tour.now.text }
            Field { id: sessionName; objectName: "tour-name"; visible: !!tour.now.field; width: parent.width; maximumLength: 60; text: qsTr("My first game") } // Enter goes on to the tour, as Next
            Txt { objectName: "tour-note"; visible: text !== ""; width: parent.width; px: 14; wrapMode: Text.WordWrap; elide: Text.ElideNone; color: OvcpLook.yellow; font.family: OvcpLook.font
                  text: tour.note || (!tour.up && !tour.skipped ? qsTr("Next works when it is found.") : "") }
            Item {
                width: parent.width; height: 38
                Btn { objectName: "tour-skip"; visible: !tour.skipped && tour.step < tour.count - 1; text: qsTr("Skip"); onClicked: tour.skip() }
                Row {
                    anchors.right: parent.right; spacing: 8
                    Btn { objectName: "tour-back"; visible: !tour.skipped && tour.step > 0; text: qsTr("Back"); onClicked: tour.back() }
                    Btn { id: ahead; objectName: "tour-next"; kind: "acc"; text: tour.now.go; enabled: tour.skipped || (tour.up && !GameTypes.busy); onClicked: tour.next() }
                }
            }
        }
    }
}
