*** Settings ***
Documentation     The modes for handball (#454) and basketball (#455): chosen in Sessions, each gives its shortcuts and how it is played.
Resource          ../resources/common.resource
Suite Setup       Start OV DJ Desktop
Suite Teardown    Stop OV DJ Desktop
Test Teardown     Screenshot If Failed

*** Test Cases ***
Handball Gives Its Shortcuts And Its Two Halves
    [Tags]    DC-159    RP-189
    Start From    4    Handball
    Text Should Be    format-says    2 periods of 30 min. Intermission 10 min.
    Text Should Be    format-3    Handball 2 × 30
    Go To    in-game
    Names Should Be    1-60=Home goal    1-50=Away goal    1-40=7-metre throw    1-30=Suspension    1-25=Time-out    1-20=Break music    1-10=Half-time    2-10=Crowd SFX
    Text Should Be    ingame-background    handball
    Take Screenshot    handball

The Half Is Nearly Over And Half-Time Music Takes Over
    [Tags]    DC-159    RP-189
    OVCP Send    LOADBG 1-10 pause/organ-loop
    OVCP Send    LOADBG 1-60 goals/rock-the-rink
    Click    ovcp-pad-1-60
    Text Should Contain    ovcp-np-title    Rock The Rink
    OVCP Send    MATCH SET PERIOD 1 CLOCK 28:59 RUN ON
    Text Should Be    ovcp-period    Half 1
    Text Should Be    ovcp-alert-0    1 minute left of the 1st half: announce it    timeout=8s
    Take Screenshot    handball-alert
    OVCP Send    MATCH SET CLOCK 29:59
    Text Should Contain    ovcp-np-title    Organ Loop    timeout=8s
    OVCP Send    STOP 1-10 MIX 0

Basketball Gives Its Shortcuts And Its Four Quarters
    [Tags]    DC-159    RP-189
    Start From    5    Basketball
    Text Should Be    format-says    4 periods of 10 min, then overtime of 5 min. Intermission 2 min.
    Go To    in-game
    Names Should Be    1-60=Home basket    1-65=Home three    1-50=Away basket    1-55=Away three    1-30=Free throw
    ...    1-25=Time-out    1-20=Break music    1-40=Starting five    1-10=Half-time    2-10=Crowd SFX
    Text Should Be    ingame-background    basketball
    OVCP Send    MATCH SET PERIOD 4 CLOCK 35:00
    Text Should Be    ovcp-period    Quarter 4
    Take Screenshot    basketball

The Starting Five Walk On With A Song For Each Press
    [Tags]    RP-189
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    OVCP Send    LOADBG 1-40 pause/warmup-mix
    Click    ovcp-pad-1-40
    Text Should Contain    ovcp-np-title    Rock The Rink
    Click    ovcp-pad-1-40
    Text Should Be    ovcp-np-title    Nothing playing    timeout=5s
    Click    ovcp-pad-1-40
    Text Should Contain    ovcp-np-title    Warmup Mix
    OVCP Send    STOP 1-40 MIX 0

Hockey Is Played As Hockey Again
    [Tags]    RP-189
    Start From    0    Hockey
    Text Should Contain    format-says    3 periods of 20 min

*** Keywords ***
Start From
    [Arguments]    ${place}    ${name}
    Go To    sessions
    Text Should Be    gt-file-${place}    ${name}
    Click    gt-file-${place}-start
    Click    gametype-confirm
    Text Should Be    gametype-preview-head    Loaded
    Click    gametype-cancel

Names Should Be
    [Arguments]    &{names}
    FOR    ${lane}    ${name}    IN    &{names}
        Text Should Be    ovcp-pad-name-${lane}    ${name}
    END
