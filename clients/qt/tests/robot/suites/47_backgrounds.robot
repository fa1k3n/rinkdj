*** Settings ***
Documentation     The background is the arena of the game type's sport (#441), and plain without one.
Resource          ../resources/common.resource
Suite Setup       Start OV DJ Desktop
Suite Teardown    Stop OV DJ Desktop
Test Teardown     Screenshot If Failed

*** Test Cases ***
Another Sport's Game Type Changes The Background
    [Tags]    DC-158    RP-188
    Start From    0    Hockey
    Text Should Be    ingame-background    hockey
    Take Screenshot    background-hockey
    Start From    3    Professional wrestling
    Text Should Be    ingame-background    wrestling
    Take Screenshot    background-wrestling

One's Own Game Type Chooses Its Sport
    [Tags]    DC-158    RP-188
    Go To    sessions
    Click    gt-saveas
    Text Should Be    gt-sport    Professional wrestling
    FOR    ${sport}    IN    bandy    skating    basketball    hall    handball
        Click    gt-sport
        Click    gt-sport-${sport}
        Go To    in-game
        Text Should Be    ingame-background    ${sport}
        Take Screenshot    background-${sport}
        Go To    sessions
        Click    gt-saveas
    END
    Take Screenshot    sport-choice
    Type Into    gt-saveas-name    Our hall
    Click    gt-saveas-ok
    Text Should Be    gt-file-6    Our hall
    Start From    0    Hockey
    Text Should Be    ingame-background    hockey
    Start From    6    Our hall
    Text Should Be    ingame-background    handball
    # the same court in Light (#417)
    Go To Setup    look
    Click    skin-light
    Go To    in-game
    Take Screenshot    background-light
    Go To Setup    look
    Click    skin-dark

Without A Sport It Is Plain
    [Tags]    DC-158    RP-188
    OVCP Send    GAMETYPE SPORT NONE
    Go To    in-game
    Text Should Be    ingame-background    plain
    Take Screenshot    background-plain
    # one that this app does not know
    OVCP Send    GAMETYPE SPORT curling
    Text Should Be    ingame-background    plain

*** Keywords ***
Start From
    [Arguments]    ${place}    ${name}
    Go To    sessions
    Text Should Be    gt-file-${place}    ${name}
    Click    gt-file-${place}-start
    Click    gametype-confirm
    Text Should Be    gametype-preview-head    Loaded
    Click    gametype-cancel
    Go To    in-game
