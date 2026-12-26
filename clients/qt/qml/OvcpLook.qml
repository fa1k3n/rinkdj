pragma Singleton
import QtQuick
import Ovdj.Core

// The look of the OVCP In-game screen, as the approved #14 mockups (design/ux/14-*.png) and the web screen's style.css:
// dark, or Solarized light with the skin Solarized Light (DC-31). Pad text sizes from OvcpGame.padText (DC-32).
QtObject {
    readonly property bool light: AppSettings.skin === "light"
    readonly property color bg: light ? "#fdf6e3" : "#0d1f26"
    readonly property color panel: light ? Qt.rgba(253 / 255, 246 / 255, 227 / 255, .9) : Qt.rgba(17 / 255, 39 / 255, 47 / 255, .82)
    readonly property color panel2: light ? "#eee8d5" : "#173a40"
    readonly property color line: light ? "#c9bf9f" : "#2a4a53"
    readonly property color text: light ? "#073642" : "#eef3f4"
    readonly property color mute: light ? "#475c63" : "#9ab0b5"
    readonly property color acc: light ? "#0f665f" : "#5fe0d4"
    readonly property color acc2: light ? "#1a7f77" : "#3dd6c4"
    readonly property color home: light ? "#a33a0e" : "#f0a050"
    readonly property color pink: light ? "#a82766" : "#e58bb7"
    readonly property color violet: light ? "#4b50a3" : "#a99cf0"
    readonly property color yellow: light ? "#735400" : "#f0c94a"
    readonly property color ok: light ? "#4f5f00" : "#4ad07a"
    readonly property color danger: light ? "#ad1c17" : "#e0605a"
    readonly property color coral: light ? "#a33a0e" : "#f08a6a"
    readonly property color navon: light ? "#e3eee9" : "#17414a"
    readonly property color navtext: light ? "#3d5259" : "#c4d3d6"
    readonly property color bar: light ? Qt.rgba(253 / 255, 246 / 255, 227 / 255, .75) : Qt.rgba(8 / 255, 20 / 255, 25 / 255, .6)
    readonly property color navbg: light ? Qt.rgba(253 / 255, 246 / 255, 227 / 255, .6) : Qt.rgba(8 / 255, 20 / 255, 25 / 255, .5)
    readonly property color menu: light ? "#fdf6e3" : "#0f252c"
    readonly property color wave: light ? "#c9c3ad" : "#5e7b82"
    readonly property color annTop: light ? Qt.rgba(238 / 255, 249 / 255, 246 / 255, .92) : "#14454a"
    readonly property color annBottom: light ? Qt.rgba(238 / 255, 249 / 255, 246 / 255, .92) : "#103a40"
    readonly property color annsub: light ? "#475c63" : "#d6e8ea"
    // the headphones, PFL (#215): a colour nothing else has
    readonly property color pfl: light ? "#1d5fc4" : "#4f9dff"
    readonly property color onpfl: light ? "#ffffff" : "#06182e"
    // Announce while the music is down: a strong red on every skin, not to be missed
    readonly property color alert: "#d32020"
    readonly property color onalert: "#ffffff"
    readonly property color onacc: light ? "#fdf6e3" : "#0c2a2c"
    // the transition that is armed (#419): white and lit, dark in the light look
    readonly property color armed: light ? "#073642" : "#eef4f5"
    readonly property color onarmed: light ? "#fdf6e3" : "#0c2a2c"
    readonly property color stopnow: light ? "#ad1c17" : "#f3a29c"
    readonly property color stopnow2: light ? "#8a3f39" : "#c99894"
    readonly property color emptyName: light ? "#475c63" : "#b7c6c9"
    readonly property color playingTrack: light ? "#073642" : "#e8d6c4"
    readonly property color presetPlaying: light ? "#a33a0e" : "#f3c08a"
    readonly property color sw: light ? "#b9b08f" : "#3a5158"
    // the Game sheet: khaki paper, the same in both skins
    readonly property color paper: "#d6c9a0"
    readonly property color paper2: "#cbbd91"
    readonly property color ink: "#2a2216"
    readonly property color inkmute: "#7a6d4c"
    readonly property color rule: "#b8a87c"
    readonly property color brown: "#2e2717"
    readonly property color brownt: "#e8dcb3"
    readonly property color brownline: "#6d6243"

    readonly property string font: "Barlow"
    readonly property string mono: Qt.fontFamilies().indexOf("Source Code Pro") >= 0 ? "Source Code Pro"
        : Qt.fontFamilies().indexOf("Noto Sans Mono") >= 0 ? "Noto Sans Mono" : "DejaVu Sans Mono"

    // pad text (Setup): Small, Medium (the default), Large
    readonly property string padText: OvcpGame.padText
    readonly property int padName: padText === "small" ? 20 : padText === "large" ? 27 : 23
    readonly property int padTrack: padText === "small" ? 14 : padText === "large" ? 17 : 15
    readonly property int ppadName: padText === "small" ? 14 : padText === "large" ? 17 : 15
    readonly property real ppadLen: padText === "small" ? 11.5 : padText === "large" ? 13 : 12

    /// A transition's name (#419): "cut", "crossfade 4000", "beat 8", "next".
    function transition(how) {
        const n = Number(how.split(" ")[1] || 0)
        return how.startsWith("crossfade") ? qsTr("Crossfade, %1 s").arg(Number(n / 1000).toLocaleString(Qt.locale(), "g", 3)) : how.startsWith("beat") ? qsTr("On the beat, %1 beats").arg(n) : how === "next" ? qsTr("the next transition") : qsTr("Cut")
    }

    // a colour's name (picked by the lane's name), or a lane's own colour "#rrggbb" (#49)
    function tok(name) {
        if (/^#[0-9a-fA-F]{6}$/.test(name || "")) return name
        return ({ acc: acc, home: home, violet: violet, pink: pink, yellow: yellow, coral: coral, ok: ok })[name] || violet
    }
}
