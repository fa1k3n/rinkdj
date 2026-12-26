*** Settings ***
Documentation     The Stream Deck in the desktop app (#81, requirements/04-sd-stream-deck.md): the app drives the deck itself,
...               with keys from its own view of a real ovdj-engine, and presses that go out on its own OVCP connection.
...               The deck is a fake one in memory (OVDJ_DECK_DEVICE=fake); the automation port presses its keys and
...               writes their pictures. What the client sent is read from its OVCP terminal's log.
Resource          ../resources/common.resource
Suite Setup       Start OV DJ Desktop With OVCP
Suite Teardown    Stop OV DJ Desktop
Test Teardown     Screenshot If Failed

*** Keywords ***
Start OV DJ Desktop With OVCP
    Start OVCP Server
    Start Client
    Client Should Be Connected
    OVCP Should Be Connected

Deck Should Be Ready
    Stream Deck Should Be    enabled    true
    Stream Deck Should Be    deck    true
    Stream Deck Should Be    ovcp    true    timeout=10s

*** Test Cases ***
No Stream Deck Is Used Before It Is Added
    [Tags]    SD-12    DC-154
    Go To Setup    controllers
    Should Be Visible    control-none
    Stream Deck Should Be    enabled    false
    Stream Deck Should Be    keys    []

Adding The Stream Deck Shows The Server's Lanes On Its Keys
    [Tags]    SD-02    SD-11    SD-12    SD-14
    Add A Controller    deck
    Deck Should Be Ready
    Text Should Be    control-1-name    Stream Deck XL
    Text Should Be    control-status    Connected
    Text Should Be    status-deck    Deck
    # the lanes of a normal match, by channel, the highest layer first
    Deck Key Should Be    0    label    Home goal
    Deck Key Should Be    0    sub    Nothing cued
    Deck Key Should Be    8    label    Stop music
    # no keys for the score, the clock or a new game (SD-26)
    Deck Key Should Be    16    label    ${EMPTY}
    Take Screenshot    deck-settings
    Deck Pictures    deck-on

The Deck Is Greeted When It Is Connected
    [Tags]    SD-32
    Stream Deck Should Be    greeted    1
    Stream Deck Should Be    greeting    false    timeout=5s
    Stream Deck Should Be    greet    true
    Open Controller    1
    Take Screenshot    deck-greet    item=toggle-deck-greet
    Click    toggle-deck-greet
    Stream Deck Should Be    greet    false
    Click    control-1-on
    Stream Deck Should Be    enabled    false
    Click    control-1-on
    Deck Should Be Ready
    Stream Deck Should Be    greeted    1
    Click    toggle-deck-greet
    Stream Deck Should Be    greet    true

A Key Press Goes Out On The App's Own Connection
    [Tags]    SD-11    SD-13    SD-14
    ${reply}=    Other Client Sends    LOADBG 1-60 goals/rock-the-rink
    Should Start With    ${reply}    202
    Deck Key Should Be    0    sub    Cued · Rock The Rink
    Press Deck Key    0
    OVCP Log Should Contain    → PLAY 1-60${SPACE}${SPACE}\[REQ
    Deck Key Should Be    0    lit    true
    Deck Key Should Be    11    label    Home goal
    Deck Key Should Be    12    label    Rock The Rink
    Deck Pictures    deck-playing
    Press Deck Key    0
    OVCP Log Should Contain    → STOP 1-60 MIX 800
    Deck Key Should Be    0    lit    false    timeout=5s

Announce On The Deck Ducks Every Channel
    [Tags]    SD-13
    # on and off: a setting; held is the default
    Open Controller    1
    Click    control-announce-toggle
    Press Deck Key    10
    OVCP Log Should Contain    → MIXER 1 DUCK 0.20 300
    OVCP Log Should Contain    → MIXER 2 DUCK 0.20 300
    Deck Key Should Be    10    label    Announcing
    Press Deck Key    10
    OVCP Log Should Contain    → MIXER 1 DUCK 1.0 800
    Deck Key Should Be    10    label    Announce

Announce Is Held
    [Tags]    SD-20
    Open Controller    1
    Click    control-announce-hold
    Stream Deck Should Be    announce    hold
    Deck Key Should Be    10    sub    Hold · to 20%
    Press Deck Key    10    hold=1s
    Deck Key Should Be    10    label    Announce
    Deck Key Should Be    10    lit    false
    Take Screenshot    deck-announce-hold    item=control-announce-hold
    Click    control-announce-toggle
    Stream Deck Should Be    announce    toggle
    Click    control-announce-hold

The Keys Follow A Change From Another Screen
    [Tags]    SD-14    SD-17    SD-18
    ${reply}=    Other Client Sends    LANE SET 1-50 COLOR #aa3311 ICON trophy
    Should Start With    ${reply}    202
    Deck Key Should Be    1    color    \#aa3311
    Deck Key Should Be    1    icon    trophy
    ${reply}=    Other Client Sends    LANE ADD 2-40 "Air horn"
    Should Start With    ${reply}    202
    # over Crowd SFX in its group
    Deck Key Should Be    6    label    Air horn

The Keys Are One Grid, Set In Setup
    [Tags]    SD-24
    Open Controller    1
    Text Should Be    deck-cols    8
    Text Should Be    deck-rows    4
    Plug In Deck Model    mini
    Stream Deck Should Be    model    mini
    Text Should Be    control-status    Connected
    # as large as the deck: three shortcuts, then Stop music, Announce, Stop now
    Text Should Be    deck-cols    3
    Text Should Be    deck-rows    2
    Deck Key Should Be    0    label    Home goal
    Deck Key Should Be    3    label    Stop music
    Deck Key Should Be    4    label    Announce
    Deck Key Should Be    5    label    Stop now
    Should Not Be Visible    deck-part
    Click    deck-edit-5
    Text Should Contain    deck-edit-hint    Stop now
    Click    deck-fn-pause
    Deck Key Should Be    5    label    Pause
    # dragged onto another key, they trade places
    Drag    deck-edit-4    deck-edit-0
    Deck Key Should Be    0    label    Announce
    # the shortcut keys take the shortcuts in their order
    Deck Key Should Be    1    label    Home goal
    Deck Key Should Be    4    label    Penalty
    # a larger grid than the deck: the deck shows its part
    Click    deck-cols-more
    Text Should Be    deck-cols    4
    Text Should Contain    deck-part    3 × 2 keys
    Text Should Be    deck-edit-3    ${EMPTY}
    Deck Key Should Be    3    label    Stop music
    Take Screenshot    deck-editor    item=deck-grid
    Deck Pictures    deck-mini
    Click    deck-size-auto
    Should Not Be Visible    deck-part
    Click    deck-reset
    Deck Key Should Be    5    label    Stop now
    Plug In Deck Model    xl
    Text Should Be    deck-cols    8

A Key Sends Commands Of One's Own
    [Tags]    SD-25
    Open Controller    1
    Click    deck-edit-7
    Click    deck-fn-commands
    Type Into    deck-own-name    Horn and pause
    Click    deck-own-icon-horn
    Type Into    deck-own-commands    PLAY 1-10 pause/organ\nPAUSE 1-10
    Text Should Be    deck-edit-7    Horn and pause
    Deck Key Should Be    7    label    Horn and pause
    Deck Key Should Be    7    icon    horn
    # F1 while writing there plays no music, though a song is cued
    Other Client Sends    LOADBG 1-60 goals/rock-the-rink
    Deck Key Should Be    0    sub    Cued · Rock The Rink
    ${before}=    OVCP Log
    Press Key    F1    item=deck-own-commands
    Sleep    0.3s
    ${after}=    OVCP Log
    Should Be Equal As Integers    ${{$after.count("→ PLAY 1-60")}}    ${{$before.count("→ PLAY 1-60")}}
    Take Screenshot    deck-commands    item=deck-own
    Press Deck Key    7
    OVCP Log Should Contain    → PLAY 1-10 pause/organ
    OVCP Log Should Contain    → PAUSE 1-10
    # an error shows on the key for a moment
    Type Into    deck-own-commands    PLAY 1-10 no/such-song
    Press Deck Key    7
    Deck Key Should Be    7    sub    Error 404
    Deck Key Should Be    7    sub    ${EMPTY}    timeout=6s
    # the next key picked has none of it, and this one keeps it
    Click    deck-edit-6
    Click    deck-fn-commands
    Text Should Be    deck-own-name    ${EMPTY}
    Click    deck-edit-7
    Text Should Be    deck-own-commands    PLAY 1-10 no/such-song
    Click    deck-reset

The Deck's Skin And Brightness Are The App's Settings
    [Tags]    SD-07    SD-12
    Open Controller    1
    Click    deck-skin-solarized-dark
    Click    deck-bright-50
    Stream Deck Should Be    skin    solarized-dark
    Stream Deck Should Be    brightness    50
    Stream Deck Should Be    skin    solarized-dark
    Stream Deck Should Be    brightness    50
    Deck Pictures    deck-solarized-dark

The Setting Is Remembered, And No Other Program Is Started
    [Tags]    SD-12
    Stop Client
    Start Client
    Client Should Be Connected
    Deck Should Be Ready
    Stream Deck Should Be    skin    solarized-dark
    # the deck is the app's own: no helper process next to it
    ${children}=    Client Child Processes
    Should Be Empty    ${children}

Without The Server Every Key Is Gray And Does Nothing
    [Tags]    SD-11
    Stop OVCP Server
    Stream Deck Should Be    ovcp    false    timeout=10s
    Deck Key Should Be    11    sub    Not connected
    Deck Key Should Be    0    press    false
    Start OVCP Server
    Stream Deck Should Be    ovcp    true    timeout=15s
    Deck Key Should Be    0    press    true

A Deck That Is Not Found Has A Dot On Its Tab
    [Tags]    DC-85
    Open Controller    1
    Should Not Be Visible    setup-wrong-controllers
    Unplug The Deck
    Should Be Visible    setup-wrong-controllers
    Text Should Contain    control-status    Not found. Check that
    Text Should Contain    control-1-says    Not plugged in
    Take Screenshot    setup-deck-gone
    Plug In Deck Model    xl
    Deck Should Be Ready
    Should Not Be Visible    setup-wrong-controllers

Turning The Stream Deck Off Lets It Go
    [Tags]    SD-12
    Open Controller    1
    Click    control-1-on
    Stream Deck Should Be    enabled    false
    Stream Deck Should Be    deck    false
    Text Should Contain    control-status    Off: it is neither read nor lit

A Free Row Shows How Loud The Arena Is
    [Tags]    SD-33
    Open Controller    1
    Click    control-1-on
    Deck Should Be Ready
    Should Be Disabled    deck-meter-1
    # the transitions are on the lowest (#419)
    Should Be Disabled    deck-meter-4
    Click    deck-meter-3
    Stream Deck Should Be    meter    3
    Text Should Contain    deck-meter-note    from green to red
    # there is no sound on this server: the meter is there, and empty
    Deck Key Should Be    20    meter    0
    Take Screenshot    deck-meter    item=deck-meter-0
    Click    deck-meter-0
    Stream Deck Should Be    meter    0
