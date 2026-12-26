*** Settings ***
Documentation     The mixer (#322): a strip for each bus shown and one for the master, as a page and in a window of its own.
Resource          ../resources/common.resource
Suite Setup       Start OV DJ Desktop
Suite Teardown    Stop OV DJ Desktop
Test Teardown     Screenshot If Failed

*** Test Cases ***
A Fader And A Mute For Each Bus
    [Tags]    DC-125
    Go To    mixer
    Text Should Be    mixer-1-name    Music
    Text Should Be    mixer-2-name    Effects
    Text Should Be    mixer-1-level    100 %
    Should Not Be Visible    ovcp-nav-muted
    # no headphones: PFL does nothing
    Text Should Be    mixer-1-pfl    dead
    # a touch beside the knob moves nothing
    Click    mixer-1-fader
    Keyword Should Keep Succeeding    0.5s    Text Should Be    mixer-1-level    100 %
    Drag    mixer-1-knob    mixer-1-fader
    Text Should Be    mixer-1-level    50 %
    OVCP Log Should Contain    → MIXER 1 MASTERVOLUME 0.50
    Text Should Be    mixer-2-level    100 %
    Click    mixer-2-mute
    OVCP Log Should Contain    → MIXER 2 MUTE ON
    Text Should Be    mixer-2-mute    Muted
    Should Be Visible    ovcp-nav-muted
    ${high}=    Get Property    mixer-master-fader    height
    OVCP Send    LOADBG 1-50 goals/rock-the-rink
    OVCP Send    PLAY 1-50
    Should Be Visible    now-bar
    Sleep    1s
    # DC-164: the bar moves no fader
    Item Property Should Be    mixer-master-fader    height    ${high}
    Take Screenshot    mixer
    OVCP Send    STOP 1-50 MIX 0
    # seen from the other pages
    Go To    in-game
    Should Be Visible    ovcp-nav-muted
    Go To    mixer
    Click    mixer-2-mute
    OVCP Log Should Contain    → MIXER 2 MUTE OFF
    Text Should Be    mixer-2-mute    Mute
    Should Not Be Visible    ovcp-nav-muted
    Text Should Be    mixer-1-level    50 %

The Master Is Over All Of Them
    [Tags]    DC-125
    Go To    mixer
    Drag    mixer-master-knob    mixer-master-fader
    OVCP Log Should Contain    → MIXER MASTER VOLUME 0.50
    Text Should Be    mixer-master-level    50 %
    Text Should Be    mixer-2-level    100 %

What Another Screen Does Is Seen
    [Tags]    DC-125
    Go To    mixer
    OVCP Send    MIXER 1 MASTERVOLUME 0.3
    Text Should Be    mixer-1-level    30 %
    OVCP Send    MIXER MASTER VOLUME 0.8
    Text Should Be    mixer-master-level    80 %
    OVCP Send    MIXER 1 MUTE ON
    Text Should Be    mixer-1-mute    Muted
    OVCP Send    MIXER 1 MUTE OFF
    Text Should Be    mixer-1-mute    Mute
    # louder than the page can make it: it is said, and a touch of the fader brings it down to its range
    OVCP Send    MIXER 1 MASTERVOLUME 1.5
    Text Should Be    mixer-1-level    150 %
    OVCP Send    MIXER 1 MASTERVOLUME 1
    OVCP Send    MIXER MASTER VOLUME 1

A Bus That Is Not Shown Has No Strip
    [Tags]    DC-124    DC-125
    OVCP Send    LANE MOVE 2-10 1-80
    Go To    planning
    # a bus with a lane is not removed: the desk has heard of the move first
    Should Be Visible    plan-1-80
    Should Not Be Visible    plan-2-10
    Click    plan-bus-remove-2
    Should Not Be Visible    plan-group-2
    Go To    mixer
    Should Be Visible    mixer-1
    Should Not Be Visible    mixer-2
    Go To    planning
    Click    plan-bus-add
    Click    plan-bus-add-2
    OVCP Send    LANE MOVE 1-80 2-10

It Opens In A Window Of Its Own And Comes Back
    [Tags]    DC-125
    Go To    mixer
    Click    mixer-open
    Should Be Visible    mixer-is-out
    Should Be Visible    mixer-back
    Click    mixer-2-mute
    Text Should Be    mixer-2-mute    Muted
    Click    mixer-2-mute
    # it stays while the main window is on another page
    Go To    planning
    Text Should Be    mixer-2-mute    Mute
    Click    mixer-back
    Go To    mixer
    Should Be Visible    mixer-open
    Should Not Be Visible    mixer-is-out
    Click    mixer-open
    Click    mixer-return
    Should Be Visible    mixer-open
