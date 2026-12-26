*** Settings ***
Documentation     An armed transition and the bar at the bottom of every page (#419), against a real ovdj-engine: the three buttons
...               under Announce, what a press then does, a button with a length of one's own, and the bar that has Pause, Stop
...               music and Stop now for as long as anything is heard.
Resource          ../resources/common.resource
Suite Setup       Start With Songs
Suite Teardown    Stop OV DJ Desktop
Test Teardown     Screenshot If Failed

*** Keywords ***
Start With Songs
    Start OV DJ Desktop
    The Box Gets    LANE ADD 2-20 "Air horn"
    The Box Gets    LOADBG 2-20 sfx/make-some-noise
    The Box Gets    LOADBG 1-60 goals/rock-the-rink
    The Box Gets    LOADBG 1-20 pause/organ-loop
    The Box Gets    LOADBG 1-20 pause/organ-loop

The Box Gets
    [Arguments]    ${line}
    ${reply}=    Other Client Sends    ${line}
    Should Match Regexp    ${reply}    ^20[12]

Only This Is Lit
    [Arguments]    ${is}
    FOR    ${b}    IN    cut    crossfade    beat
        ${lit}=    Evaluate    "true" if $b == $is else "false"
        Item Property Should Be    ovcp-${b}    lit    ${lit}
    END

The Bar Is On
    [Arguments]    ${page}
    Go To    ${page}
    Should Be Visible    now-bar
    FOR    ${b}    IN    ovcp-pause    ovcp-stop    ovcp-stopnow
        Should Be Visible    ${b}
        ${h}=    Get Property    ${b}    height
        Should Be True    ${h} >= 44
    END

*** Test Cases ***
Cut Is Armed Until Another Is, And Nothing Is Heard Of It
    [Tags]    DC-163
    Only This Is Lit    cut
    Should Not Be Visible    now-bar
    ${w}=    Get Property    ovcp-cut-xs    width
    ${h}=    Get Property    ovcp-cut-xs    height
    Should Be True    ${w} == ${h} and ${w} >= 44
    Take Screenshot    transition-quiet
    Click    ovcp-crossfade
    OVCP Log Should Contain    → TRANSITION ARM CROSSFADE 4000
    Only This Is Lit    crossfade
    # another client arms, and it is seen here
    The Box Gets    TRANSITION ARM BEAT 8
    Only This Is Lit    beat
    The Box Gets    TRANSITION ARM CROSSFADE 4000
    Only This Is Lit    crossfade
    Should Not Be Visible    now-bar

The Next Press Goes Over As It Is Armed
    [Tags]    DC-163    RP-200
    Click    ovcp-pad-1-20
    Text Should Be    ovcp-pad-state-1-20    PLAYING
    # the others say how they would come in, and the one that plays does not
    Item Property Should Be    ovcp-pad-how-1-60    text    crossfade
    Should Not Be Visible    ovcp-pad-how-1-20
    Take Screenshot    transition-armed
    Click    ovcp-pad-1-60
    OVCP Log Should Contain    → PLAY 1-60
    # both are heard while they cross over
    Text Should Be    ovcp-pad-state-1-60    PLAYING
    Text Should Be    now-bar-title    Rock The Rink
    # it stays armed
    Only This Is Lit    crossfade
    Click    ovcp-cut
    Only This Is Lit    cut
    Should Not Be Visible    ovcp-pad-how-1-60

The Bar Is On Every Page While Something Is Heard
    [Tags]    DC-164
    Text Should Be    now-bar-lane    Home goal
    Text Should Be    now-bar-state    PLAYING
    FOR    ${page}    IN    planning    tracks    mixer    sessions    automation    settings    in-game
        The Bar Is On    ${page}
        Take Screenshot    now-bar-${page}
    END
    Go To    planning
    Click    ovcp-pause
    Text Should Be    now-bar-state    PAUSED
    OVCP Log Should Contain    → PAUSE 1-60
    # paused it stays: Resume is here
    Should Be Visible    now-bar
    Take Screenshot    now-bar-paused
    Click    ovcp-pause
    OVCP Log Should Contain    → RESUME 1-60
    Text Should Be    now-bar-state    PLAYING
    Click    ovcp-stop
    OVCP Log Should Contain    → STOP 1-60 MIX 800
    Should Not Be Visible    now-bar    timeout=6s
    Go To    in-game

The Shortcuts Do Not Move When It Comes
    [Tags]    DC-164
    The Box Gets    STOP 1-20 MIX 0
    Should Not Be Visible    now-bar    timeout=6s
    ${was}=    Get Property    ovcp-pads    height
    # a horn alone shows it too
    Click    ovcp-pad-2-20
    Should Be Visible    now-bar
    Text Should Be    now-bar-lane    Air horn
    Take Screenshot    now-bar-horn
    ${is}=    Get Property    ovcp-pads    height
    Should Be Equal    ${is}    ${was}
    Click    ovcp-stopnow
    OVCP Log Should Contain    → STOP 2-20 MIX 0
    Should Not Be Visible    now-bar

A Button Of One's Own Arms Another Length
    [Tags]    DC-163
    Click    ingame-edit
    Take Screenshot    transition-edit
    Click    edit-add
    Sleep    0.3s
    Click    shortcut-add-arm
    Text Should Be    shortcut-action-0-length    4 s
    Click    shortcut-action-0-length
    Sleep    0.3s
    Click    shortcut-pick-8000
    Text Should Be    shortcut-action-0-length    8 s
    Item Property Should Be    shortcut-size-XS    on    true
    Take Screenshot    transition-editor
    Click    shortcut-save
    Should Not Be Visible    shortcut-dialog
    Click    edit-done
    Click    ovcp-s1
    OVCP Log Should Contain    → TRANSITION ARM CROSSFADE 8000
    Item Property Should Be    ovcp-s1    lit    true
    # each says its own length
    Item Property Should Be    ovcp-crossfade    lit    false
    Take Screenshot    transition-own

They Can Be Moved And Removed As Any Shortcut
    [Tags]    DC-163
    Click    ingame-edit
    Right Click    edit-s1
    Click    edit-menu-remove
    Click    edit-ask-yes
    Should Not Be Visible    edit-s1
    ${x}=    Get Property    edit-cut    x
    Drag    edit-cut    edit-beat
    ${now}=    Get Property    edit-beat    x
    Should Be Equal    ${now}    ${x}
    Click    edit-done
    # the length has no button now: the crossfade that is there is lit
    Item Property Should Be    ovcp-crossfade    lit    true

In Light Too
    [Tags]    DC-163    DC-164
    The Box Gets    LOADBG 1-60 goals/rock-the-rink
    Go To Setup    look
    Click    skin-light
    Go To    in-game
    Click    ovcp-pad-1-20
    Should Be Visible    now-bar
    Item Property Should Be    ovcp-pad-how-1-60    text    crossfade
    Take Screenshot    transition-light
    Go To    planning
    Take Screenshot    now-bar-light
    Go To Setup    look
    Click    skin-dark
    Click    ovcp-stopnow
    Go To    in-game
