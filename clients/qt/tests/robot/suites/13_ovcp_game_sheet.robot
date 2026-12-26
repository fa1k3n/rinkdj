*** Settings ***
Documentation     In-game on OVCP (#14) with a game from OVR: the score bar, the Game sheet (events, line-ups, read marks, the
...               3 s undo, sizes), the banners, and taps while the server streams events. Against the web screen's fake
...               OVCP server (clients/ovcp-web/dev/fake.mjs --tcp), whose game and players are invented.
Resource          ../resources/common.resource
Suite Setup       Start OV DJ Desktop On The Fake
Suite Teardown    Stop OV DJ Desktop
Test Teardown     Screenshot If Failed

*** Keywords ***
Start OV DJ Desktop On The Fake
    Start Fake OVCP
    Start Client
    Resize Window    1366    768
    Should Be Visible    ovcp-ingame
    Text Should Be    ovcp-conn    Connected
    Should Be Visible    ovcp-sheet

Row Should Be Struck
    [Arguments]    ${name}    ${struck}=True    ${timeout}=3s
    Wait Until Keyword Succeeds    ${timeout}    0.1s    Property Should Be    ${name}    struck    ${struck}

Mutes
    [Documentation]    The output mutes the fake server received (#60).
    ${all}=    Fake Commands    MIXER
    ${m}=    Evaluate    [c for c in $all if " OUTPUT " in c]
    RETURN    ${m}

Property Should Be
    [Arguments]    ${name}    ${prop}    ${expected}
    ${v}=    Get Property    ${name}    ${prop}
    Should Be Equal As Strings    ${v}    ${expected}

The Transitions Should Be Whole
    ${y}=    Get Property    ovcp-cut    y
    ${h}=    Get Property    ovcp-cut    height
    ${room}=    Get Property    ovcp-pads    height
    Should Be True    ${h} >= 44 and ${y} + ${h} <= ${room} + 0.5

*** Test Cases ***
The Score Bar Shows The Game From OVR
    [Tags]    DC-23
    Text Should Be    ovcp-score-homecode    NOR
    Text Should Be    ovcp-score-awaycode    HAM
    Text Should Be    ovcp-score-home    2
    Text Should Be    ovcp-score-away    1
    Text Should Be    ovcp-period    Period 2
    Text Should Be    ovcp-clock    12:47
    Text Should Contain    ovcp-sheet-live    Updated
    Take Screenshot    in-game-1366x768

The Lowest Row Is Whole Whatever The Sheet Leaves
    [Documentation]    #261: Stop now, which was there, went in under the sheet once.
    [Tags]    DC-24
    FOR    ${w}    ${h}    IN    1366    768    1366    840    1920    1080    1280    720
        Resize Window    ${w}    ${h}
        Wait Until Keyword Succeeds    2s    0.1s    The Transitions Should Be Whole
        Take Screenshot    stop-now-${w}x${h}
    END
    Resize Window    1366    768

The Bar Is Under The Open Sheet, Whose Newest Event Stays In Sight
    [Tags]    DC-164
    ${top}=    Get Property    ovcp-events    height
    Click    ovcp-pad-1-20
    Should Be Visible    now-bar
    ${now}=    Get Property    ovcp-events    height
    Should Be True    ${now} == ${top} - 52
    Item Property Should Be    ovcp-events    atYEnd    true
    Take Screenshot    now-bar-sheet
    Click    ovcp-stopnow
    Should Not Be Visible    now-bar
    Item Property Should Be    ovcp-events    atYEnd    true

The Screen At Each Size
    [Tags]    DC-23    DC-27    DC-32
    Fake    /fake/play?lane=1-60&at=86000
    Text Should Be    ovcp-pad-state-1-60    PLAYING
    FOR    ${size}    IN    1366x768    1456x816    1920x1080
        ${w}    ${h}=    Evaluate    "${size}".split("x")
        Resize Window    ${w}    ${h}
        FOR    ${lane}    IN    1-60    1-50    1-40    1-30    1-20    1-10    2-10
            Property Should Be    ovcp-pad-name-${lane}    truncated    False
        END
        Take Screenshot    ${size}
    END
    Resize Window    1366    768
    Click    ovcp-pad-1-60
    Fake Should Have Received    STOP 1-60 MIX 800

A Click Strikes An Event Through And A 3 s Hold Undoes It
    [Tags]    DC-28    DC-29
    Text Should Contain    ovcp-row-3152-penalty-HAM    Brandell
    Click    ovcp-row-3152-penalty-HAM
    Fake Should Have Received    MATCH READ 3152-penalty-HAM
    Row Should Be Struck    ovcp-row-3152-penalty-HAM
    # letting go early changes nothing
    Press And Hold    ovcp-row-3152-penalty-HAM    1s
    Sleep    0.5s
    Row Should Be Struck    ovcp-row-3152-penalty-HAM
    Press And Hold    ovcp-row-3152-penalty-HAM    3.4s
    Fake Should Have Received    MATCH UNREAD 3152-penalty-HAM
    Row Should Be Struck    ovcp-row-3152-penalty-HAM    False

A New Event Counts On The Events Tab While Another Tab Shows
    [Tags]    DC-28
    Click    ovcp-tab-home
    Fake    /fake/timeout
    Text Should Be    ovcp-badge    1
    Click    ovcp-tab-events
    Should Not Be Visible    ovcp-badge

The Line-ups In Read-out Order, Struck Through Here
    [Tags]    DC-28    DC-29
    Click    ovcp-tab-home
    Text Should Contain    ovcp-lu-home:#1    Hugo Ekström
    Click    ovcp-lu-home:#1
    Row Should Be Struck    ovcp-lu-home:#1
    Press And Hold    ovcp-lu-home:#1    3.4s
    Row Should Be Struck    ovcp-lu-home:#1    False
    Click    ovcp-sheet-max
    Should Be Visible    ovcp-lu-home:#16
    Take Screenshot    home-maximized
    Click    ovcp-tab-officials
    Text Should Contain    ovcp-lu-officials:r0    Anna Domarsson
    Click    ovcp-sheet-open
    Click    ovcp-tab-events

The Game Sheet Collapses, Opens And Maximizes
    [Tags]    DC-27
    # its handle makes it higher and lower, and the default size is one click away
    ${h}=    Get Property    ovcp-sheet    height
    Drag    ovcp-sheet-grip    ovcp-np
    ${high}=    Get Property    ovcp-sheet    height
    Should Be True    ${high} > ${h} + 20
    Click    ovcp-sheet-open
    Item Property Should Be    ovcp-sheet    height    ${h}
    Click    ovcp-sheet-collapsed
    Should Not Be Visible    ovcp-events
    Should Be Visible    ovcp-tab-events
    Take Screenshot    collapsed
    Click    ovcp-tab-events
    Should Be Visible    ovcp-events
    Click    ovcp-sheet-max
    Should Not Be Visible    ovcp-pads
    Click    ovcp-sheet-open
    Should Be Visible    ovcp-pads

The Score Says Where It Comes From And Is Changed By Hand
    [Tags]    DC-81
    Text Should Be    ovcp-score-source    OVR
    # a change by hand always works, and holds until OVR's next report
    Click    ovcp-score
    Click    ovcp-score-home-plus
    Text Should Be    ovcp-score-home    3
    Text Should Be    ovcp-score-record    OVR has 2–1
    Take Screenshot    score-from-ovr
    Fake    /fake/ovr?report=true
    Text Should Be    ovcp-score-home    2
    # OVR stops answering: what it said last stays, marked
    Fake    /fake/ovr?connected=false
    Text Should Be    ovcp-score-source    No answer from OVR
    Text Should Contain    ovcp-sheet-live    No answer from OVR
    Take Screenshot    ovr-stale
    # kept by hand: OVR's reports do not change it any more, and the two scores show when they differ
    Click    ovcp-score-byhand
    Text Should Be    ovcp-score-source    By hand
    Should Not Be Visible    ovcp-score-byhand
    Click    ovcp-score-home-plus
    Fake    /fake/ovr?connected=true
    Fake    /fake/ovr?report=true
    Text Should Be    ovcp-score-home    3
    Text Should Be    ovcp-score-record    OVR has 2–1
    Take Screenshot    score-mismatch
    Click    ovcp-score
    Fake    /fake/ovr?on=true
    Text Should Be    ovcp-score-source    OVR

The Game Sheet Follows The Server's OVR Connection
    [Tags]    DC-35    DC-27
    # Another screen turns the connection off (MATCH OVR OFF): the Game sheet goes here too, and comes back with it.
    Fake    /fake/ovr?on=false
    Should Not Be Visible    ovcp-sheet
    Take Screenshot    ovr-off
    Fake    /fake/ovr?on=true
    Should Be Visible    ovcp-sheet
    Text Should Contain    ovcp-sheet-live    Updated

The Sound Output Lost Shows Loudly
    [Tags]    DC-33
    Fake    /fake/output?state=lost&error=The+USB+card+was+pulled
    Text Should Contain    ovcp-sound-banner    Sound output lost — Scarlett 2i2 USB: The USB card was pulled
    Text Should Be    ovcp-soundstate    Lost
    Take Screenshot    sound-lost
    # the tab in Setup has a dot too (DC-85)
    Go To    settings
    Should Be Visible    setup-wrong-sound
    Go To    in-game
    Fake    /fake/output?state=ok
    Should Not Be Visible    ovcp-sound-banner

The Standby Output Is Offered When The Sound Is Lost And Switching Back Is One Button
    [Tags]    DC-34
    Fake    /fake/output?output=1&state=lost&error=unplugged
    Text Should Be    ovcp-sound-banner    Sound lost on Scarlett 2i2 USB — switch to System default (Built-in Audio)?
    Text Should Be    ovcp-sound-button    Switch to standby
    ${mutes}=    Mutes
    Should Be Empty    ${mutes}    Ask (the default): nothing is sent before the press
    Take Screenshot    standby-lost
    Click    ovcp-sound-button
    Text Should Be    ovcp-sound-banner    Sound on standby: System default (Built-in Audio) (Scarlett 2i2 USB lost)
    Text Should Be    ovcp-soundstate    Standby
    ${mutes}=    Mutes
    Should Be Equal    ${mutes}    ${{["MIXER 1 OUTPUT 2 MUTE OFF", "MIXER 1 OUTPUT 1 MUTE ON", "MIXER 2 OUTPUT 2 MUTE OFF", "MIXER 2 OUTPUT 1 MUTE ON"]}}
    Fake    /fake/output?output=1&state=ok
    Text Should Be    ovcp-sound-banner    Sound on standby: System default (Built-in Audio). Scarlett 2i2 USB is back.
    Sleep    0.8s
    ${mutes}=    Mutes
    Length Should Be    ${mutes}    4    the Scarlett coming back unmutes nothing by itself
    Take Screenshot    standby-back
    Click    ovcp-sound-button
    Should Not Be Visible    ovcp-sound-banner
    ${mutes}=    Mutes
    Should Be Equal    ${mutes}[4:]    ${{["MIXER 1 OUTPUT 1 MUTE OFF", "MIXER 1 OUTPUT 2 MUTE ON", "MIXER 2 OUTPUT 1 MUTE OFF", "MIXER 2 OUTPUT 2 MUTE ON"]}}
    Text Should Be    ovcp-soundstate    Online

Switch At Once Takes The Standby Without Asking
    [Tags]    DC-34
    Resize Window    1366    1000
    Go To Setup    sound
    Click    standby-auto
    Take Screenshot    standby-setting
    Wait Until Keyword Succeeds    3s    0.1s    Property Should Be    standby-auto    kind    acc
    Go To    in-game
    Resize Window    1366    768
    Fake    /fake/output?output=1&state=lost&error=unplugged
    Text Should Contain    ovcp-sound-banner    Sound on standby: System default (Built-in Audio)
    ${mutes}=    Mutes
    ${new}=    Evaluate    $mutes[8:]
    Should Be Equal    ${{sorted($new)}}    ${{sorted(["MIXER 1 OUTPUT 2 MUTE OFF", "MIXER 1 OUTPUT 1 MUTE ON", "MIXER 2 OUTPUT 2 MUTE OFF", "MIXER 2 OUTPUT 1 MUTE ON"])}}
    Should Be True    $new.index("MIXER 1 OUTPUT 2 MUTE OFF") < $new.index("MIXER 1 OUTPUT 1 MUTE ON")    each channel's standby is unmuted first
    Should Be True    $new.index("MIXER 2 OUTPUT 2 MUTE OFF") < $new.index("MIXER 2 OUTPUT 1 MUTE ON")
    Fake    /fake/output?output=1&state=ok
    Text Should Contain    ovcp-sound-banner    is back
    Click    ovcp-sound-button
    Should Not Be Visible    ovcp-sound-banner
    Resize Window    1366    1000
    Go To Setup    sound
    Click    standby-ask
    Go To    in-game
    Resize Window    1366    768

A Standby That Is Not Ok Is Not Offered
    [Tags]    DC-34
    Fake    /fake/output?count=2
    Fake    /fake/output?output=2&state=missing
    Fake    /fake/output?output=1&state=lost&error=unplugged
    Text Should Be    ovcp-sound-banner    Sound output lost — Scarlett 2i2 USB: unplugged
    Should Not Be Visible    ovcp-sound-button
    Fake    /fake/output?state=ok
    Should Not Be Visible    ovcp-sound-banner

Taps Are Never Lost While The Server Streams Events
    [Tags]    DC-26
    ${before}=    Fake Commands    PLAY 1-40
    ${stops}=    Fake Commands    STOP 1-40
    ${n0}=    Evaluate    len($before) + len($stops)
    Fake    /fake/storm?ms=50&for=60000&keep=1-20
    FOR    ${i}    IN RANGE    200
        Click    ovcp-pad-1-40
    END
    Wait Until Keyword Succeeds    10s    0.2s    Pad Commands Should Be    ${n0 + 200}
    # the 3 s undo still works during the storm
    Click    ovcp-row-2830-timeout-NOR
    Press And Hold    ovcp-row-2830-timeout-NOR    3.4s
    Fake Should Have Received    MATCH UNREAD 2830-timeout-NOR
    Fake    /fake/storm?for=0
    Click    ovcp-stopnow

A Line-up Still Missing Before Puck Drop
    [Tags]    DC-28    DC-23
    Fake    /fake/roster?away=none
    Fake    /fake/pregame?mins=8
    # the line-up is read at connect and every 30 s: connect again
    Stop Client
    Start Client
    Resize Window    1366    768
    Text Should Be    ovcp-period    Puck drop
    Click    ovcp-tab-away
    Text Should Contain    ovcp-lu-msg    Line-up still missing ·
    Take Screenshot    lineup-missing

*** Keywords ***
Pad Commands Should Be
    [Arguments]    ${n}
    ${p}=    Fake Commands    PLAY 1-40
    ${s}=    Fake Commands    STOP 1-40
    ${got}=    Evaluate    len($p) + len($s)
    Should Be Equal As Integers    ${got}    ${n}
