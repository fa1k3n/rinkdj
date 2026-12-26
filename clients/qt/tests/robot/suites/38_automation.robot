*** Settings ***
Documentation     The Automation view (#335) against a real ovdj-engine: a script is chosen, set up, and does what it says.
Resource          ../resources/common.resource
Suite Setup       Start With Songs
Suite Teardown    Stop OV DJ Desktop
Test Teardown     Screenshot If Failed

*** Variables ***
${OWN}            SEPARATOR=\n
...               return {
...               ${SPACE * 2}name = "When a lane is pressed",
...               ${SPACE * 2}line = "{lane}: {what}",
...               ${SPACE * 2}params = {
...               ${SPACE * 4}lane = { type = "lane", label = "Lane", order = 1 },
...               ${SPACE * 4}what = { type = "text", label = "Say", default = "hello", order = 2 },
...               ${SPACE * 2}},
...               ${SPACE * 2}run = function(p)
...               ${SPACE * 4}ovdj.on("pressed", function(e)
...               ${SPACE * 6}if e.lane == p.lane then ovdj.log(p.what) end
...               ${SPACE * 4}end)
...               ${SPACE * 2}end,
...               }

*** Keywords ***
Start With Songs
    Start OV DJ Desktop
    The Box Gets    ENDPOINT 1-60 goals/rock-the-rink 6000
    The Box Gets    LOADBG 1-60 goals/rock-the-rink
    The Box Gets    LOADBG 1-60 goals/rock-the-rink
    The Box Gets    LOADBG 1-20 pause/organ-loop

The Box Gets
    [Arguments]    ${line}
    ${reply}=    Other Client Sends    ${line}
    Should Start With    ${reply}    20

*** Test Cases ***
The View Offers The Scripts
    [Tags]    DC-128
    Go To    automation
    Text Should Contain    auto-note    Nothing runs by itself yet
    Text Should Be    script-hand-over-name    Hand over when a song ends
    Should Be Visible    script-goal-song-add
    Should Be Visible    script-period-end-add
    Take Screenshot    automation-scripts

A Hand-Over Is Set Up And The Next Lane Starts When The Song Ends
    [Tags]    DC-128    DC-129    RP-165
    Click    script-hand-over-add
    # not before both lanes are chosen, and a lane does not go over to itself
    Should Be Disabled    auto-make
    Click    auto-set-from-1-60
    Should Not Be Visible    auto-set-to-1-60
    Click    auto-set-to-1-20
    Click    auto-set-length-less
    Click    auto-set-length-less
    Item Property Should Be    auto-set-length    text    2 s
    Take Screenshot    automation-new
    Click    auto-make
    Text Should Be    auto-1-name    Hand over when a song ends
    Text Should Be    auto-1-says    Home goal to Break music
    Text Should Be    auto-1-fired    Not yet
    OVCP Send    PLAY 1-60
    Go To    in-game
    Text Should Be    ovcp-pad-then-1-60    Break music    timeout=5s
    Go To    automation
    Text Should Contain    auto-log-0    PLAY Home goal THEN Break music MIX 2000    timeout=12s
    Text Should Not Contain    auto-1-fired    Not yet
    # the next lane plays
    OVCP Log Should Contain    "layer":"1-20","clip":"pause/organ-loop","position":0
    OVCP Send    STOP 1-20
    Take Screenshot    automation-one

What Is Set Is Changed At Once
    [Tags]    DC-129
    Click    auto-1
    # beats or a length, as the way it goes over
    Should Not Be Visible    auto-set-beats
    Click    auto-set-how-beat
    OVCP Log Should Contain    → AUTOMATION SET 1 PARAMS {"how":"beat"}
    Should Be Visible    auto-set-beats
    Should Not Be Visible    auto-set-length
    Click    auto-set-beats-more
    Item Property Should Be    auto-set-beats    text    9
    Type Into    auto-set-beats    16
    Press Key    Return
    Item Property Should Be    auto-set-beats    text    16
    Type Into    auto-name    Into the music
    Press Key    Return
    Text Should Be    auto-1-name    Into the music
    Take Screenshot    automation-chosen

The Chip In The Set List Opens It
    [Tags]    DC-130    DC-99
    Go To    planning
    Click    plan-1-60-then
    Should Be Visible    hand-automation
    Take Screenshot    chip
    Click    hand-automation
    Should Be Visible    view-automation
    Item Property Should Be    auto-name    text    Into the music
    # as set in the set list, it is the same one
    Go To    planning
    Click    plan-1-60-then
    Click    hand-fade
    Click    hand-done
    Go To    automation
    Item Property Should Be    auto-set-length    text    4 s

It Is Turned Off And On And Removed
    [Tags]    DC-128
    Click    auto-1-on
    Item Property Should Be    auto-1-on    on    false
    Go To    planning
    Should Not Be Visible    plan-1-60-then
    Go To    automation
    Click    auto-1-on
    Item Property Should Be    auto-1-on    on    true
    Click    auto-1
    Click    auto-remove
    Should Not Be Visible    auto-1
    Text Should Contain    auto-note    Nothing runs by itself yet

A Script Of The Venue's Own
    [Tags]    DC-131    RP-162
    Write Script    pressed.lua    ${OWN}
    Text Should Be    script-pressed-name    When a lane is pressed    timeout=8s
    Text Should Contain    script-pressed-about    pressed.lua
    Click    script-pressed-add
    Click    auto-set-lane-1-20
    Type Into    auto-set-what-text    the music starts
    Press Key    Return
    Click    auto-make
    Text Should Be    auto-1-says    Break music: the music starts
    OVCP Send    PLAY 1-20
    Text Should Be    auto-log-0    the music starts
    OVCP Send    STOP 1-20
    # one that never ends is off, and the reason is there
    Write Script    pressed.lua    return { name = "Endless", params = { lane = { type = "lane" }, what = { type = "text" } }, run = function() while true do end end }
    Text Should Contain    auto-1-says    Off: it did not come to an end    timeout=8s
    Take Screenshot    automation-error
    Click    auto-1
    Click    auto-remove

A Script Is Read And Not Changed
    [Tags]    DC-131
    Click    auto-add
    Click    script-goal-song-show
    Text Should Contain    script-whose    cannot be changed
    Text Should Contain    script-text    ovdj.on("goal"
    Take Screenshot    automation-script
    Item Property Should Be    script-text    readOnly    true
    Click    script-back
    Text Should Contain    auto-folder    /scripts on the computer that runs the Engine; change them there
    # one of the venue's own is no other
    Click    script-pressed-show
    Text Should Contain    script-whose    It is your own, kept in
    Item Property Should Be    script-text    readOnly    true
    # nor by a line of OVCP
    ${reply}=    Other Client Sends    AUTOMATION COPY goal-song
    Should Start With    ${reply}    403

An Alert Counts Down In In-game And Goes
    [Tags]    DC-144    DC-148    RP-181
    Go To    in-game
    Should Not Be Visible    ovcp-alerts
    # between 1 and 2 minutes from now, whatever the time is
    ${time}=    Evaluate    (datetime.datetime.now() + datetime.timedelta(minutes=2)).strftime("%H:%M")    datetime
    The Box Gets    AUTOMATION ADD alert PARAMS {"text":"Raffle: read the numbers","time":"${time}","before":130}
    Text Should Be    ovcp-alert-0    Raffle: read the numbers
    Text Should Contain    ovcp-alert-time-0    1:
    Take Screenshot    alert
    # it stands in the way of no shortcut
    The Box Gets    LOADBG 1-20 pause/warmup-mix
    Click    ovcp-pad-1-20
    Text Should Contain    ovcp-np-title    Organ Loop
    Take Screenshot    alert-playing
    # a press closes it here; the server still has it, for the other screens
    Click    ovcp-alert-0
    Should Not Be Visible    ovcp-alerts
    ${state}=    Other Client Reads    INFO
    Should Contain    ${state}    Raffle: read the numbers
    Go To    automation
    Text Should Be    auto-alert-0    Raffle: read the numbers
    Take Screenshot    automation-alerts

The Clock By Hand Tells Of The Last Minute
    [Tags]    DC-149    RP-182    RP-183
    The Box Gets    AUTOMATION ADD one-minute PARAMS {}
    The Box Gets    MATCH SET PERIOD 2 CLOCK 38:56
    Go To    in-game
    Click    ovcp-score
    Text Should Be    ovcp-clock-run    Start the clock
    Take Screenshot    clock-by-hand
    Click    ovcp-clock-run
    Text Should Be    ovcp-clock-run    Stop the clock
    Text Should Be    ovcp-alert-0    1 minute left of the 2nd period: announce it    timeout=12s
    Text Should Contain    ovcp-alert-time-0    0:5
    Click    ovcp-clock-run
    Should Not Be Visible    ovcp-alert-time-0
    # and it goes away by itself
    The Box Gets    MATCH SET CLOCK 40:00
    Should Not Be Visible    ovcp-alerts
    Click    ovcp-score

The Countdown Steps Back When Somebody Takes Over
    [Tags]    DC-144    RP-178
    Go To    in-game
    The Box Gets    STOP 1-20
    Text Should Be    ovcp-np-title    Nothing playing
    The Box Gets    LOADBG 1-20 pause/warmup-mix
    The Box Gets    LOADBG 2-10 sfx/make-some-noise
    ${start}=    Evaluate    (datetime.datetime.now() + datetime.timedelta(minutes=4)).strftime("%H:%M")    datetime
    The Box Gets    AUTOMATION ADD countdown PARAMS {"start":"${start}","warmup":"1-20","home":"1-60","before":60,"ahead":600}
    The Box Gets    MATCH SET PERIOD 0
    Should Not Be Visible    ovcp-alerts
    Click    ovcp-pad-1-20
    Text Should Be    ovcp-alert-0    Entrance
    Text Should Contain    ovcp-alert-time-0    2:
    Take Screenshot    countdown
    Click    ovcp-pad-2-10
    Text Should Be    ovcp-alert-0    You took over: no entrance by itself
    Should Not Be Visible    ovcp-alert-time-0
