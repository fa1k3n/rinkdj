// The pictograms of the OVCP In-game screen: the web screen's (clients/ovcp-web/app.js ICONS), as SVG paths on a
// 24 × 24 grid, drawn with a 1.8 px round stroke. Circles and rectangles are written as paths.
.pragma library

function circle(cx, cy, r) { return `M${cx - r} ${cy}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0`; }
function ellipse(cx, cy, rx, ry) { return `M${cx - rx} ${cy}a${rx} ${ry} 0 1 0 ${2 * rx} 0a${rx} ${ry} 0 1 0 ${-2 * rx} 0`; }

var paths = {
    ingame: circle(9, 8, 3.2) + "M3.5 19c.6-3.2 2.8-5 5.5-5s4.9 1.8 5.5 5" + circle(16.5, 9, 2.6) + "M16 14c2.4 0 4 1.5 4.5 4.3",
    tracks: "M9 18V6l11-2v12" + circle(6.5, 18, 2.5) + circle(17.5, 16, 2.5),
    setup: "M4 7h9M17 7h3M4 17h3M11 17h9" + circle(15, 7, 2) + circle(9, 17, 2),
    mixer: "M6 4v7M6 15v5M12 4v2M12 10v10M18 4v9M18 17v3M3.500 11h5v4h-5zM9.500 6h5v4h-5zM15.500 13h5v4h-5z",
    planning: "M5 6.5h14v13H5zM5 10.5h14M9 4v4M15 4v4",
    deck: circle(12, 12, 8) + circle(12, 12, 2.5),
    sessions: "M3.5 6.5h6l2 2h9v10h-17ZM3.5 11h17",
    mic: "M9 6a3 3 0 0 1 6 0v5a3 3 0 0 1-6 0ZM5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21",
    headphones: "M4 18v-5a8 8 0 0 1 16 0v5M4 14h3v6H5.500a1.500 1.500 0 0 1-1.500-1.500zM20 14h-3v6h1.500a1.500 1.500 0 0 0 1.500-1.500z",
    puck: ellipse(12, 9, 7, 3) + "M5 9v4c0 1.7 3.1 3 7 3s7-1.3 7-3V9M14 4l6-1",
    net: "M4 19V6h16v13M4 10h16M4 14h16M9 6v13M15 6v13",
    pause: "M9 5v14M15 5v14",
    // goes on from where it stopped
    carry: "M5 4v16M10 6l10 6-10 6z",
    // plays on by itself
    goeson: "M4 6l8 6-8 6zM12 6l8 6-8 6z",
    // it waits for a press: a finger
    press: "M9 13V5.500a1.500 1.500 0 0 1 3 0V11l5 1.200a2 2 0 0 1 1.500 2.300L17.800 20H10.500L6.300 15a1.400 1.400 0 0 1 2.200-1.700zM6 6a4.500 4.500 0 0 1 9 0",
    covers: "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z",
    timeline: "M4 10v4M8 6v12M12 3v18M16 7v10M20 10v4",
    whistle: "M3 10h9a5 5 0 1 1-5 5" + circle(12, 15, 1.4) + "M8 10V7h4",
    bolt: "M13 2 5 14h6l-1 8 8-12h-6l1-8Z",
    burst: circle(12, 12, 3.5) + "M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1",
    horn: "M3 10v4h3l9 5V5L6 10H3ZM18 9a4 4 0 0 1 0 6M20.5 6.5a8 8 0 0 1 0 11",
    drum: ellipse(12, 9, 8, 3) + "M4 9v7c0 1.7 3.6 3 8 3s8-1.3 8-3V9M6 4l5 4M18 4l-5 4",
    bell: "M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15ZM10 20.5a2 2 0 0 0 4 0",
    // one lane going over to another, and on the beat (#220)
    arrow: "M4 12h15M13 6l6 6-6 6",
    handover: "M3 17c6 0 6-9 12-9h5M17 5l3 3-3 3M3 8c3 0 4.500 1.500 5.500 3",
    // the transitions (#419)
    tcut: "M3 17h9V7h9",
    tfade: "M3 7c9 0 9 10 18 10M3 17c9 0 9-10 18-10",
    tbeat: "M2.500 12h4l2.500-6 4 12 2.800-8 1.400 2h4.300",
    beat: "M4 9v6M8 5v14M12 9v6M16 5v14M20 9v6",
    shuffle: "M3 7h4l10 10h4M3 17h4l3-3M14 10l3-3h4M18 4l3 3-3 3M18 14l3 3-3 3",
    loop: "M20 11a8 8 0 0 0-14.3-4.6L4 8M4 4v4h4M4 13a8 8 0 0 0 14.3 4.6L20 16M20 20v-4h-4",
    // what is done by itself (#335)
    stop: "M7 7h10v10H7z",
    cut: "M5 5l14 14M19 5L5 19",
    automation: "M20 12a8 8 0 1 1-2.600-5.900M20 4v4.500h-4.500M10 9l5 3-5 3z",
    // the rest of the built-in names a lane's ICON may have (#49, ovcp/src/gametype.rs ICONS)
    trophy: "M8 4h8v5a4 4 0 0 1-8 0V4ZM8 6H5a3 3 0 0 0 3 4M16 6h3a3 3 0 0 1-3 4M12 13v4M8.5 20h7M10 17h4",
    swap: "M4 8h14l-3-3M20 16H6l3 3",
    flag: "M5 21V4M5 4h11l-2 4 2 4H5",
    fullscreen: "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5",
    window: "M9 4v5H4M20 9h-5V4M15 20v-5h5M4 15h5v5",
    star: "m12 3 2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1-4.4-4.3 6.1-.9Z",
    clock: circle(12, 12, 8.5) + "M12 7v5l3.5 2"
};
paths.music = paths.tracks;
paths.crowd = paths.ingame;

// A built-in name, or a lane's own SVG path data (the server lets nothing else through), else the music note.
function path(name) {
    if (paths[name]) return paths[name]
    if (/^[Mm][MmLlHhVvCcSsQqTtAaZz0-9.,+\-eE ]*$/.test(name || "")) return name
    return paths.tracks
}
