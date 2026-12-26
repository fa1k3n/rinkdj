*** Settings ***
Documentation     The Set list, Media, Sessions and Settings on OVCP (#23, #122), and Game type with the lane's look
...               and sound-effect pads (#49, #65, #88), against a real ovdj-engine (fake audio, demo clips). What the client
...               sent is read from its OVCP terminal. Each test has an app and a server of its own: what one leaves, or a
...               failure, is nothing to the next (#436).
Resource          ../resources/common.resource
Test Setup        Start OV DJ Desktop On OVCP
Test Teardown     Run Keywords    Screenshot If Failed    AND    Stop OV DJ Desktop

*** Keywords ***
Start OV DJ Desktop On OVCP
    Start OVCP Server
    Start Client    --ovcp-terminal
    OVCP Should Be Connected
    Resize Window    1366    768
    Should Be Visible    ovcp-ingame

A Crossfade Is Dropped Where The Band Is
    Drag And Hold    tl-tool-mix    tl-1-40-song-2    0.02
    Item Property Should Be    tl-1-40-band    visible    true
    Sleep    0.3s
    Take Screenshot    crossfade-held
    ${band}=    Get Property    tl-1-40-band    x
    ${long}=    Get Property    tl-1-40-band    width
    ${scroll}=    Get Property    tl-1-40-strip    contentX
    Let Go    tl-1-40-song-2    0.02
    Text Should Be    tl-1-40-song-2-join    Crossfade 2 s
    Take Screenshot    crossfade-dropped
    ${mix}=    Get Property    tl-1-40-0    x
    ${song}=    Get Property    tl-1-40-song-2    x
    ${way}=    Get Property    tl-1-40-song-2-way    width
    Should Be True    abs(${mix} + ${song} - ${band}) < 3 and abs(${way} - ${long}) < 3
    ${now}=    Get Property    tl-1-40-strip    contentX
    Should Be True    abs(${now} - ${scroll}) < 1.5

The Shortcuts Are
    [Documentation]    In-game's, in the order of F1 to F8: the first two are wide and under each other, the rest are read row by row.
    [Arguments]    @{addrs}
    ${at}=    Evaluate    []
    FOR    ${a}    IN    @{addrs}
        ${n}=    Get Property    ovcp-pad-${a}    index
        ${at}=    Evaluate    $at + [$n]
    END
    Should Be True    $at == list(range(len($at)))    ${at}

The Strip Is Scrolled Past
    [Arguments]    ${least}
    ${x}=    Get Property    tl-1-40-strip    contentX
    Should Be True    ${x} > ${least}    the playhead is in the middle

The Engine Has The Level Of The Point
    Wait Until Keyword Succeeds    3s    0.1s    The Engine Was Last Told The Point

The Engine Was Last Told The Point
    ${says}=    Get Text    level-point-1
    ${db}=    Evaluate    $says.split(' dB')[0].replace('−', '-').replace('+', '')
    The Engine Was Last Told    ,${{ float($db) }}]]

The Engine Was Last Told
    [Arguments]    ${end}
    ${log}=    OVCP Log
    ${last}=    Evaluate    $log.rsplit('101 LEVELS', 1)[-1][:300]
    Should Contain    ${last}    ${end}

*** Test Cases ***
The Other Views Talk To The Server And Name The Pads
    [Tags]    DC-37
    Go To    planning
    Text Should Be    ovcp-conn    Connected
    Text Should Contain    footer-server    Server 127.0.0.1:
    # the Stream Deck is the helper's, set in Settings: no Deck view
    Should Not Be Visible    ovcp-nav-deck
    Should Be Visible    plan-1-20
    ${title}=    Get Property    plan-1-20    title
    Should Be Equal    ${title}    Break music
    # the score is In-game's alone (#168), and is corrected there
    Should Not Be Visible    ovcp-score
    Take Screenshot    planning
    Go To    in-game
    Text Should Be    ovcp-score-home    0
    Click    ovcp-score
    Click    ovcp-score-home-plus
    OVCP Log Should Contain    → MATCH SET HOME 1
    Text Should Be    ovcp-score-home    1
    Click    ovcp-score-home-minus
    OVCP Log Should Contain    → MATCH SET HOME 0
    Click    ovcp-period-next
    OVCP Log Should Contain    → MATCH SET PERIOD
    Click    ovcp-score
    Should Not Be Visible    ovcp-score-editor

F1 To F8 And Esc Act On The Other Views Too
    [Tags]    DC-37
    Go To    planning
    OVCP Send    LOADBG 1-60 goals/rock-the-rink
    # the OVCP terminal, a window of its own, had the keys: the view gets them back
    Press Key    F1    item=view-planning
    OVCP Log Should Contain    → PLAY 1-60${SPACE}${SPACE}\[REQ
    # Esc stops what sounds, once the server said it plays
    Sleep    0.5s
    Press Key    Escape    item=view-planning
    OVCP Log Should Contain    → STOP 1-60 MIX 800

Planning Shows What Each Press Plays And Moves It
    [Tags]    DC-60
    OVCP Send    LOADBG 1-20 pause/organ-loop
    OVCP Send    LOADBG 1-20 pause/warmup-mix
    # a mix: two songs on one press
    OVCP Send    LOADBG 1-20 goals/rock-the-rink LENGTH 10000
    OVCP Send    LOADBG 1-20 goals/away-horn SEEK 1000 LENGTH 5000 AUTO
    Go To    planning
    Text Should Be    plan-1-20-0    › Organ Loop
    Text Should Be    plan-1-20-1    · Warmup Mix
    Text Should Be    plan-1-20-2    · Rock The Rink → Away Horn
    # a click makes it the next one, and nothing changes place
    Click    plan-1-20-2
    OVCP Log Should Contain    → CUE 1-20 3
    Text Should Be    plan-1-20-2    › Rock The Rink → Away Horn
    Text Should Be    plan-1-20-0    · Organ Loop
    Take Screenshot    planning-mix
    # and back: one before it is as any other
    Click    plan-1-20-0
    OVCP Log Should Contain    → CUE 1-20 1
    Text Should Be    plan-1-20-0    › Organ Loop
    Text Should Be    plan-1-20-2    · Rock The Rink → Away Horn
    # dragged to another pad, whole
    Drag    plan-1-20-2    plan-1-40
    OVCP Log Should Contain    → MOVE 1-20 PLAN 3 1 COUNT 2 TO 1-40
    Text Should Be    plan-1-40-0    › Rock The Rink → Away Horn
    # within its pad: before the song it is let go on
    Drag    plan-1-20-1    plan-1-20-0
    OVCP Log Should Contain    → MOVE 1-20 PLAN 2 1
    Text Should Be    plan-1-20-0    › Warmup Mix
    # taken off, both its songs
    # by Delete, once clicked
    Click    plan-1-40-0
    Press Key    Delete    item=plan-1-40-0
    OVCP Log Should Contain    → CLEAR 1-40 PLAN 1 COUNT 2
    Should Not Be Visible    plan-1-40-0
    # a song that has played stays where it is in the plan, and Delete takes it off as any other
    OVCP Send    PLAY 1-20
    OVCP Send    STOP 1-20 MIX 0
    Text Should Be    plan-1-20-0    · Warmup Mix
    Text Should Be    plan-1-20-1    › Organ Loop
    Take Screenshot    planning-songs
    Click    plan-1-20-0
    Press Key    Backspace    item=plan-1-20-0
    OVCP Log Should Contain    → CLEAR 1-20 PLAN 1
    Text Should Be    plan-1-20-0    › Organ Loop
    Should Not Be Visible    plan-1-20-1
    # while a song plays, too: the one clicked is next, where it is
    OVCP Send    LOADBG 1-20 goals/rock-the-rink
    OVCP Send    LOADBG 1-20 pause/warmup-mix
    OVCP Send    PLAY 1-20
    Text Should Be    plan-1-20-0    ▶ Organ Loop
    Click    plan-1-20-2
    OVCP Log Should Contain    → CUE 1-20 3
    Text Should Be    plan-1-20-1    · Rock The Rink
    Text Should Be    plan-1-20-2    › Warmup Mix
    OVCP Send    STOP 1-20 MIX 0

A Song In The Hand Stays There When Its Lane Gets One More
    [Tags]    DC-60
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    OVCP Send    LOADBG 1-40 pause/organ-loop
    Go To    planning
    Should Be Visible    plan-1-40-1
    Drag And Hold    plan-1-40-1    plan-1-40-0    0.4
    # #269: from another screen, in the middle of the drag
    OVCP Send    LOADBG 1-40 goals/away-horn
    Should Be Visible    plan-1-40-2
    Carry    plan-1-40-strip    0.02
    Let Go    plan-1-40-strip    0.02
    OVCP Log Should Contain    → MOVE 1-40 PLAN 2
    Text Should Be    plan-1-40-0    › Organ Loop
    Item Property Should Be    plan-1-40-ghost    visible    false
    # the same in the timeline
    Click    plan-view-timeline
    Click    tl-1-40-title
    Click    tl-whole
    Drag And Hold    tl-1-40-1-bar    tl-1-40-0-bar    0.4
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    Should Be Visible    tl-1-40-3
    Carry    tl-1-40-strip    0.02
    Let Go    tl-1-40-strip    0.02
    Text Should Be    tl-1-40-0    Rock The Rink
    Click    tl-whole
    Click    plan-view-covers
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 4

A Lane Stays Where It Is Scrolled To
    [Tags]    DC-60
    FOR    ${i}    IN RANGE    14
        OVCP Send    LOADBG 1-40 goals/rock-the-rink
        OVCP Send    LOADBG 1-40 pause/organ-loop
    END
    Go To    planning
    Item Property Should Be    plan-1-40-strip    contentX    0
    # held near the end of the lane, it scrolls, and what is in the hand is seen, faint, where it lands
    Drag And Hold    plan-1-40-0    plan-1-40-strip    0.98
    Item Property Should Be    plan-1-40-ghost    visible    true
    Sleep    1s
    Take Screenshot    planning-drag
    Let Go    plan-1-40-strip    0.98
    OVCP Log Should Contain    → MOVE 1-40 PLAN 1
    ${x}=    Get Property    plan-1-40-strip    contentX
    Should Be True    ${x} > 100
    # taking a song off, with one playing at the other end, leaves it there
    OVCP Send    CUE 1-40 1
    OVCP Send    PLAY 1-40
    Text Should Be    plan-1-40-0    ▶ Organ Loop
    OVCP Send    CLEAR 1-40 PLAN 4
    Should Not Be Visible    plan-1-40-27
    Item Property Should Be    plan-1-40-strip    contentX    ${x}
    OVCP Send    STOP 1-40 MIX 0
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 27

A Crossfade Lands Where It Was Shown
    [Documentation]    #311: the line stood in the gap between two songs, and the lane scrolled under the hand at the drop.
    [Tags]    DC-62
    OVCP Send    LOADBG 1-40 goals/rock-the-rink LENGTH 20000
    OVCP Send    LOADBG 1-40 pause/organ-loop LENGTH 20000
    Go To    planning
    Click    plan-view-timeline
    Should Be Visible    tl-1-40-song-2
    # near, so that three seconds before the crossfade are out of sight
    Click    tl-1-40-0-bar
    Click    tl-whole
    Pinch    tl-1-40-strip    7    0.5
    # two songs, each with a press of its own
    A Crossfade Is Dropped Where The Band Is
    # a clean cut
    Press Key    Delete    item=timeline
    Text Should Be    tl-1-40-song-2-join    Cut
    A Crossfade Is Dropped Where The Band Is

The Timeline Makes A Mix And Takes It Apart
    [Tags]    DC-62
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    OVCP Send    LOADBG 1-40 pause/organ-loop
    OVCP Send    LOADBG 1-40 goals/away-horn
    Go To    planning
    Click    plan-view-timeline
    # every lane shows its songs; low ones, their bars alone
    Should Be Visible    tl-1-40-song-3
    ${tall}=    Get Property    tl-1-40    height
    Click    tl-view
    FOR    ${i}    IN RANGE    3
        Click    tl-height-less
    END
    Should Not Be Visible    tl-1-40-song-3
    FOR    ${i}    IN RANGE    3
        Click    tl-height-more
    END
    Should Be Visible    tl-1-40-song-3
    ${other}=    Get Property    tl-1-50    height
    ${own}=    Get Property    tl-1-40    height
    Should Be Equal    ${other}    ${own}
    # a pinch makes a second wider, in every lane
    ${w}=    Get Property    tl-1-40-song-1    width
    Pinch    tl-1-40-strip    2    0.1
    ${x}=    Get Property    tl-1-40-song-1    width
    Should Be True    1.9 < ${x} / ${w} < 2.1
    Pinch    tl-1-40-strip    0.5    0.1
    # the whole lane, and back
    Click    tl-view
    Click    tl-1-40-0-bar
    ${w}=    Get Property    tl-1-40-song-1    width
    Click    tl-whole
    ${x}=    Get Property    tl-1-40-song-1    width
    Should Be True    ${x} < ${w}
    Click    tl-whole
    Item Property Should Be    tl-1-40-song-1    width    ${w}
    # the tools are icons, named under the mouse
    Click    tl-tool-mix
    Should Be Visible    tl-tool-mix-tip
    # a crossfade between two songs makes them one mix
    Drag And Hold    tl-tool-mix    tl-1-40-song-1    0.2
    Item Property Should Be    tl-1-40-line    visible    true
    Let Go    tl-1-40-song-1    0.2
    OVCP Log Should Contain    → LOADBG 1-40 pause/organ-loop AUTO MIX 2000 PLAN 2 REPLACE
    Text Should Be    tl-1-40-0    Rock The Rink → Organ Loop
    # it is a thing of its own, chosen: made longer by its ends, and by its edge
    Text Should Be    tl-1-40-song-2-join    Crossfade 2 s
    Click    tl-1-40-song-2-join-more
    Text Should Be    tl-1-40-song-2-join    Crossfade 2.1 s
    OVCP Log Should Contain    → LOADBG 1-40 pause/organ-loop AUTO MIX 2100 PLAN 2 REPLACE
    # the line stands three seconds before it, to be heard with Space
    Take Screenshot    planning-timeline
    Press Key    Space    item=timeline
    OVCP Log Should Contain    → PLAY 1-40 PREVIEW PLAN 1 SEEK
    Text Should Be    tl-play    Pause
    Press Key    Space    item=timeline
    Text Should Be    tl-play    Play
    # Delete makes it a clean cut, and again: each its own press
    Press Key    Delete    item=timeline
    Text Should Be    tl-1-40-song-2-join    Cut
    Text Should Be    tl-1-40-0    Rock The Rink → Organ Loop
    Press Key    Delete    item=timeline
    Text Should Be    tl-1-40-1    Organ Loop
    Click    tl-first
    Drag And Hold    tl-tool-mix    tl-1-40-song-1    0.2
    Let Go    tl-1-40-song-1    0.2
    Text Should Be    tl-1-40-0    Rock The Rink → Organ Loop
    # zoomed out, the whole mix is in sight
    Click    tl-zoom-less
    Click    tl-zoom-less
    Click    tl-zoom-less
    # an edge is dragged: the song ends earlier, and the fade-out is set by its handle
    Drag    tl-1-40-song-2-end    tl-1-40-song-2
    OVCP Log Should Contain    → LOADBG 1-40 pause/organ-loop SEEK 0 LENGTH
    Click    tl-1-40-song-2-fade
    # cut short with none set, the server fades a second
    Text Should Be    tl-1-40-song-2-fadeout    Fade-out 1 s
    Click    tl-1-40-song-2-fadeout-more
    Text Should Be    tl-1-40-song-2-fadeout    Fade-out 1.1 s
    # the transport: to the next song and back, and the whole mix from its start
    Click    tl-first
    Text Should Be    tl-time    0:00.0
    Click    tl-next
    Text Should Not Contain    tl-time    0:00.0
    Click    tl-stop
    Text Should Be    tl-time    0:00.0
    Click    tl-play
    Text Should Be    tl-play    Pause
    # another lane clicked is the one that plays: the first is quiet, and Space starts the other
    OVCP Send    LOADBG 1-30 goals/away-horn
    Should Be Visible    tl-1-30-song-1
    Click    tl-1-30-0-bar
    OVCP Log Should Contain    → STOP 1-40
    Text Should Be    tl-play    Play
    Press Key    Space    item=timeline
    OVCP Log Should Contain    → PLAY 1-30 PREVIEW PLAN 1
    Click    tl-stop
    # Delete takes the chosen song away
    Press Key    Delete    item=timeline
    OVCP Log Should Contain    → CLEAR 1-30 PLAN 1
    Should Not Be Visible    tl-1-30-song-1
    # one song is dragged out of the mix, to another lane
    Drag    tl-1-40-song-2    tl-1-30
    OVCP Log Should Contain    → MOVE 1-40 PLAN 2 1 TO 1-30
    Text Should Be    tl-1-30-0    Organ Loop
    Text Should Be    tl-1-40-0    Rock The Rink
    # the scissors: a click in a song makes two of it, that follow each other
    Click    tl-scissors
    Click    tl-1-40-song-1
    Text Should Be    tl-1-40-0    Rock The Rink → Rock The Rink
    OVCP Log Should Contain    AUTO PLAN 2
    Text Should Be    tl-1-40-song-2-join    Cut
    Take Screenshot    planning-cut
    # chosen, a cut leaves the line where it is (#355)
    Click    tl-arrow
    ${line}=    Get Property    tl-1-40-head    sec
    Click    tl-1-40-song-2-join
    Item Property Should Be    tl-1-40-head    sec    ${line}
    Click    tl-1-40-song-2-way
    Item Property Should Be    tl-1-40-head    sec    ${line}
    # near the line, the scissors cut on it: a click puts the line, a cut a few px beside it is on the line
    Click    tl-arrow
    Click    tl-1-40-song-2
    ${sec}=    Get Property    tl-1-40-head    sec
    ${w}=    Get Property    tl-1-40-song-2    width
    ${ms}=    Evaluate    round(${sec} * 1000)
    ${near}=    Evaluate    0.5 + 5 / ${w}
    Press Key    C    item=timeline
    Click    tl-1-40-song-2    at=${near}
    OVCP Log Should Contain    SEEK ${ms} LENGTH
    Text Should Be    tl-1-40-0    Rock The Rink → Rock The Rink → Rock The Rink
    Press Key    V    item=timeline
    # the songs to drag in are a drawer
    Click    plan-library
    Should Not Be Visible    plan-drawer
    Click    plan-library
    Should Be Visible    plan-drawer
    Click    plan-view-covers
    Should Be Visible    plan-1-40-1
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 4
    OVCP Send    CLEAR 1-30 PLAN 1
    Should Not Be Visible    plan-1-30-0

What Is Dragged To The Bin Is Taken Off The Lane
    [Tags]    DC-71
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    OVCP Send    LOADBG 1-40 pause/organ-loop
    OVCP Send    LOADBG 1-40 goals/away-horn
    Go To    planning
    Text Should Be    plan-1-40-2    · Away Horn
    Should Not Be Visible    plan-bin
    # it rises when something of a lane is in the hand, and opens under it
    Drag And Hold    plan-1-40-1    plan-1-40-strip
    Should Be Visible    plan-bin
    Item Property Should Be    plan-bin    over    false
    Sleep    0.4s
    Take Screenshot    bin-waits
    Carry    plan-bin
    Item Property Should Be    plan-bin    over    true
    Item Property Should Be    plan-1-40-ghost    visible    false
    Sleep    0.4s
    Take Screenshot    bin-open
    Let Go    plan-search
    Should Not Be Visible    plan-bin
    Sleep    0.3s
    # Esc keeps it, and the arena's music plays on
    OVCP Send    LOADBG 1-50 pause/warmup-mix
    OVCP Send    PLAY 1-50
    Text Should Be    plan-1-50-0    ▶ Warmup Mix
    Drag And Hold    plan-1-40-1    plan-1-40-strip
    Carry    plan-bin
    Item Property Should Be    plan-bin    over    true
    Press Key    Escape
    Should Not Be Visible    plan-bin
    Let Go    plan-1-40-strip
    Text Should Be    plan-1-40-1    · Organ Loop
    Sleep    0.3s
    Text Should Be    plan-1-50-0    ▶ Warmup Mix
    # what plays for the arena is not picked up
    Drag And Hold    plan-1-50-0    plan-1-40-strip
    Should Not Be Visible    plan-bin
    Let Go    plan-1-40-strip
    OVCP Send    STOP 1-50 MIX 0
    OVCP Send    CLEAR 1-50 PLAN 1
    # let go somewhere else than on a lane or the bin: kept
    Drag And Hold    plan-1-40-1    plan-1-40-strip
    Carry    plan-view-covers    -4
    Let Go    plan-view-covers    -4
    Text Should Be    plan-1-40-1    · Organ Loop
    # the covers beside it slide back (0.12 s): before that another one is under the mouse
    Sleep    0.3s
    # let go in it
    Drag And Hold    plan-1-40-1    plan-1-40-strip
    Carry    plan-bin
    Let Go    plan-bin
    OVCP Log Should Contain    → CLEAR 1-40 PLAN 2
    Text Should Be    plan-1-40-1    · Away Horn
    Should Not Be Visible    plan-bin
    # a song of the drawer is on no lane: no bin
    Type Into    plan-search    horn aw
    Drag And Hold    plan-song-0    plan-1-30
    Should Not Be Visible    plan-bin
    Let Go    plan-search
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 2

The Timeline Has The Bin Too
    [Tags]    DC-71
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    OVCP Send    LOADBG 1-40 pause/organ-loop AUTO MIX 9000
    OVCP Send    LOADBG 1-40 pause/warmup-mix AUTO
    OVCP Send    LOADBG 1-40 pause/organ-loop
    Go To    planning
    Click    plan-view-timeline
    Text Should Be    tl-1-40-song-2-join    Crossfade 9 s
    # the last song is there too: The whole lane fits what is there as it is pressed, and a song that comes later is out of sight
    Text Should Be    tl-1-40-1    Organ Loop
    Should Not Be Visible    tl-bin
    # a transition of the tools is on no lane yet
    Drag And Hold    tl-tool-mix    tl-1-40-song-1
    Should Not Be Visible    tl-bin
    Press Key    Escape
    Let Go    tl-tool-mix
    Text Should Be    tl-1-40-song-2-join    Crossfade 9 s
    # one song out of a mix
    Click    tl-1-40-0-bar    at=0.02
    Click    tl-whole
    Drag And Hold    tl-1-40-song-3    tl-1-40-strip
    Should Be Visible    tl-bin
    Carry    tl-bin
    Item Property Should Be    tl-bin    over    true
    Sleep    0.4s
    Take Screenshot    bin-timeline
    Let Go    tl-bin
    OVCP Log Should Contain    → CLEAR 1-40 PLAN 3
    Text Should Be    tl-1-40-0    Rock The Rink → Organ Loop
    # a transition: as with Delete, a clean cut first, then each song its own press; a drop elsewhere keeps it
    Drag And Hold    tl-1-40-song-2-join    tl-1-40-strip
    Should Be Visible    tl-bin
    Let Go    tl-1-40-strip
    Text Should Be    tl-1-40-song-2-join    Crossfade 9 s
    Drag And Hold    tl-1-40-song-2-join    tl-1-40-strip
    Carry    tl-bin
    Let Go    tl-bin
    Text Should Be    tl-1-40-song-2-join    Cut
    Text Should Be    tl-1-40-0    Rock The Rink → Organ Loop
    Drag And Hold    tl-1-40-song-2-join    tl-1-40-strip
    Carry    tl-bin
    Let Go    tl-bin
    Text Should Be    tl-1-40-0    Rock The Rink
    # a mix by its bar
    Drag And Hold    tl-1-40-0-bar    tl-1-40-strip
    Carry    tl-bin
    Let Go    tl-bin
    Text Should Be    tl-1-40-0    Organ Loop
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 2
    Should Not Be Visible    tl-1-40-0

The Lane That Plays Is Marked
    [Tags]    DC-72
    OVCP Send    LOADBG 1-50 pause/organ-loop
    OVCP Send    LOADBG 1-50 pause/warmup-mix
    OVCP Send    LOADBG 1-60 goals/rock-the-rink
    Go To    planning
    Should Not Be Visible    plan-1-50-playing
    # heard by us alone is not playing for the arena
    OVCP Send    PLAY 1-50 PREVIEW
    Should Not Be Visible    plan-1-50-playing
    OVCP Send    STOP 1-50 MIX 0
    OVCP Send    PLAY 1-50
    Should Be Visible    plan-1-50-playing
    Text Should Contain    plan-1-50-playing    PLAYING ·
    Should Not Be Visible    plan-1-60-playing
    Take Screenshot    lane-plays
    OVCP Send    PAUSE 1-50
    Text Should Contain    plan-1-50-playing    PAUSED ·
    OVCP Send    RESUME 1-50
    Text Should Contain    plan-1-50-playing    PLAYING ·
    # the timeline, low lanes too
    Click    plan-view-timeline
    Text Should Contain    tl-1-50-playing    PLAYING ·
    Take Screenshot    lane-plays-timeline
    Click    tl-view
    FOR    ${i}    IN RANGE    6
        Click    tl-height-less
    END
    Should Be Visible    tl-1-50-playing
    FOR    ${i}    IN RANGE    3
        Click    tl-height-more
    END
    Click    tl-view
    # a lane over it takes the sound: that one is marked
    OVCP Send    PLAY 1-60
    Should Be Visible    tl-1-60-playing
    Should Not Be Visible    tl-1-50-playing
    OVCP Send    STOP 1-60 MIX 0
    OVCP Send    STOP 1-50 MIX 0
    Should Not Be Visible    tl-1-50-playing
    OVCP Send    CLEAR 1-50 PLAN 1 COUNT 2
    OVCP Send    CLEAR 1-60 PLAN 1

Each Lane Says How Long It Is And What Is Left
    [Tags]    DC-74
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    OVCP Send    LOADBG 1-40 pause/organ-loop
    Go To    planning
    Text Should Be    plan-1-40-note    2 songs · 2:35
    # a crossfade counts once
    OVCP Send    LOADBG 1-40 goals/away-horn AUTO MIX 3000
    Text Should Be    plan-1-40-note    2 mixes · 2:40
    # what is left goes down while it plays
    OVCP Send    PLAY 1-40
    Text Should Contain    plan-1-40-playing    PLAYING · 2:3    timeout=6s
    Text Should Be    plan-1-40-note    2 mixes · 2:40
    Take Screenshot    lane-times
    Click    plan-view-timeline
    Text Should Contain    tl-1-40-playing    PLAYING · 2:3
    Text Should Be    tl-1-40-note    2 mixes · 2:40
    Take Screenshot    lane-times-timeline
    # stopped, nothing is told of what is left (#266)
    OVCP Send    STOP 1-40 MIX 0
    Text Should Not Contain    tl-1-40-note    left
    # a lane that loops has no end
    OVCP Send    LANE SET 1-40 LOOP ON
    Text Should Contain    tl-1-40-note    2:40 · loops
    OVCP Send    LANE SET 1-40 LOOP OFF
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 3
    Text Should Be    tl-1-40-note    Empty

A Lane Is Chosen And Heard In The Covers
    [Tags]    DC-75
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    OVCP Send    LOADBG 1-40 pause/organ-loop
    OVCP Send    CLEAR 1-60
    OVCP Send    CLEAR 1-60 PLAN 1 COUNT 9
    OVCP Send    LOADBG 1-60 goals/away-horn
    OVCP Send    LOADBG 1-60 goals/away-horn
    Go To    planning
    Should Be Visible    plan-1-60-1
    # chosen by its name, by an empty part of it, and by a song
    Click    plan-1-40-head
    Item Property Should Be    plan-1-40    chosen    true
    Drag    plan-1-60-strip    plan-1-60-strip
    Item Property Should Be    plan-1-60    chosen    true
    Item Property Should Be    plan-1-40    chosen    false
    Click    plan-1-40-0
    Item Property Should Be    plan-1-40    chosen    true
    # played from its start, to the next song, and paused there
    Text Should Be    plan-play    Play
    Text Should Be    plan-time    0:00.0
    Click    plan-play
    OVCP Log Should Contain    → PLAY 1-40 PREVIEW PLAN 1
    Text Should Be    plan-play    Pause
    Item Property Should Be    plan-1-40-0-heard    visible    true
    Take Screenshot    covers-transport
    Click    plan-next
    OVCP Log Should Contain    → PLAY 1-40 PREVIEW PLAN 2
    Item Property Should Be    plan-1-40-1-heard    visible    true
    Item Property Should Be    plan-1-40-0-heard    visible    false
    Text Should Contain    plan-time    0:01.
    Press Key    Space    item=view-planning
    Text Should Be    plan-play    Play
    Text Should Not Contain    plan-time    0:00.0
    # the timeline has the same lane chosen, and its line where the covers were
    Click    plan-view-timeline
    Item Property Should Be    tl-1-40    chosen    true
    Text Should Not Contain    tl-time    0:00.0
    Click    plan-view-covers
    Click    plan-stop
    Text Should Be    plan-time    0:00.0
    # another lane chosen ends what was heard, and Space plays that one
    Click    plan-play
    Text Should Be    plan-play    Pause
    Click    plan-1-60-head
    OVCP Log Should Contain    → STOP 1-40
    Text Should Be    plan-play    Play
    Press Key    Space    item=view-planning
    OVCP Log Should Contain    → PLAY 1-60 PREVIEW PLAN 1
    Text Should Be    plan-play    Pause
    Click    plan-stop
    Text Should Be    plan-play    Play
    # one that plays for the arena is not wound: its buttons are out, and Play is its shortcut's press
    OVCP Send    PLAY 1-60
    Text Should Be    plan-play    Pause
    Item Property Should Be    plan-next    enabled    false
    Click    plan-play
    Text Should Be    plan-play    Play
    # while it plays for the arena Space is its press, whatever lane is chosen: never another song over it
    OVCP Send    STOP 1-60 MIX 0
    OVCP Send    LOADBG 1-60 goals/away-horn
    OVCP Send    PLAY 1-60
    Should Be Visible    plan-1-60-playing
    Click    plan-1-40-head
    Text Should Be    plan-play    Play
    Press Key    Space    item=view-planning
    Should Not Be Visible    plan-1-60-playing
    Text Should Be    plan-play    Play
    OVCP Send    STOP 1-60 MIX 0
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 2

The Lane That Starts Is Chosen In The Set List
    [Tags]    DC-75
    # #265: break music from In-game, while Home goal was the lane chosen; Space is for what is heard
    OVCP Send    LOADBG 1-60 goals/away-horn
    OVCP Send    LOADBG 1-40 pause/organ-loop
    Go To    planning
    Click    plan-view-timeline
    Click    tl-1-60-title
    Item Property Should Be    tl-1-60    chosen    true
    Go To    in-game
    Click    ovcp-pad-1-40
    OVCP Log Should Contain    → PLAY 1-40
    Go To    planning
    Item Property Should Be    tl-1-40    chosen    true
    Press Key    Space    item=timeline
    Text Should Be    tl-play    Play
    Item Property Should Be    tl-1-60    chosen    false
    # one clicked while it plays stays chosen, also after another page
    OVCP Send    STOP 1-40 MIX 0
    OVCP Send    CLEAR 1-40
    OVCP Send    LOADBG 1-40 pause/organ-loop
    OVCP Send    PLAY 1-40
    Text Should Be    tl-play    Pause
    Item Property Should Be    tl-1-40    chosen    true
    Click    tl-1-60-title
    Go To    sessions
    Go To    planning
    Item Property Should Be    tl-1-60    chosen    true
    # until another one starts
    OVCP Send    STOP 1-40 MIX 0
    Should Not Be Visible    tl-1-40-playing
    Item Property Should Be    tl-1-60    chosen    true
    OVCP Send    LOADBG 1-40 pause/organ-loop
    OVCP Send    PLAY 1-40
    Item Property Should Be    tl-1-40    chosen    true
    OVCP Send    STOP 1-40 MIX 0
    # those that played too
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 3
    Text Should Be    tl-1-40-note    Empty
    OVCP Send    CLEAR 1-60

A Song Is Found And Dragged To A Pad
    [Tags]    DC-60
    Go To    planning
    Type Into    plan-search    horn aw
    Text Should Be    plan-song-0    Away Horn
    Drag    plan-song-0    plan-1-30
    OVCP Log Should Contain    → LOADBG 1-30 goals/away-horn PLAN 1
    Text Should Be    plan-1-30-0    › Away Horn
    OVCP Send    CLEAR 1-30 1

Lanes Are In Groups, And One Is Dragged To Another
    [Tags]    DC-117
    Go To    planning
    Text Should Be    plan-rule    Lanes in the same bus take turns. Buses play together.
    Text Should Be    plan-group-1    Music
    Text Should Be    plan-group-2    Effects
    # a sound effect: a lane of the second group that loops
    Click    plan-add-2
    Text Should Be    lane-title    New lane
    Click    lane-save
    OVCP Log Should Contain    → LANE ADD 2-20 "New sound" LOOP ON
    Should Be Visible    plan-2-20
    Press Key    Escape
    # with its song from the effects to the music, over Power play
    OVCP Send    LOADBG 2-20 sfx/make-some-noise
    Drag And Hold    plan-2-20-head    plan-1-30-head
    Should Be Visible    plan-pad-ghost
    Sleep    0.4s
    Take Screenshot    groups-drag
    Let Go    plan-2-20-head
    OVCP Log Should Contain    → LANE MOVE 2-20 1-35
    Should Be Visible    plan-1-35
    Should Not Be Visible    plan-2-20
    Text Should Be    plan-1-35-0    › Make Some Noise
    Take Screenshot    groups-setlist
    # and back in the timeline
    Click    plan-view-timeline
    Text Should Be    tl-group-2    Effects
    Drag    tl-1-35-title    tl-2-10-title    down=0.85
    OVCP Log Should Contain    → LANE MOVE 1-35 2-5
    Should Not Be Visible    tl-1-35
    Take Screenshot    groups-timeline
    Click    plan-view-covers
    OVCP Send    LANE REMOVE 2-5
    Should Not Be Visible    plan-2-5
    # held at the upper edge the list scrolls back up; Esc leaves the lane where it was
    Go To    planning
    Drag And Hold    plan-1-30-head    plan-play
    Should Be Visible    plan-add-1
    Press Key    Escape
    Let Go    plan-play

A Bus Is Taken Off The Page And Added Again
    [Documentation]    #314: the server's default.toml has them; the game type says which are shown.
    [Tags]    DC-124
    Go To    planning
    Click    plan-bus-add
    Should Be Visible    plan-bus-none
    Press Key    Escape
    Click    plan-bus-remove-2
    Text Should Be    toast    Effects has a lane: move or remove it first
    Should Be Visible    plan-group-2
    # its lane goes to the music, and then the bus is empty
    OVCP Send    LANE MOVE 2-10 1-80
    Should Not Be Visible    plan-2-10
    Click    plan-bus-remove-2
    Should Not Be Visible    plan-group-2
    Click    plan-bus-add
    Text Should Be    plan-bus-add-2    Effects
    Wait Until Keyword Succeeds    8s    0.3s    Should Not Be Visible    toast
    Take Screenshot    buses-add
    Press Key    Escape
    Click    plan-view-timeline
    Should Not Be Visible    tl-group-2
    Should Be Visible    tl-bus-add
    Click    plan-view-covers
    Click    plan-bus-add
    Click    plan-bus-add-2
    Text Should Be    plan-group-2    Effects
    OVCP Send    LANE MOVE 1-80 2-10
    Should Be Visible    plan-2-10

A Lane Comes First In Another Group When Dropped On Its First Lane
    [Documentation]    #310: only the heading itself was the first place there.
    [Tags]    DC-117
    Go To    planning
    OVCP Send    LANE ADD 1-5 "Extra"
    Should Be Visible    plan-1-5
    # the upper half of the first lane: before it
    Drag    plan-1-5-head    plan-2-10-head    down=0.3
    OVCP Log Should Contain    → LANE MOVE 1-5 2-20
    Should Be Visible    plan-2-20
    # and from there up to the last lane of the music
    Drag    plan-2-20-head    plan-1-10-head    down=0.85
    OVCP Log Should Contain    → LANE MOVE 2-20 1-5
    Should Be Visible    plan-1-5
    # the lower half: after it
    Drag    plan-1-5-head    plan-2-10-head    down=0.8
    OVCP Log Should Contain    → LANE MOVE 1-5 2-5
    Should Be Visible    plan-2-5
    Drag    plan-2-5-head    plan-1-10-head    down=0.85
    Should Be Visible    plan-1-5

Adding A Lane Never Renames Another
    [Documentation]    #309: what was typed after "+ Add sound effect" renamed the shortcut chosen before.
    [Tags]    DC-123
    Go To    planning
    Click    plan-1-60-head
    Click    plan-add-2
    Type Into    lane-name    Horn
    Press Key    Return    item=lane-name
    OVCP Log Should Contain    → LANE ADD 2-20 Horn LOOP ON
    Item Property Should Be    plan-2-20    title    Horn
    Item Property Should Be    plan-1-60    title    Home goal
    OVCP Log Should Not Contain    → LANE SET 1-60 NAME
    OVCP Send    LANE REMOVE 2-20

The Lane Dialog Changes Nothing Until It Is Saved
    [Tags]    DC-123
    Go To    planning
    # Esc: no lane is added, and the music is left alone
    OVCP Send    LANE ADD 1-65 "Extra"
    OVCP Send    LOADBG 1-65 goals/rock-the-rink
    OVCP Send    PLAY 1-65
    Should Be Visible    plan-1-65-playing
    Click    plan-add-1
    Type Into    lane-name    Never
    Click    lane-icon-drum
    Take Screenshot    lane-new
    Press Key    Escape    item=lane-name
    Should Not Be Visible    lane-dialog
    OVCP Log Should Not Contain    Never
    # and so does Esc in a lane's menu
    Right Click    plan-1-40-head
    Should Be Visible    lane-menu-edit
    Press Key    Escape
    Should Not Be Visible    lane-menu-edit
    Keyword Should Keep Succeeding    1.5s    Should Be Visible    plan-1-65-playing
    OVCP Send    STOP 1-65 MIX 0
    # from the menu of a lane, in the covers and in the timeline
    Right Click    plan-1-40-head
    Take Screenshot    lane-menu
    Click    lane-menu-edit
    Text Should Be    lane-name    Penalty
    Click    lane-resume
    Click    lane-cancel
    OVCP Log Should Not Contain    → LANE SET 1-40
    Click    plan-view-timeline
    Right Click    tl-1-40-title
    Click    lane-menu-edit
    Click    lane-icon-drum
    Click    lane-resume
    Click    lane-save
    OVCP Log Should Contain    → LANE SET 1-40 ICON drum RESUME ON
    # and named where it stands
    Right Click    tl-1-40-title
    Click    lane-menu-rename
    Should Be Visible    tl-1-40-name
    Press Key    Escape    item=tl-1-40-name
    Click    plan-view-covers
    Right Click    plan-1-40-head
    Click    lane-menu-rename
    Should Be Visible    plan-1-40-name
    Press Key    Escape    item=plan-1-40-name
    # one that plays is not removed
    OVCP Send    LOADBG 1-65 goals/rock-the-rink
    OVCP Send    PLAY 1-65
    Should Be Visible    plan-1-65-playing
    Right Click    plan-1-65-head
    Should Be Disabled    lane-menu-remove
    Press Key    Escape
    Should Not Be Visible    lane-menu-remove
    Item Property Should Be    view-planning    activeFocus    true
    OVCP Send    STOP 1-65 MIX 0
    OVCP Send    LANE REMOVE 1-65
    OVCP Send    LANE SET 1-40 RESUME OFF ICON NONE
    # the next lane that is added gets its number from those that are there
    Should Not Be Visible    plan-1-65

The Pads Are The Tracks Of Planning
    [Tags]    DC-61
    Go To    planning
    # added in a dialog, and named there
    Click    plan-add-1
    Type Into    lane-name    Timeout
    Press Key    Return    item=lane-name
    OVCP Log Should Contain    → LANE ADD 1-70 Timeout
    Should Not Be Visible    lane-dialog
    Item Property Should Be    plan-1-70    title    Timeout
    # dragged by its name to another place: the order on the screen, not the server's
    ${before}=    Get Property    plan-1-70    y
    Drag    plan-1-70-head    plan-1-50-head
    ${after}=    Get Property    plan-1-70    y
    Should Be True    ${after} < ${before}
    Take Screenshot    planning-pads
    # Esc lets go of it where it was
    Drag And Hold    plan-1-70-head    plan-1-60-head
    Should Be Visible    plan-pad-ghost
    Press Key    Escape
    Should Not Be Visible    plan-pad-ghost
    Let Go    plan-1-60-head
    # the lane that made room slides back
    Sleep    0.3s
    ${kept}=    Get Property    plan-1-70    y
    Should Be Equal    ${kept}    ${after}
    # the same in the timeline (#165)
    Click    plan-view-timeline
    ${before}=    Get Property    tl-1-70    y
    Should Be True    ${before} > 0
    ${first}=    Get Property    tl-1-60    y
    Drag And Hold    tl-1-70-title    tl-1-60-title
    Should Be Visible    tl-lane-ghost
    Take Screenshot    timeline-lane-drag
    Press Key    Escape
    Should Not Be Visible    tl-lane-ghost
    Let Go    tl-1-60-title
    # the lane that made room slides back
    Sleep    0.3s
    ${kept}=    Get Property    tl-1-70    y
    Should Be Equal    ${kept}    ${before}
    Drag    tl-1-70-title    tl-1-60-title
    ${after}=    Get Property    tl-1-70    y
    # the first of its group, under the heading
    Should Be Equal    ${after}    ${first}
    Sleep    0.3s
    Drag    tl-1-70-title    tl-1-60-title
    ${after}=    Get Property    tl-1-70    y
    Should Be Equal    ${after}    ${before}
    Click    tl-1-70-title
    Item Property Should Be    tl-1-70    chosen    true
    Click    plan-view-covers
    # after its last song it stops, or starts over
    Item Property Should Be    plan-1-70-loop    on    false
    Click    plan-1-70-loop
    OVCP Log Should Contain    → LANE SET 1-70 LOOP ON
    Item Property Should Be    plan-1-70-loop    on    true
    # and its songs in a random order: apart from that
    Click    plan-1-70-shuffle
    OVCP Log Should Contain    → LANE SET 1-70 SHUFFLE ON
    Item Property Should Be    plan-1-70-shuffle    on    true
    Item Property Should Be    plan-1-70-loop    on    true
    # and what a stop does: the song waits where it is, and the next press goes on
    Click    plan-1-70-hold
    OVCP Log Should Contain    → LANE SET 1-70 HOLD ON
    Item Property Should Be    plan-1-70-hold    on    true
    OVCP Send    PLAY 1-70 goals/rock-the-rink
    OVCP Send    STOP 1-70
    Text Should Be    plan-1-70-0    ▶ Rock The Rink
    # one that plays for the arena is not lifted, so the bin does not come (#170, #316)
    OVCP Send    PLAY 1-70
    Click    plan-1-70-head
    Should Be Visible    plan-1-70-playing
    Drag And Hold    plan-1-70-head    plan-1-50-head
    Text Should Contain    toast    Timeout plays: stop it before you move it
    Should Not Be Visible    plan-pad-ghost
    Item Property Should Be    plan-bin    pop    0
    Let Go    plan-1-50-head
    Should Not Be Visible    lane-remove-title
    OVCP Send    STOP 1-70
    Text Should Contain    plan-1-70-playing    PAUSED
    Sleep    0.3s
    # dragged to the bin, which pops up, and asked about: Keep and Esc keep it
    Drag And Hold    plan-1-70-head    plan-1-50-head
    Should Be Visible    plan-bin
    Item Property Should Be    plan-bin    pop    1
    Take Screenshot    bin-lane
    Carry    plan-bin
    Item Property Should Be    plan-bin    over    true
    Text Should Be    plan-bin-says    Remove the lane
    Sleep    0.2s
    Take Screenshot    bin-lane-over
    Let Go    plan-bin
    Text Should Be    lane-remove-title    Remove the lane Timeout?
    Text Should Be    lane-remove-note    Its song goes with it, but stays in Media.
    Take Screenshot    bin-lane-asks
    Click    lane-remove-no
    Should Not Be Visible    lane-remove-title
    Should Be Visible    plan-1-70
    Sleep    0.3s
    Drag And Hold    plan-1-70-head    plan-1-50-head
    Carry    plan-bin
    Let Go    plan-bin
    Should Be Visible    lane-remove-title
    Press Key    Escape
    Should Not Be Visible    lane-remove-title
    OVCP Log Should Not Contain    → LANE REMOVE 1-70
    # the same from the timeline, and yes: with the song it holds
    Click    plan-view-timeline
    Should Be Visible    tl-1-70
    Drag And Hold    tl-1-70-title    tl-1-60-title
    Carry    tl-bin
    Text Should Be    tl-bin-says    Remove the lane
    Let Go    tl-bin
    Text Should Be    lane-remove-title    Remove the lane Timeout?
    Click    lane-remove-yes
    OVCP Log Should Contain    → LANE REMOVE 1-70
    Should Not Be Visible    tl-1-70
    Click    plan-view-covers
    Should Not Be Visible    plan-1-70

A Lane Is Dragged By Its Empty Part Too
    [Tags]    DC-61    DC-76
    # the owner's choice (#165): the name or an empty part moves the lane, a song moves the song
    Go To    planning
    OVCP Send    CLEAR 1-40 PLAN 1
    OVCP Send    LOADBG 1-40 pause/warmup-mix
    Should Be Visible    plan-1-40-0
    # in the timeline an empty lane: a song may fill the other
    FOR    ${view}    ${tab}    ${lane}    ${next}    IN
    ...    plan    covers    1-40    1-50
    ...    tl    timeline    1-50    1-60
        Click    plan-view-${tab}
        Should Be Visible    ${view}-${lane}
        ${before}=    Get Property    ${view}-${lane}    y
        ${other}=    Get Property    ${view}-${next}    y
        Drag And Hold    ${view}-${lane}-strip    ${view}-${next}-strip    at=0.97    begin=0.97
        Item Property Should Be    ${view}-${lane}    carried    true
        Sleep    0.2s
        Take Screenshot    lane-by-empty-${view}
        # Esc puts it back
        Press Key    Escape
        Item Property Should Be    ${view}-${lane}    carried    false
        Let Go    ${view}-${next}-strip    at=0.97
        Sleep    0.3s
        ${kept}=    Get Property    ${view}-${lane}    y
        Should Be Equal    ${kept}    ${before}
        Drag And Hold    ${view}-${lane}-strip    ${view}-${next}-strip    at=0.97    begin=0.97
        # where it is held: the other makes room
        Let Go    ${view}-${lane}-strip    at=0.97
        ${after}=    Get Property    ${view}-${lane}    y
        Should Be Equal    ${after}    ${other}
        Sleep    0.3s
        # a click there only chooses
        Click    ${view}-${next}-empty
        Click    ${view}-${lane}-empty
        Item Property Should Be    ${view}-${lane}    chosen    true
        ${kept}=    Get Property    ${view}-${lane}    y
        Should Be Equal    ${kept}    ${after}
        # back to where it was, for the next view
        Drag And Hold    ${view}-${lane}-strip    ${view}-${next}-strip    at=0.97    begin=0.97
        # where it is held: the other makes room
        Let Go    ${view}-${lane}-strip    at=0.97
        ${kept}=    Get Property    ${view}-${lane}    y
        Should Be Equal    ${kept}    ${before}
        Sleep    0.3s
    END
    Click    plan-view-covers
    # and in the bin, as by its name
    Drag And Hold    plan-1-40-strip    plan-1-50-strip    at=0.97    begin=0.97
    Carry    plan-bin
    Text Should Be    plan-bin-says    Remove the lane
    Let Go    plan-bin
    Click    lane-remove-no
    Sleep    0.3s
    # the lanes of Media: a drag moves one, a click still gives the ring
    Go To    tracks
    Should Be Visible    media-lane-1-40
    ${before}=    Get Property    media-lane-1-40    y
    ${other}=    Get Property    media-lane-1-50    y
    Drag And Hold    media-lane-1-40    media-lane-1-50
    Should Be Visible    media-lane-ghost
    Sleep    0.2s
    Take Screenshot    media-lane-drag
    Press Key    Escape
    Should Not Be Visible    media-lane-ghost
    Let Go    media-lane-1-50
    Sleep    0.3s
    Drag    media-lane-1-40    media-lane-1-50
    ${after}=    Get Property    media-lane-1-40    y
    Should Be Equal    ${after}    ${other}
    Sleep    0.3s
    Drag    media-lane-1-40    media-lane-1-50
    ${after}=    Get Property    media-lane-1-40    y
    Should Be Equal    ${after}    ${before}
    Click    media-lane-1-50
    Should Be Visible    media-lane-1-50-ring
    Go To    planning
    OVCP Send    CLEAR 1-40

A Click In The Song That Plays Goes On From There
    [Tags]    DC-105
    # #239: short in the first lane, so that the scale is large and the long song runs out of sight
    OVCP Send    CLEAR 1-60
    OVCP Send    CLEAR 1-60 PLAN 1 COUNT 9
    OVCP Send    CLEAR 1-40 PLAN 1
    OVCP Send    LOADBG 1-60 goals/away-horn LENGTH 3000
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    OVCP Send    PLAY 1-40
    OVCP Send    CALL 1-40 SEEK 30000
    Go To    in-game
    # where it plays is known before the timeline is opened (#436)
    Text Should Contain    ovcp-np-time    0:3
    Go To    planning
    Click    plan-view-timeline
    Sleep    0.5s
    Wait Until Keyword Succeeds    5s    0.1s    The Strip Is Scrolled Past    200
    ${x}=    Get Property    tl-1-40-strip    contentX
    Take Screenshot    timeline-playhead
    Click    tl-1-40-song-1    at=0.4
    OVCP Log Should Contain    → CALL 1-40 SEEK
    Should Be Visible    tl-1-40-playing
    # a song that does not play is only chosen
    Click    tl-1-60-song-1
    OVCP Log Should Not Contain    → CALL 1-60
    Click    plan-view-covers
    OVCP Send    STOP 1-40 MIX 0
    OVCP Send    CLEAR 1-40 PLAN 1
    OVCP Send    CLEAR 1-60 PLAN 1

The Timeline Finds What Plays Though It Hears Of It Late
    [Documentation]    #436: opened first, and told a moment later that a song plays: it stood at the beginning.
    [Tags]    DC-105
    OVCP Send    CLEAR 1-60
    OVCP Send    CLEAR 1-60 PLAN 1 COUNT 9
    OVCP Send    LOADBG 1-60 goals/away-horn LENGTH 3000
    OVCP Send    CLEAR 1-40
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 9
    OVCP Send    LOADBG 1-40 goals/rock-the-rink
    Go To    planning
    Click    plan-view-timeline
    OVCP Send    PLAY 1-40
    OVCP Send    CALL 1-40 SEEK 30000
    Wait Until Keyword Succeeds    5s    0.1s    The Strip Is Scrolled Past    200
    Click    plan-view-covers
    OVCP Send    STOP 1-40 MIX 0
    OVCP Send    CLEAR 1-60 PLAN 1

Shuffle Keeps The Order Of The Plan
    [Tags]    DC-61
    OVCP Send    CLEAR 1-20
    OVCP Send    CLEAR 1-20 PLAN 1 COUNT 9
    OVCP Send    LOADBG 1-20 goals/rock-the-rink
    OVCP Send    LOADBG 1-20 pause/organ-loop
    OVCP Send    LOADBG 1-20 pause/warmup-mix
    OVCP Send    LOADBG 1-20 goals/rock-the-rink
    OVCP Send    LOADBG 1-20 pause/organ-loop
    Go To    planning
    Should Be Visible    plan-1-20-4
    Text Should Be    plan-1-20-4    · Organ Loop
    Item Property Should Be    plan-1-20-0    name    Rock The Rink
    ${a}=    Get Property    plan-1-20-0    name
    ${b}=    Get Property    plan-1-20-1    name
    ${c}=    Get Property    plan-1-20-2    name
    Click    plan-1-20-shuffle
    Item Property Should Be    plan-1-20-shuffle    on    true
    FOR    ${i}    IN RANGE    3
        OVCP Send    PLAY 1-20
        OVCP Send    STOP 1-20 MIX 0
        Item Property Should Be    plan-1-20-0    name    ${a}
        Item Property Should Be    plan-1-20-1    name    ${b}
        Item Property Should Be    plan-1-20-2    name    ${c}
    END
    Click    plan-1-20-shuffle

Media Gives A Song Its Own In And Out, Which Go With It To Every Lane
    [Tags]    DC-64    DC-55    DC-76
    Go To    tracks
    Text Should Be    ovcp-nav-tracks    Media
    Text Should Be    ovcp-nav-planning    Set list
    Type Into    media-search    ROCK the
    Text Should Be    media-song-0    Rock The Rink
    Should Not Be Visible    media-song-1
    Click    media-song-0
    Text Should Be    edit-title    Rock The Rink
    Text Should Be    start-value    In 0:00.0
    Text Should Be    end-value    To the end
    # the edges: a click and the arrow keys, a tenth of a second at a time
    Click    start-grip
    Press Key    Right    item=start-grip
    OVCP Log Should Contain    → POINTS goals/rock-the-rink IN 100
    Text Should Be    start-value    In 0:00.1
    Press Key    Left    item=start-grip
    OVCP Log Should Contain    → POINTS goals/rock-the-rink IN NONE
    Text Should Be    start-value    In 0:00.0
    Click    end-grip
    Press Key    Left    item=end-grip
    OVCP Log Should Contain    → POINTS goals/rock-the-rink OUT 94900
    Text Should Be    end-value    Out 1:34.9
    # the keys at the line; with Alt there is none
    Press Key    O    alt    item=view-tracks
    OVCP Log Should Contain    → POINTS goals/rock-the-rink OUT NONE
    Text Should Be    end-value    To the end
    # heard on the first lane that plays nothing for the arena, from the line; a click in the waveform puts it there
    Click    media-play
    OVCP Log Should Contain    → PLAY 1-60 goals/rock-the-rink SEEK 0 PREVIEW
    Text Should Be    media-play    Pause
    Should Be Visible    playhead
    Click    track-line    down=.8
    OVCP Log Should Contain    → CALL 1-60 SEEK 47
    Text Should Contain    media-time    0:4
    # O where it plays now: it plays on
    Press Key    O    item=view-tracks
    OVCP Log Should Contain    → POINTS goals/rock-the-rink OUT 4
    Text Should Contain    end-value    Out 0:4
    Text Should Contain    media-song-0-points    0:00.0 – 0:4
    Text Should Be    media-play    Pause
    # Space pauses it, and the lane is as it was; Stop goes back to the in point
    Press Key    Space    item=view-tracks
    OVCP Log Should Contain    → STOP 1-60
    Text Should Be    media-play    Play
    Text Should Contain    media-time    0:4
    Click    media-stop
    Text Should Be    media-time    0:00.0
    # added to a lane, the song has its part: in every lane. The lane with the ring gets it by E
    Should Not Be Visible    media-lane-1-40-ring
    Click    media-lane-1-40
    Should Be Visible    media-lane-1-40-ring
    Take Screenshot    media
    Press Key    E    item=view-tracks
    OVCP Log Should Contain    → LOADBG 1-40 goals/rock-the-rink
    Text Should Contain    toast    Added Rock The Rink to Penalty
    # or by a right click on the song
    Right Click    media-song-0
    Should Be Visible    media-menu-1-50-icon
    Take Screenshot    media-menu
    Click    media-menu-1-50
    OVCP Log Should Contain    → LOADBG 1-50 goals/rock-the-rink
    Should Not Be Visible    media-menu-1-50
    Go To    planning
    Click    plan-view-timeline
    Text Should Contain    tl-1-40-song-1    0:00.0–0:4
    Text Should Contain    tl-1-50-song-1    0:00.0–0:4
    Click    plan-view-covers
    OVCP Send    CLEAR 1-40 PLAN 1
    OVCP Send    CLEAR 1-50 PLAN 1
    OVCP Send    POINTS goals/rock-the-rink OUT NONE

The Chosen Part Is Dragged Onto A Lane
    [Tags]    DC-76    DC-79
    Go To    tracks
    Type Into    media-search    rock the
    Click    media-song-0
    Text Should Be    end-value    To the end
    # no in or out: the whole song is chosen, and a drag anywhere takes it, and sets nothing
    Drag And Hold    track-line    media-lane-1-40
    Should Be Visible    media-held
    Press Key    Escape
    Should Not Be Visible    media-held
    Let Go    media-lane-1-40
    Text Should Be    start-value    In 0:00.0
    Text Should Be    end-value    To the end
    Type Into    media-in    23.5
    Press Key    Return    item=media-in
    Type Into    media-out    47.5
    Press Key    Return    item=media-out
    OVCP Log Should Contain    → POINTS goals/rock-the-rink OUT 47500
    # a drag from outside the part moves the line, and chooses nothing; the part is there once the server has said so
    Text Should Be    start-value    In 0:23.5
    Text Should Be    end-value    Out 0:47.5
    Drag Along    track-line    .9    .7
    Text Should Contain    media-time    1:0
    Text Should Be    start-value    In 0:23.5
    Text Should Be    end-value    Out 0:47.5
    # the part is dragged onto a lane, which says where it goes; Esc lets go of it, and stops nothing
    Drag And Hold    media-part    media-lane-1-40
    Should Be Visible    media-held
    Text Should Contain    media-held    Rock The Rink · 0:23.
    Text Should Be    media-lane-1-40-note    + at the end
    Take Screenshot    media-drag
    Press Key    Escape
    Should Not Be Visible    media-held
    Let Go    media-lane-1-40
    Text Should Be    media-lane-1-40-note    Empty
    # the column closed: it is remembered, and comes back while something is dragged
    Click    media-lanes
    Should Not Be Visible    media-column
    Go To    planning
    Go To    tracks
    Should Not Be Visible    media-column
    Drag And Hold    media-part    media-search
    Should Be Visible    media-column
    Carry    media-lane-1-40
    Take Screenshot    media-drag-closed
    Let Go    media-lane-1-40
    OVCP Log Should Contain    → LOADBG 1-40 goals/rock-the-rink
    Text Should Contain    toast    Added Rock The Rink to Penalty
    Should Not Be Visible    media-column
    Click    media-lanes
    Should Be Visible    media-column
    Text Should Contain    media-lane-1-40-note    1 song · 0:24
    # the lane shows its next song
    Item Property Should Be    media-lane-1-40-cover    song    goals/rock-the-rink
    OVCP Send    CLEAR 1-40 PLAN 1
    Should Not Be Visible    media-lane-1-40-cover
    OVCP Send    POINTS goals/rock-the-rink IN NONE OUT NONE

The Times Are Typed In Media
    [Tags]    DC-76
    Go To    tracks
    Type Into    media-search    rock the
    Click    media-song-0
    Type Into    media-in    0:21,5
    Press Key    Return    item=media-in
    OVCP Log Should Contain    → POINTS goals/rock-the-rink IN 21500
    Text Should Be    start-value    In 0:21.5
    Type Into    media-length    17.5
    Press Key    Return    item=media-length
    OVCP Log Should Contain    → POINTS goals/rock-the-rink OUT 39000
    Text Should Be    end-value    Out 0:39.0
    Item Property Should Be    media-length    text    17.5 s
    # up is a tenth more; Esc leaves it as it was
    Press Key    Up    item=media-out
    OVCP Log Should Contain    → POINTS goals/rock-the-rink OUT 39100
    Type Into    media-out    1:00
    Press Key    Escape    item=media-out
    Item Property Should Be    media-out    text    0:39.1
    # no time at all is told, and changes nothing
    Type Into    media-in    soon
    Press Key    Return    item=media-in
    Text Should Contain    toast    A time is written as
    Item Property Should Be    media-in    text    0:21.5
    # I after Out: that one goes
    Click    track-line    at=.8    down=.8
    Press Key    I    item=view-tracks
    OVCP Log Should Contain    OUT NONE
    Text Should Contain    start-value    In 1:1
    Text Should Be    end-value    To the end
    # an empty field: none
    Type Into    media-in    ${EMPTY}
    Press Key    Return    item=media-in
    Text Should Be    start-value    In 0:00.0

What Is Heard In Media Stops Where The Part Ends
    [Tags]    DC-76
    Go To    tracks
    Type Into    media-search    rock the
    Click    media-song-0
    OVCP Send    POINTS goals/rock-the-rink IN 10000 OUT 11500
    Text Should Be    end-value    Out 0:11.5
    Click    media-stop
    Text Should Be    media-time    0:10.0
    Click    media-play
    Text Should Be    media-play    Pause
    Text Should Be    media-play    Play    timeout=4s
    Text Should Be    media-time    0:10.0
    # from after it, it plays on
    Click    track-line    at=.5    down=.8
    Press Key    Space    item=view-tracks
    Text Should Be    media-play    Pause
    Keyword Should Keep Succeeding    1s    Text Should Be    media-play    Pause
    Click    media-stop
    Text Should Be    media-play    Play
    OVCP Send    POINTS goals/rock-the-rink IN NONE OUT NONE

A Part Is Dropped On The Lane That Says So
    [Documentation]    #344: also where the hand is not on a lane but beside one, and when the column has scrolled under it.
    [Tags]    DC-76    DC-79
    ...    AND    OVCP Send    CLEAR 2-10 PLAN    AND    Screenshot If Failed
    Resize Window    1100    620
    Go To    tracks
    Type Into    media-search    rock the
    Click    media-song-0
    # above the first lane it is the first
    Drag And Hold    media-part    media-column-title
    Text Should Be    media-lane-1-60-note    + at the end
    Let Go    media-column-title
    Text Should Contain    toast    Added Rock The Rink to Home goal
    # below the last one in sight: the column scrolls on to the last lane of all, and that one gets it
    Drag And Hold    media-part    media-column-foot
    Wait Until Keyword Succeeds    8s    0.2s    Text Should Be    media-lane-2-10-note    + at the end
    Let Go    media-column-foot
    Text Should Contain    media-lane-2-10-note    song
    # let go of beside the column it is nothing
    ${was}=    Get Text    media-lane-2-10-note
    Drag And Hold    media-part    media-lane-2-10
    Carry    media-overview
    Let Go    media-overview
    Text Should Be    media-lane-2-10-note    ${was}

The Wheel And Two Fingers Zoom With Ctrl
    [Documentation]    #344: a touchpad's scrolling was not taken for the wheel, in Media and in the timeline.
    [Tags]    DC-76    DC-60
    Go To    tracks
    Type Into    media-search    rock the
    Click    media-song-0
    FOR    ${fingers}    IN    ${False}    ${True}
        ${was}=    Get Property    media-seen    width
        Scroll    media-wave    4    ctrl    ${fingers}
        ${now}=    Get Property    media-seen    width
        Should Be True    ${now} < ${was} / 2
        Scroll    media-wave    -6    ctrl    ${fingers}
        Item Property Should Be    media-seen    width    ${was}
    END
    OVCP Send    LOADBG 1-60 goals/rock-the-rink
    Go To    planning
    Click    plan-view-timeline
    FOR    ${fingers}    IN    ${False}    ${True}
        ${was}=    Get Property    tl-1-60-song-1    width
        Scroll    tl-1-60-strip    2    ctrl    ${fingers}    0.1
        ${now}=    Get Property    tl-1-60-song-1    width
        Should Be True    ${now} > ${was} * 1.3
        Scroll    tl-1-60-strip    -2    ctrl    ${fingers}    0.1
    END
    Click    plan-view-covers
    OVCP Send    CLEAR 1-60 PLAN 1

Media Is Zoomed Into, And The Whole Song Shows Where
    [Tags]    DC-76
    Go To    tracks
    Type Into    media-search    rock the
    Click    media-song-0
    ${whole}=    Get Property    media-seen    width
    ${strip}=    Get Property    media-overview    width
    Should Be Equal As Integers    ${whole}    ${strip}
    Pinch    media-wave    4
    ${seen}=    Get Property    media-seen    width
    Should Be True    ${seen} < ${whole} / 3
    ${x}=    Get Property    media-seen    x
    # a click beside the box brings it there, and it is dragged
    Click    media-overview    at=.9
    ${right}=    Get Property    media-seen    x
    Should Be True    ${right} > ${x}
    Drag Along    media-overview    .9    .3
    ${back}=    Get Property    media-seen    x
    Should Be True    ${back} < ${right}
    Take Screenshot    media-zoomed
    # all of it, and back
    Press Key    Z    shift    item=view-tracks
    Item Property Should Be    media-seen    width    ${strip}
    Press Key    Z    shift    item=view-tracks
    Item Property Should Be    media-seen    width    ${seen}
    Click    media-zoom-less
    Click    media-whole
    # how high it is, remembered
    ${high}=    Get Property    media-wave    height
    Click    media-tall
    Click    media-height-less
    ${low}=    Get Property    media-wave    height
    Should Be True    ${low} < ${high}
    Click    media-height-more
    Click    media-tall

The Next Song In Media Is Heard When This One Was
    [Tags]    DC-76
    Go To    tracks
    Type Into    media-search    ${EMPTY}
    Click    media-song-0
    ${first}=    Get Text    edit-title
    Click    media-next
    Text Should Not Contain    edit-title    ${first}
    Text Should Be    media-play    Play
    ${second}=    Get Text    edit-title
    Click    media-play
    Text Should Be    media-play    Pause
    Click    media-prev
    Text Should Be    edit-title    ${first}
    Text Should Be    media-play    Pause
    Click    media-stop
    Text Should Be    media-play    Play

Media Opens On The Song That Plays
    [Tags]    DC-73
    # with nothing playing, the song they had last
    Go To    tracks
    Type Into    media-search    organ
    Click    media-song-0
    Text Should Be    edit-title    Organ Loop
    Go To    planning
    Go To    tracks
    Text Should Be    edit-title    Organ Loop
    # the one that plays, marked
    OVCP Send    LOADBG 1-50 pause/warmup-mix
    OVCP Send    LOADBG 1-60 goals/away-horn
    OVCP Send    PLAY 1-50
    Go To    planning
    Should Be Visible    plan-1-50-playing
    Go To    tracks
    Text Should Be    edit-title    Warmup Mix
    Type Into    media-search    warmup
    Should Be Visible    media-song-0-playing
    # and its lane glows, the others do not (#344)
    Should Be Visible    media-lane-1-50-glow
    Should Not Be Visible    media-lane-1-60-glow
    Take Screenshot    media-playing
    # then it follows the user: another song that starts moves the mark alone
    Type Into    media-search    rock the
    Click    media-song-0
    Text Should Be    edit-title    Rock The Rink
    Should Not Be Visible    media-song-0-playing
    OVCP Send    PLAY 1-60
    Sleep    0.5s
    Text Should Be    edit-title    Rock The Rink
    Type Into    media-search    horn aw
    Should Be Visible    media-song-0-playing
    OVCP Send    STOP 1-60 MIX 0
    OVCP Send    STOP 1-50 MIX 0
    Should Not Be Visible    media-song-0-playing
    OVCP Send    CLEAR 1-50 PLAN 1
    OVCP Send    CLEAR 1-60 PLAN 1

The Timeline Has The Lane's Switches
    [Tags]    DC-68
    Go To    planning
    Click    plan-view-timeline
    # the same switches as the covers, under the lane's name: they set the lane
    Item Property Should Be    tl-1-40-shuffle    on    false
    Click    tl-1-40-shuffle
    OVCP Log Should Contain    → LANE SET 1-40 SHUFFLE ON
    Item Property Should Be    tl-1-40-shuffle    on    true
    Click    tl-1-40-loop
    OVCP Log Should Contain    → LANE SET 1-40 LOOP ON
    Click    tl-1-40-hold
    OVCP Log Should Contain    → LANE SET 1-40 HOLD ON
    Item Property Should Be    tl-1-40-hold    on    true
    # the covers show the same
    Click    plan-view-covers
    Item Property Should Be    plan-1-40-shuffle    on    true
    Item Property Should Be    plan-1-40-hold    on    true
    OVCP Send    LANE SET 1-40 SHUFFLE OFF LOOP OFF HOLD OFF

A Lane That Plays On By Itself Does So From The Set List Too
    [Tags]    DC-68    RP-99
    # #227: seen and set on the lane, and the gaps say what happens there
    OVCP Send    CLEAR 1-40
    OVCP Send    CLEAR 1-40 PLAN 1 COUNT 9
    OVCP Send    LANE SET 1-40 MIX 300 LOOP ON
    Go To    planning
    OVCP Send    LOADBG 1-40 goals/rock-the-rink LENGTH 1500
    OVCP Send    LOADBG 1-40 pause/organ-loop LENGTH 30000
    Click    plan-view-timeline
    Item Property Should Be    tl-1-40-auto    on    false
    Text Should Be    tl-1-40-gap-0    Waits for the next press
    Click    tl-1-40-auto
    OVCP Log Should Contain    → LANE SET 1-40 AUTO ON
    Item Property Should Be    tl-1-40-auto    on    true
    Text Should Be    tl-1-40-gap-0    Plays on by itself
    Take Screenshot    timeline-plays-on
    # Play goes on past the first song, and the line goes with it
    Click    tl-1-40-0-bar    at=0.02
    Click    tl-play
    Text Should Be    tl-play    Pause
    Sleep    2.5s
    Text Should Be    tl-play    Pause
    Click    plan-view-covers
    Item Property Should Be    plan-1-40-1-heard    visible    true
    Click    plan-stop
    Item Property Should Be    plan-1-40-auto    on    true
    Click    plan-1-40-auto
    OVCP Log Should Contain    → LANE SET 1-40 AUTO OFF
    OVCP Send    LANE SET 1-40 LOOP OFF

A Song Has Its Own Level
    [Tags]    DC-66    DC-76    RP-108
    Go To    tracks
    Type Into    media-search    rink
    Click    media-song-0
    Text Should Be    edit-title    Rock The Rink
    Text Should Be    media-level    0 dB
    # typed, or a tenth at a time
    Type Into    media-db    -2
    Press Key    Return    item=media-db
    OVCP Log Should Contain    → GAIN goals/rock-the-rink -2.0
    OVCP Log Should Contain    101 GAIN
    Text Should Be    media-level    −2.0 dB
    Press Key    Up    item=media-db
    OVCP Log Should Contain    → GAIN goals/rock-the-rink -1.9
    Text Should Be    media-level    −1.9 dB
    Take Screenshot    media-level
    # the same song elsewhere has it too: it is the song's
    OVCP Send    GAIN goals/rock-the-rink
    OVCP Log Should Contain    -1.9
    # the line across the waveform is dragged up, and the waveform grows
    Drag    media-level    start-value
    Text Should Contain    media-level    +
    ${gain}=    Get Property    waveform    gain
    Should Be True    ${gain} > 1.2
    # a double click: 0 dB
    Double Click    media-level
    OVCP Log Should Contain    → GAIN goals/rock-the-rink NONE
    Text Should Be    media-level    0 dB

A Level Moves Between Points On Its Line
    [Tags]    DC-107    RP-145
    Go To    tracks
    Type Into    media-search    rink
    Click    media-song-0
    Text Should Be    edit-title    Rock The Rink
    Text Should Be    media-level    0 dB
    # a click on the line is a point there, and it has the ring
    Click    track-line    at=.3
    OVCP Log Should Contain    → LEVELS goals/rock-the-rink
    OVCP Log Should Contain    101 LEVELS
    Click    track-line    at=.5
    Text Should Contain    level-point-1    0 dB
    # dragged down and along
    Drag    level-point-1    track-line    at=.45    down=.75
    Text Should Contain    level-point-1    −
    Text Should Contain    level-point-0    0 dB
    Take Screenshot    level-points
    # the arrow keys: up a tenth, with Shift a whole dB
    ${was}=    Get Text    level-point-1
    Press Key    Up    modifiers=shift    item=level-point-1
    ${now}=    Get Text    level-point-1
    Should Not Be Equal    ${was}    ${now}
    # a click away from the line moves the playhead, as before
    Click    track-line    at=.6    down=.9
    Should Not Be Visible    level-point-2
    # a double click takes a point away; without any the level is one line again
    Double Click    level-point-1
    Should Not Be Visible    level-point-1
    Double Click    level-point-0
    OVCP Log Should Contain    → LEVELS goals/rock-the-rink NONE
    Should Not Be Visible    level-point-0

The Level Is Heard While It Is Dragged
    [Documentation]    #343: the engine was told only when the mouse was let go.
    [Tags]    DC-107    RP-145
    Go To    tracks
    Type Into    media-search    rink
    Click    media-song-0
    Text Should Be    edit-title    Rock The Rink
    OVCP Send    LEVELS goals/rock-the-rink 20000 0 50000 0
    Text Should Contain    level-point-1    0 dB
    Click    media-play
    Should Be Visible    playhead
    # down, and up again, without letting go
    Drag And Hold    level-point-1    media-overview
    The Engine Has The Level Of The Point
    Carry    track-line
    The Engine Has The Level Of The Point
    # Esc: as it was
    Press Key    Escape    item=level-point-1
    Wait Until Keyword Succeeds    3s    0.1s    The Engine Was Last Told    [50000,0.0]
    Let Go    track-line
    Text Should Contain    level-point-1    0 dB
    # let go, the last one counts
    Drag And Hold    level-point-1    media-overview
    Let Go    media-overview
    The Engine Has The Level Of The Point
    # and the whole level by its line
    Drag And Hold    media-level    media-overview
    OVCP Log Should Contain    101 GAIN
    Let Go    media-overview

Media Finds Songs By Their Words Or A Link And Previews Without Changing The Lane
    [Tags]    DC-64    DC-50
    Go To    tracks
    Type Into    media-search    no such song
    Should Not Be Visible    media-song-0
    Text Should Be    media-tip    Nothing found.
    # a link goes to the server (no Spotify logged in here)
    Type Into    media-search    https://open.spotify.com/track/abc
    OVCP Log Should Contain    → STREAMING LINK https://open.spotify.com/track/abc
    Type Into    media-search    organ
    Click    media-song-0
    Text Should Be    edit-title    Organ Loop
    Click    media-play
    OVCP Log Should Contain    → PLAY 1-60 pause/organ-loop SEEK 0 PREVIEW
    Text Should Be    media-play    Pause
    Should Be Visible    playhead
    Take Screenshot    media-preview
    Click    media-play
    OVCP Log Should Contain    → STOP 1-60
    Text Should Be    media-play    Play

Sessions Are The Server's
    [Tags]    DC-40
    Go To    sessions
    Text Should Be    session-current    Not saved yet
    Type Into    session-name    Robot one
    Click    btn-saveas
    OVCP Log Should Contain    → SESSION SAVE "Robot one"
    Text Should Be    session-current    Robot one
    Text Should Be    session-0-name    Robot one
    # the name taken: a second click replaces it
    Type Into    session-name    Robot one
    Click    btn-saveas
    Text Should Be    btn-saveas    Replace it
    Click    btn-saveas
    OVCP Log Should Contain    → SESSION SAVE "Robot one" OVERWRITE
    Click    btn-save
    OVCP Log Should Contain    → SESSION SAVE${SPACE}${SPACE}\[REQ
    # with music playing, a second click stops it and loads
    OVCP Send    PLAY 1-60 goals/rock-the-rink
    Sleep    1s
    Click    session-0-fresh
    Text Should Be    session-0-fresh    Click again
    OVCP Log Should Not Contain    → SESSION LOAD
    Click    session-0-fresh
    OVCP Log Should Contain    → STOP 1-60 MIX 0
    OVCP Log Should Contain    → SESSION LOAD "Robot one" FRESH
    Take Screenshot    sessions
    Type Into    session-name    Robot two
    Click    btn-saveas
    Text Should Be    session-0-name    Robot two
    Click    session-0-delete
    Click    session-0-delete
    OVCP Log Should Contain    → SESSION DELETE "Robot two"
    Text Should Be    session-0-name    Robot one

Sessions Set The Teams By Hand And List Them
    [Tags]    DC-46    DC-47
    Go To    sessions
    Type Into    team-home-name    Testby HC
    Type Into    team-home-short    tby
    Type Into    team-away-name    Provstads IF
    Click    btn-teams
    OVCP Log Should Contain    → MATCH SET HOMENAME "Testby HC" HOMECODE TBY AWAYNAME "Provstads IF"
    # the server made the away short form from the name; In-game's score shows both
    Text Should Be    team-away-short    PRO
    Go To    in-game
    Text Should Be    ovcp-score-homecode    TBY
    Text Should Be    ovcp-score-awaycode    PRO
    Go To    sessions
    Type Into    session-name    Robot teams
    Click    btn-saveas
    Text Should Be    session-0-name    Robot teams
    Text Should Contain    session-0-info    Testby HC – Provstads IF
    Text Should Contain    session-0-info    song
    Take Screenshot    sessions-teams

A Game Is Played In The Format Of Its League
    [Tags]    DC-118
    Go To    sessions
    Text Should Be    format-says    3 periods of 20 min, then overtime and a shootout. Intermission 15 min.
    Click    format-1
    OVCP Log Should Contain    → MATCH FORMAT USE F14
    Text Should Be    format-says    2 periods of 20 min, then overtime and a shootout. Intermission 15 min.
    # Next period counts to the second, then it is overtime, and no further
    OVCP Send    MATCH SET PERIOD 1
    Go To    in-game
    Click    ovcp-score
    Text Should Be    ovcp-period-next    Next period
    Click    ovcp-period-next
    OVCP Log Should Contain    → MATCH SET PERIOD 2
    Text Should Be    ovcp-period-next    Overtime
    Take Screenshot    format-overtime
    Click    ovcp-period-next
    OVCP Log Should Contain    → MATCH SET PERIOD 3
    Should Not Be Visible    ovcp-period-next
    Text Should Contain    ovcp-period    Overtime
    Click    ovcp-score
    # the venue's own, made and used at once, then taken away
    Go To    sessions
    Click    format-own
    Type Into    format-name    U12 cup
    Click    format-periods-2
    Type Into    format-length    15
    Type Into    format-break    10
    Click    format-over-none
    Click    format-shoot-none
    Take Screenshot    format-own
    Click    format-save
    OVCP Log Should Contain    → MATCH FORMAT SAVE "U12 cup" PERIODS 2 LENGTH 15:00 INTERMISSION 10:00 OVERTIME NONE SHOOTOUT OFF
    Text Should Be    format-says    2 periods of 15 min. Intermission 10 min.
    Text Should Be    format-3    U12 cup 2 × 15
    Take Screenshot    format-chosen
    Click    format-change
    Click    format-remove
    OVCP Log Should Contain    → MATCH FORMAT REMOVE "U12 cup"
    # this game is still played so, until another is chosen
    Text Should Be    format-3    U12 cup 2 × 15
    Click    format-0
    Should Not Be Visible    format-3

Settings Choose What Feeds The Match And The Game On OVR
    [Tags]    DC-48    DC-81
    Go To Setup    game
    # what feeds each section is the server's: this one is built without OVR and says so
    Click    feed-matchdata-ovr
    OVCP Log Should Contain    → MATCH MATCHDATA OVR
    Should Not Be Visible    feed-matchdata-state
    Click    btn-ovr-change
    Text Should Be    ovr-game-text    No game chosen
    Click    btn-ovr-change
    OVCP Log Should Contain    → MATCH GAMES
    # this server is built without OVR: it says so instead of a list
    Text Should Contain    ovr-games-note    built without OVR
    Take Screenshot    settings-ovr

Settings Show The Server And Spotify Through It
    [Tags]    DC-41
    Go To Setup    server
    Text Should Contain    server-status    Connected to 127.0.0.1:
    # the server's Spotify, whether or not it is built with it (logging in: 16_ovcp_spotify.robot)
    Go To Setup    spotify
    Should Be Visible    spotify-status
    Take Screenshot    settings

The Venue's Songs Are Saved To A USB Stick
    [Tags]    DC-82
    Go To Setup    venues
    Text Should Contain    venue-note    Plug in a USB stick
    Plug In USB Stick    DJ STICK
    Should Be Visible    venue-save-0    timeout=5s
    Text Should Be    venue-save-0    Save to DJ STICK
    # no list without the venue's name
    Should Be Disabled    venue-save-0
    Type Into    venue-name    Brinken
    Click    venue-save-0
    OVCP Log Should Contain    → MEDIA EXPORT Brinken
    Text Should Contain    venue-note    songs to DJ STICK. Eject it
    ${list}=    USB Stick Song List    DJ STICK
    Should Be Equal    ${list}[venue]    Brinken
    Should Not Be Empty    ${list}[songs]
    Should Not Contain    ${{ str($list) }}    spotify
    Take Screenshot    settings-venue

The Songs Are Made Equally Loud From Setup
    [Tags]    DC-63
    Go To Setup    sound
    Text Should Be    loudness-text    -18 LUFS
    Click    toggle-loudness
    OVCP Log Should Contain    → MIXER 1 LOUDNESS -18
    Text Should Be    toggle-loudness    On
    # another screen's change shows here
    Other Client Sends    MIXER 1 LOUDNESS -16
    Text Should Be    loudness-text    -16 LUFS
    Take Screenshot    loudness
    Click    toggle-loudness
    OVCP Log Should Contain    → MIXER 1 LOUDNESS OFF
    Text Should Be    toggle-loudness    Off

A Game Type Is Previewed Then Loaded
    [Tags]    DC-42    DC-43    DC-152
    Go To    sessions
    Should Not Be Visible    ovcp-nav-gametype
    Text Should Be    gt-file-0    Hockey
    Text Should Contain    gt-file-0-whose    Comes with the program
    Text Should Contain    gt-file-0-info    7 lanes · 7 shortcuts
    Text Should Be    gt-file-1    Normal match
    Should Not Be Visible    gt-save
    Take Screenshot    gametype-list
    # what comes with the program is not one's own to change
    Click    gt-file-0-more
    Should Be Visible    gt-menu-comes
    Should Not Be Visible    gt-menu-delete
    Press Key    Escape
    Click    gt-file-1-start
    Text Should Be    gametype-preview-head    Start from this game type?
    Text Should Be    gametype-preview-name    Normal match
    Text Should Contain    gametype-missing    not in this computer's music folder
    OVCP Log Should Contain    → GAMETYPE CHECK {
    OVCP Log Should Not Contain    → GAMETYPE LOAD
    Take Screenshot    gametype-preview
    Click    gametype-confirm
    OVCP Log Should Contain    → GAMETYPE LOAD {
    Text Should Be    gametype-preview-head    Loaded
    Click    gametype-cancel
    Should Not Be Visible    gametype-preview
    Text Should Be    gametype-now    Started from the game type Normal match.
    Text Should Contain    gt-file-1-whose    in use
    Take Screenshot    gametype
    # In-game: the lane's colour and icon, and the sound effects as shortcuts (#264)
    Go To    in-game
    ${color}=    Get Property    ovcp-pad-1-60    color
    Should Be Equal    ${color}    \#f0a050
    ${icon}=    Get Property    ovcp-pad-1-60    icon
    Should Be Equal    ${icon}    puck
    Should Be Visible    ovcp-pad-2-20
    Should Be Visible    ovcp-pad-2-10
    Take Screenshot    ingame-gametype

In-game Has The Shortcuts In The Order Of The Day
    [Documentation]    #353: they were in the order of what covers what, with Medals first.
    [Tags]    DC-133    DC-152
    # while music plays, starting from one stops it, and says so before it does
    OVCP Send    LOADBG 1-20 pause/organ-loop
    OVCP Send    PLAY 1-20
    Go To    sessions
    Text Should Be    gt-file-2    F10 poolspel
    Click    gt-file-2-start
    Text Should Be    gametype-preview-name    F10 poolspel
    Text Should Be    gametype-confirm    Stop the music and start
    Click    gametype-confirm
    Text Should Be    gametype-preview-head    Loaded
    Click    gametype-cancel
    # in the Set list, what covers what
    Go To    planning
    ${medals}=    Get Property    plan-1-50    y
    ${warmup}=    Get Property    plan-1-10    y
    Should Be True    ${medals} < ${warmup}
    Go To    in-game
    The Shortcuts Are    1-10    1-20    1-30    1-40    1-50
    Take Screenshot    ingame-order

With No Lanes In-game Loads Hockey In One Click
    [Tags]    DC-42
    OVCP Send    GAMETYPE LOAD {"format":"rinkdj-game-type","version":1,"name":"Empty","lanes":[]}
    Go To    in-game
    Text Should Be    ovcp-nosetup-text    No shortcuts set up yet
    Take Screenshot    ingame-no-pads
    Click    ovcp-loadstd
    Should Not Be Visible    ovcp-nosetup
    Text Should Be    ovcp-pad-name-1-60    Home goal
    The Shortcuts Are    1-60    1-20    1-50    1-40    1-30    1-10    2-10
    Should Be Visible    ovcp-pad-2-10
    Go To    sessions
    Text Should Contain    gt-file-0-whose    in use
    Click    gametype-cancel

The Lanes Are Edited And Saved As A Game Type
    [Tags]    DC-53    DC-54    DC-152
    Go To    planning
    OVCP Send    LOADBG 1-20 pause/organ-loop
    Right Click    plan-1-20-head
    Click    lane-menu-edit
    Text Should Be    lane-title    Edit lane
    Text Should Be    lane-name    Break music
    Type Into    lane-name    Paus
    Click    lane-color-2aa198
    # its fade: the next song at full at once, while the last one fades out (#91)
    Click    lane-mix-4000
    Click    lane-fade-cut
    Take Screenshot    lane-dialog
    # nothing is sent before it is saved, and then all at once
    OVCP Log Should Not Contain    → LANE SET 1-20
    Click    lane-save
    OVCP Log Should Contain    → LANE SET 1-20 NAME Paus COLOR \#2aa198 MIX 4000 CUT
    Item Property Should Be    plan-1-20    title    Paus
    # a new lane has a shortcut in In-game, and says so
    Click    plan-add-1
    Type Into    lane-name    Uppvärmning
    Click    lane-save
    Text Should Be    plan-1-70-ingame    In-game
    Go To    in-game
    Text Should Be    ovcp-pad-name-1-70    Uppvärmning
    Go To    sessions
    Click    gt-saveas
    # not over one that comes with the program
    Type Into    gt-saveas-name    Hockey
    Should Be Disabled    gt-saveas-ok
    Text Should Contain    gt-saveas-note    comes with the program
    Take Screenshot    gametype-saveas
    Type Into    gt-saveas-name    F14 - Brinken
    Click    gt-saveas-ok
    Text Should Be    gt-file-6    F14 - Brinken
    Text Should Contain    gt-file-6-whose    in use
    Text Should Be    gametype-now    Started from the game type F14 - Brinken.
    # a lane removed: the file is not as the lanes are
    Go To    planning
    Right Click    plan-1-70-head
    Click    lane-menu-remove
    Text Should Be    lane-remove-title    Remove the lane Uppvärmning?
    Should Be Visible    plan-1-70
    Click    lane-remove-yes
    Should Not Be Visible    plan-1-70
    Go To    sessions
    Text Should Contain    gametype-now    Changed since
    # started from again: the lane is back
    Click    gt-file-6-start
    Should Be Visible    gametype-unsaved
    Click    gametype-confirm
    Text Should Be    gametype-preview-head    Loaded
    Click    gametype-cancel
    Text Should Not Contain    gametype-now    Changed since
    # another name, and then away, asked first
    Click    gt-file-6-more
    Take Screenshot    gametype-menu
    Click    gt-menu-rename
    Type Into    gt-saveas-name    Brinken
    Click    gt-saveas-ok
    Text Should Be    gt-file-6    Brinken
    Click    gt-file-6-more
    Click    gt-menu-delete
    Click    gt-file-6-keep
    Text Should Be    gt-file-6    Brinken
    Click    gt-file-6-more
    Click    gt-menu-delete
    Click    gt-file-6-delete
    Should Not Be Visible    gt-file-6

New Game Clears The Played Marks
    [Documentation]    #355: it was in the covers only, and said to stop the music at the second press.
    [Tags]    DC-60
    Go To    planning
    FOR    ${view}    IN    covers    timeline
        Click    plan-view-${view}
        Should Be Visible    btn-newgame
        Take Screenshot    newgame-${view}
    END
    # while music plays the first press says so, and asks nothing
    OVCP Send    LOADBG 1-40 pause/organ-loop
    OVCP Send    PLAY 1-40
    Click    plan-view-covers
    Text Should Be    plan-1-40-0    ▶ Organ Loop
    Click    btn-newgame
    Text Should Contain    toast    Stop the music first
    Text Should Be    btn-newgame    New game
    OVCP Send    STOP 1-40
    Text Should Not Contain    plan-1-40-0    ▶
    Click    btn-newgame
    Text Should Be    btn-newgame    Click again: new game
    Click    btn-newgame
    OVCP Log Should Contain    → SESSION RESTART
    OVCP Send    CLEAR 1-40 PLAN 1

The Song List Is Shown As A List, With Covers Or As A Grid, And Sorted
    [Tags]    DC-77
    Go To    tracks
    Type Into    media-search    ${EMPTY}
    # each song has its style and tempo; what is not known is a line
    Click    media-sort
    Click    media-sort-tempo
    Should Not Be Visible    media-sort-tempo
    Text Should Be    media-song-0    Organ Loop
    Text Should Be    media-song-0-facts    Organ · 96 BPM
    # the same again: the other way, and those without a tempo stay last
    Click    media-sort
    Click    media-sort-tempo
    Text Should Be    media-song-0    Rock The Rink
    Text Should Be    media-song-0-facts    Rock · 142 BPM
    Text Should Be    media-song-3-facts    –
    Press Key    Escape    item=view-tracks
    Take Screenshot    songs-covers
    Click    media-view-list
    Text Should Be    media-song-0    Rock The Rink
    Should Not Be Visible    media-song-0-facts
    Take Screenshot    songs-list
    Click    media-view-grid
    Click    media-song-1
    Text Should Be    edit-title    Warmup Mix
    Text Should Contain    edit-facts    Electronic · 124 BPM
    Take Screenshot    songs-grid
    # the Set list's is the same one
    Go To    planning
    Text Should Be    plan-song-0    Rock The Rink
    Should Not Be Visible    plan-song-0-facts
    Click    plan-view-covers
    Click    plan-sort
    Click    plan-sort-artist
    Press Key    Escape    item=view-planning
    Text Should Be    plan-song-0    Away Horn

The Song List Is Filtered, And The Filter Is Seen
    [Tags]    DC-78
    Go To    tracks
    Text Should Be    media-tip    5 songs
    Click    media-filter
    Click    media-filter-style-Rock
    Text Should Be    media-tip    1 of 5 songs
    Text Should Be    media-song-0    Rock The Rink
    Click    media-filter-style-Electronic
    Text Should Be    media-tip    2 of 5 songs
    Take Screenshot    songs-filter
    # a tempo: from the right end down to the middle
    Click    media-filter-tempo    at=0.5
    Text Should Be    media-tip    1 of 5 songs
    Text Should Be    media-song-0    Warmup Mix
    # closed, each filter is a chip that takes it away
    Click    media-filter
    Text Should Be    media-chip-styles    Rock, Electronic
    Text Should Contain    media-chip-tempo    BPM
    Click    media-chip-styles
    Should Not Be Visible    media-chip-styles
    Text Should Be    media-tip    2 of 5 songs
    # the Set list has the same filter
    Go To    planning
    Text Should Contain    plan-tip    2 of 5 songs
    Click    plan-chip-tempo
    Text Should Contain    plan-tip    5 songs
    # used in a lane, or not
    OVCP Send    LOADBG 1-30 sfx/make-some-noise
    Click    plan-filter
    Click    plan-filter-used-out
    Type Into    plan-search    noise
    Text Should Be    plan-tip    Nothing found.
    Click    plan-filter-used-in
    Text Should Be    plan-song-0    Make Some Noise
    Click    plan-filter-from-spotify
    Text Should Be    plan-tip    Nothing found.
    Click    plan-filter-clear
    Click    plan-filter
    Type Into    plan-search    ${EMPTY}
    OVCP Send    CLEAR 1-30 PLAN 1

A Lane Is Renamed By A Double Click On Its Name
    [Tags]    DC-61    DC-62
    # in the covers (#290): the field stays when the button is let go of, and Enter keeps what is written
    Go To    planning
    Click    plan-view-covers
    # a key first: it makes the main window the active one, as under a hand; no field has or loses the focus else
    Press Key    Up    item=view-planning
    ${before}=    Get Property    plan-1-60    title
    Double Click    plan-1-60-head
    Sleep    300ms
    Should Be Visible    plan-1-60-name
    Item Property Should Be    plan-1-60-name    activeFocus    true
    Type Into    plan-1-60-name    Our goal
    Press Key    Return    item=plan-1-60-name
    Should Not Be Visible    plan-1-60-name
    Item Property Should Be    plan-1-60    title    Our goal
    Go To    in-game
    Text Should Contain    ovcp-pad-1-60    Our goal
    # Esc goes back to the name it had
    Go To    planning
    Double Click    plan-1-60-head
    Sleep    300ms
    Type Into    plan-1-60-name    Not this
    Press Key    Escape    item=plan-1-60-name
    Should Not Be Visible    plan-1-60-name
    Item Property Should Be    plan-1-60    title    Our goal
    # and in the timeline
    Click    plan-view-timeline
    Double Click    tl-1-60-title
    Sleep    300ms
    Should Be Visible    tl-1-60-name
    Type Into    tl-1-60-name    ${before}
    Press Key    Return    item=tl-1-60-name
    Should Not Be Visible    tl-1-60-name
    Click    plan-view-covers
    Item Property Should Be    plan-1-60    title    ${before}

A Double Click On Save As Saves Once And The App Goes On
    [Tags]    DC-40
    # #373: the second click is refused before the list here has the name
    Go To    sessions
    FOR    ${n}    IN RANGE    6
        Type Into    session-name    Robot double ${n}
        Double Click    btn-saveas
        Text Should Be    session-current    Robot double ${n}
    END
    # and a name without a letter or a digit
    Type Into    session-name    ...
    Click    btn-saveas
    Text Should Contain    toast    A name has 1 to 60 characters
