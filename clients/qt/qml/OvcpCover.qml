import QtQuick
import Ovdj.Core

// A song's cover (image://ovcpart), rounded; gray when the song has played in its lane already (DC-23). The real
// cover once fetched, when the server gives one (a Spotify track's album art, `"art"`, #82, DC-52); until then, or
// when it cannot be fetched, made-up art from the clip's name. Drawn in C++, so it shows with every scene graph.
Image {
    id: cover
    property string song: ""
    property bool gray: false
    property int radius: 8
    property int side: 46
    // "left", "down": it goes out softly that way; "pad": a strip of it, for a lane in Media
    property string soft: ""
    // the cover's address: read again when the server tells of new titles or covers
    readonly property string art: (Ovcp.tracksRev, song && AppSettings.covers ? Ovcp.trackArt(song) : "")
    // the real cover is here (asks for it the first time), and shown
    readonly property bool real: (Covers.rev, art !== "" && Covers.ready(art))
    width: side
    height: side
    // Cover art off in Setup (DC-11): no cover anywhere, whatever draws one
    source: song && AppSettings.covers ? "image://ovcpart/" + side + "/" + radius + (soft ? "-" + soft : "") + "/" + (gray ? 1 : 0) + "/" + encodeURIComponent(song) + (real ? "/" + encodeURIComponent(art) : "") : ""
}
