*** Settings ***
Documentation     A goal song for each player (#402) against a real ovdj-engine: the list in Automation, and the goal shortcut that asks
...               who scored when OVR does not tell.
Resource          ../resources/common.resource
Suite Setup       Start With Songs
Suite Teardown    Stop OV DJ Desktop
Test Teardown     Screenshot If Failed

*** Keywords ***
Start With Songs
    Start OV DJ Desktop
    The Box Gets    LOADBG 1-60 goals/rock-the-rink
    The Box Gets    LOADBG 1-20 pause/organ-loop

The Box Gets
    [Arguments]    ${line}
    ${reply}=    Other Client Sends    ${line}
    Should Start With    ${reply}    20

A Player Gets The Song
    [Arguments]    ${number}    ${search}
    Type Into    auto-set-home_players-new    ${number}
    Click    auto-set-home_players-choose
    Text Should Be    player-song-title    Goal song for number ${number}
    Type Into    player-song-search    ${search}
    Click    player-song-song-0

*** Test Cases ***
Players And Their Songs Are Set In Automation
    [Tags]    DC-137    RP-174
    Go To    automation
    Click    script-goal-song-add
    Click    auto-set-home-1-60
    Click    auto-make
    Text Should Be    auto-1-name    Goal song at a goal
    A Player Gets The Song    17    away horn
    OVCP Log Should Contain    → AUTOMATION SET 1 PARAMS {"home_players":[{"clip":"goals/away-horn","number":17}]}
    Text Should Be    auto-set-home_players-17-song    Away Horn
    A Player Gets The Song    1    organ
    A Player Gets The Song    4    organ
    Text Should Be    auto-set-home_players-4-song    Organ Loop
    Take Screenshot    players-list
    Click    auto-set-home_players-4-remove
    Should Not Be Visible    auto-set-home_players-4-song

The Goal Shortcut Asks Who Scored
    [Tags]    DC-138    RP-173
    Go To    in-game
    Click    ovcp-pad-1-60
    Should Be Visible    who-17
    Text Should Contain    who-title    Home goal: who scored?
    Take Screenshot    who-scored
    Click    who-17
    Should Not Be Visible    who-scored
    OVCP Log Should Contain    → PLAY 1-60 goals/away-horn ONCE    timeout=3s
    Text Should Be    ovcp-np-title    Away Horn
    Click    ovcp-stop
    Sleep    1s
    # the lane is as it was: the team's song and nothing else
    Go To    planning
    Should Be Visible    plan-1-60-0
    Should Not Be Visible    plan-1-60-1

The Number Can Be Typed
    [Tags]    DC-138
    Go To    in-game
    Press Key    F1
    Should Be Visible    who-scored
    # there is a 1 and a 17: it waits for more
    Press Key    1
    Should Be Visible    who-scored
    Press Key    Return
    OVCP Log Should Contain    → PLAY 1-60 pause/organ-loop ONCE    timeout=3s
    Text Should Be    ovcp-np-title    Organ Loop
    Click    ovcp-stop
    Sleep    1s

What Is Live Works Under The Question
    [Documentation]    #422: Stop now, Stop music, Announce and the shortcuts are neither covered nor dead while it is asked who scored.
    ...                The stops are in the bar, which is there while something is heard (#419).
    [Tags]    DC-138    DC-164
    OVCP Send    PLAY 1-20
    Should Be Visible    now-bar
    Click    ovcp-pad-1-60
    Should Be Visible    who-scored
    FOR    ${name}    IN    ovcp-announce    ovcp-stop    ovcp-stopnow
        Should Not Overlap    who-card    ${name}
    END
    Take Screenshot    who-scored-beside
    Click    ovcp-announce
    Item Property Should Be    ovcp-announce    on    true
    Click    ovcp-announce
    # it still asks
    Should Be Visible    who-scored    timeout=0.1s
    Click    ovcp-stopnow
    Should Not Be Visible    who-scored    timeout=0.3s
    Sleep    1.5s
    Text Should Be    ovcp-np-title    Nothing playing
    # beside it, on nothing: only closed
    Click    ovcp-pad-1-60
    Should Be Visible    who-scored
    Click    ovcp-nav-in-game
    Should Not Be Visible    who-scored

With Nobody Chosen It Is The Team's
    [Tags]    DC-138
    Press Key    F1
    Should Be Visible    who-scored
    Should Not Be Visible    who-scored    timeout=3s
    Text Should Be    ovcp-np-title    Rock The Rink
    Click    ovcp-stop
    Sleep    1s
    # Esc: nothing at all
    Press Key    F1
    Should Be Visible    who-scored
    Press Key    Escape
    Should Not Be Visible    who-scored
    Sleep    1.5s
    Text Should Be    ovcp-np-title    Nothing playing
