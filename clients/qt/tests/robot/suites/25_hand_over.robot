*** Settings ***
Documentation     One shortcut goes over to another, and one press starts several (#220), against a real ovdj-engine: set up in Game type
...               and in the deck's editor, pressed in In-game and on the Stream Deck.
Resource          ../resources/common.resource
Suite Setup       Start With Songs
Suite Teardown    Stop OV DJ Desktop
Test Teardown     Screenshot If Failed

*** Keywords ***
Start With Songs
    Start OV DJ Desktop
    The Box Gets    LANE ADD 2-20 "Air horn"
    The Box Gets    LOADBG 1-60 goals/rock-the-rink
    The Box Gets    LOADBG 1-60 goals/rock-the-rink
    The Box Gets    LOADBG 1-20 pause/organ-loop
    The Box Gets    LOADBG 2-20 sfx/make-some-noise

The Box Gets
    [Arguments]    ${line}
    ${reply}=    Other Client Sends    ${line}
    Should Start With    ${reply}    202

Edit Home Goal
    Right Click    plan-1-60-head
    Click    lane-menu-edit

The Dialog Says
    [Arguments]    ${text}
    Edit Home Goal
    ${now}=    Get Text    lane-says
    IF    $text not in $now    Click    lane-cancel
    Should Contain    ${now}    ${text}

The Chip Is Break Music's
    [Arguments]    ${chip}
    Item Property Should Be    ${chip}    text    Break music
    Item Property Should Be    ${chip}    icon    pause
    Item Property Should Be    ${chip}    look    violet

*** Test Cases ***
Without A Hand-Over Nothing Is Said Of One
    [Tags]    DC-97
    Should Not Be Visible    ovcp-pad-then-1-60

A Shortcut Is Set Up To Go Over To Another And To Start A Sound Effect
    [Tags]    DC-98
    Go To    planning
    Edit Home Goal
    Should Be Visible    lane-mix-0
    Click    lane-then-1-20
    Text Should Contain    lane-says    at the end of the song
    # that is what the end of its song does now
    Should Not Be Visible    lane-mix-0
    Click    lane-n-2000
    Click    lane-with-2-20
    # the one it goes over to is only made ready: it is not among those that start
    Should Not Be Visible    lane-with-1-20
    Should Be Visible    lane-with-1-50
    Item Property Should Be    lane-with-2-20    on    true
    Item Property Should Be    lane-n-2000    kind    acc
    Take Screenshot    hand-over-gametype
    Click    lane-save
    OVCP Log Should Contain    → LANE SET 1-60 THEN 1-20 MIX 2000 WITH 2-20
    Text Should Be    plan-1-60-then    Break music
    # on the beat: once it is saved, what the songs that are next will do is said, here that no beats are known
    Edit Home Goal
    Click    lane-beat
    Click    lane-n-16
    Click    lane-save
    OVCP Log Should Contain    → LANE SET 1-60 THEN 1-20 BEAT 16
    # the dialog has what the server has said when it is opened
    Wait Until Keyword Succeeds    5s    0.2s    The Dialog Says    The songs that are next: a crossfade: no beats known
    Click    lane-fade
    Click    lane-save
    OVCP Log Should Contain    → LANE SET 1-60 THEN 1-20 MIX 4000

One Press Starts Both And It Goes Over
    [Tags]    DC-97    DC-98
    Go To    in-game
    # the chip is on the shortcut that plays, and on no other (#330)
    Should Not Be Visible    ovcp-pad-then-1-60
    Click    ovcp-pad-1-60
    Text Should Be    ovcp-pad-then-1-60    Break music
    The Chip Is Break Music's    ovcp-pad-then-1-60
    Text Should Contain    ovcp-pad-state-1-60    PLAYING
    Text Should Be    ovcp-pad-state-1-20    NEXT
    OVCP Log Should Contain    101 PLAY
    Take Screenshot    hand-over-ingame
    # what comes in at the end of the song, now
    The Box Gets    PLAY 1-60 THEN
    Text Should Contain    ovcp-pad-state-1-20    PLAYING
    # both are heard while they cross over (#266)
    Text Should Be    ovcp-pad-state-1-60    PLAYING    timeout=1s
    Take Screenshot    hand-over-crossing
    Item Property Should Be    ovcp-pad-1-60    st    cued    timeout=6s
    The Box Gets    STOP 1-20 MIX 0
    The Box Gets    STOP 2-20 MIX 0

The Set List Shows Where A Lane Goes Over To
    [Tags]    DC-99
    Go To    planning
    Should Be Visible    plan-1-60-then
    Text Should Be    plan-1-60-then    Break music
    The Chip Is Break Music's    plan-1-60-then
    Should Not Be Visible    plan-1-50-then
    Take Screenshot    hand-over-setlist
    # AUTO does not make it play its own next song: the other one comes
    The Box Gets    LANE SET 1-60 AUTO ON
    Item Property Should Be    plan-1-60-auto    on    true
    # the switch has two states: where the lane goes over to is the chip's to say (#330)
    Item Property Should Be    plan-1-60-auto    says    Plays on by itself
    Click    plan-view-timeline
    Text Should Be    tl-1-60-then    Break music
    The Chip Is Break Music's    tl-1-60-then
    Text Should Be    tl-1-60-gap-0    Waits for the next press
    The Box Gets    LANE SET 1-60 AUTO OFF
    Item Property Should Be    tl-1-60-auto    on    false
    Item Property Should Be    tl-1-60-auto    says    Each song waits for a press
    Click    plan-view-covers

A Click On The Chip Opens The Settings Of The Hand-Over
    [Tags]    DC-99
    Click    plan-1-60-then
    Item Property Should Be    hand-then-1-20    kind    acc
    Item Property Should Be    hand-n-4000    kind    acc
    # what a press also starts is the dialog's
    Should Not Be Visible    hand-with-2-20
    Take Screenshot    hand-over-chip-covers
    Click    hand-n-8000
    OVCP Log Should Contain    → LANE SET 1-60 THEN 1-20 MIX 8000
    Item Property Should Be    hand-n-8000    kind    acc
    Click    hand-then-1-50
    OVCP Log Should Contain    → LANE SET 1-60 THEN 1-50 MIX 8000
    Text Should Be    plan-1-60-then    Away goal
    Click    hand-then-1-20
    Text Should Be    plan-1-60-then    Break music
    Click    hand-done
    Should Not Be Visible    hand-done

The Chip Stays In Sight On A Long Lane And Is Removed From There
    [Tags]    DC-99
    Click    plan-view-timeline
    FOR    ${i}    IN RANGE    6
        The Box Gets    LOADBG 1-60 pause/organ-loop
    END
    Item Property Should Be    tl-1-60-then    floats    true
    Take Screenshot    hand-over-chip-long
    Click    tl-1-60-then
    Item Property Should Be    hand-then-1-20    kind    acc
    Take Screenshot    hand-over-chip-timeline
    # Esc closes it and nothing else
    Press Key    Escape
    Should Not Be Visible    hand-done
    Click    tl-1-60-then
    Click    hand-remove
    OVCP Log Should Contain    → LANE SET 1-60 THEN OFF
    Should Not Be Visible    tl-1-60-then
    Should Not Be Visible    hand-done
    The Box Gets    LANE SET 1-60 THEN 1-20 MIX 4000
    Should Be Visible    tl-1-60-then
    Click    plan-view-covers

The Deck Has A Key For It And Its Editor Lists The Lanes
    [Tags]    SD-29    SD-30
    Add A Controller    deck
    Stream Deck Should Be    ovcp    true    timeout=10s
    # the transitions, at the left of the lowest row (#419)
    Deck Key Should Be    24    icon    tcut
    Deck Key Should Be    24    lit    true
    Deck Key Should Be    25    lit    false
    Click    deck-edit-0
    Text Should Be    deck-starts-name    Home goal
    Click    deck-with-1-40
    OVCP Log Should Contain    → LANE SET 1-60 WITH 2-20 1-40
    Click    deck-with-1-40
    OVCP Log Should Contain    → LANE SET 1-60 WITH 2-20
    Take Screenshot    hand-over-deck
    The Box Gets    LOADBG 1-20 pause/organ-loop
    Press Deck Key    0
    Press Deck Key    25
    OVCP Log Should Contain    → TRANSITION ARM CROSSFADE 4000
    Deck Key Should Be    25    lit    true
    Deck Key Should Be    24    lit    false
    Deck Pictures    hand-over-keys
    The Box Gets    PLAY 1-60 THEN
    Deck Key Should Be    4    lit    true
