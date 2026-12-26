// OV DJ Web: the in-game view and the OVR prompter. It speaks OVCP, as every screen does; a browser cannot
// open a TCP connection, so here the same lines travel in a WebSocket.
// It draws only from the server's state (SUBSCRIBE, INFO, MATCH LOG) and its events, never from its own presses.
'use strict';

// ---------- OVCP lines (as ovcp/src/line.rs) ----------

/** Split a line into parameters: whitespace separates, "…" quotes, \ escapes (\n is a newline). null: an open quote. */
function split(line) {
  const out = [];
  let cur = '', quoted = false, have = false;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (c === '\\') {
      i++;
      if (i >= line.length) cur += '\\';
      else cur += line[i] === 'n' ? '\n' : line[i];
      have = true;
    } else if (c === '"') { quoted = !quoted; have = true; }
    else if (/\s/.test(c) && !quoted) { if (have) { out.push(cur); cur = ''; have = false; } }
    else { cur += c; have = true; }
  }
  if (quoted) return null;
  if (have) out.push(cur);
  return out;
}

/** A parameter as it goes on a line: quoted when it has whitespace, quotes or backslashes, or is empty. */
function quote(p) {
  p = String(p);
  if (p !== '' && !/[\s"\\]/.test(p)) return p;
  return '"' + p.replace(/[\\"]/g, m => '\\' + m).replace(/\n/g, '\\n') + '"';
}

/**
 * Reply and event framing. Feed it text as it comes; it calls onReply({req, code, name, ok, line, list, text})
 * and onEvent(name, body). 101 is followed by one JSON line, 201 (and 400) by one line, 200 by lines up to an empty one.
 */
class Framer {
  constructor(onReply, onEvent) { this.buf = ''; this.want = null; this.onReply = onReply; this.onEvent = onEvent; }
  feed(text) {
    this.buf += text;
    let i;
    while ((i = this.buf.indexOf('\n')) >= 0) {
      const line = this.buf.slice(0, i).replace(/\r$/, '');
      this.buf = this.buf.slice(i + 1);
      this.line(line);
    }
  }
  line(line) {
    const w = this.want;
    if (w) {
      if (w.kind === 'event') {
        this.want = null;
        let body = null;
        try { body = JSON.parse(line); } catch (e) { console.warn('OVCP: bad event JSON', w.name, line); return; }
        this.onEvent(w.name, body);
      } else if (w.kind === 'one') {
        this.want = null; w.r.line = line; this.onReply(w.r);
      } else if (line === '') {
        this.want = null; this.onReply(w.r);
      } else w.r.list.push(line);
      return;
    }
    const m = /^(?:RES (\S+) )?(\d{3})(?: (.*))?$/.exec(line);
    if (!m) { console.warn('OVCP: unexpected line', line); return; }
    const code = +m[2], rest = m[3] || '';
    if (code === 101 && !m[1]) { this.want = { kind: 'event', name: rest.trim() }; return; }
    const r = { req: m[1] || null, code, name: rest.split(' ')[0], ok: code < 300, text: rest, line: null, list: [] };
    if (code === 201 || code === 400) this.want = { kind: 'one', r };
    else if (code === 200) this.want = { kind: 'list', r };
    else this.onReply(r);
  }
}

// ---------- the language (#259) ----------

/**
 * The texts are written in English in the code; `tr` gives one in the language chosen, `{name}` being a value. The other
 * languages are one file each, `lang/web.sv.json` (the English text → the same in that language), and what the engine tells
 * is in `lang/engine.sv.json` by its message ID, the file the desktop app has too. A text that is not there stays English.
 */
const LANGS = { en: 'English', sv: 'Svenska' };
let LANG = 'en', WORDS = {}, ENGINE = {};
const fillIn = (s, values, say = String) => s.replace(/\{(\w+)\}/g, (all, k) => values && k in values ? say(values[k]) : all);
function tr(text, values) { return fillIn(WORDS[text] || text, values); }
/** The language: the one chosen on this screen, else the first of the browser's that there is, else English. */
function languageOf(chosen, browser) {
  if (chosen in LANGS) return chosen;
  return (browser || []).map(l => String(l).slice(0, 2).toLowerCase()).find(l => l in LANGS) || 'en';
}
function setLanguage(lang, words, engine) { LANG = lang; WORDS = words || {}; ENGINE = engine || {}; }

/** One message of the engine's, `{id, values, text}` (a value may be one too), in the language used. */
function messageText(m) {
  const words = ENGINE[m.id];
  return words ? fillIn(words, m.values || {}, v => v && typeof v === 'object' ? messageText(v) : String(v)) : m.text;
}
/** What the engine told, with each text that has an ID in the language used: `K` beside `K_id` and `K_values`, `message` beside `id` and `values`. */
function told(b) {
  if (LANG === 'en' || !b || typeof b !== 'object') return b;
  if (Array.isArray(b)) return b.map(told);
  const out = {};
  for (const [k, v] of Object.entries(b)) out[k] = k === 'values' || k.endsWith('_values') ? v : told(v);
  for (const k of Object.keys(b)) {
    const [text, id, values] = k === 'message' ? [k, 'id', 'values'] : k.endsWith('_id') ? [k.slice(0, -3), k, k.slice(0, -3) + '_values'] : [];
    if (text && typeof b[id] === 'string' && b[values]) out[text] = messageText({ id: b[id], values: b[values], text: b[text] });
  }
  return out;
}
/** A refusal after `MESSAGES IDS`, `403 PLAY ERROR {"id":…}`: its words in `text`, its ID in `refusal`. */
function toldRefusal(r) {
  const m = /^(\S+ (?:ERROR|FAILED) )(\{.*\})$/.exec(r.text || '');
  if (r.ok || !m) return r;
  try { const why = JSON.parse(m[2]); return { ...r, text: m[1] + messageText(why), refusal: why.id }; } catch (e) { return r; }
}

// ---------- operator rules, kept apart so the unit test can check them ----------

/** New game: every lane from the first song of its plan, 0–0, no OVR game. */
function newGameCommand() {
  return 'SESSION RESTART';
}

/**
 * What feeds a section of the match (#191), `gametime` or `matchdata`: its adapter, `ovr` or `off` (none: the score is by
 * hand, there is no match data), and its state: `ok`, `waiting` (nothing read yet) or `stale` (no answer: what was read
 * last stays). `ovr` is the server's OVR connection, for a server that does not say.
 */
function feedOf(match, ovr, section) {
  const f = match[section];
  if (f) return f.adapter ? f : { adapter: 'off', state: 'ok' };
  const on = section === 'gametime' ? ovr.connected : ovr.on;
  return { adapter: on ? 'ovr' : 'off', state: ovr.connected || !on ? 'ok' : 'waiting' };
}
const feedText = f => f.adapter !== 'ovr' ? tr('By hand') : f.state === 'stale' ? tr('No answer from OVR') : f.state === 'waiting' ? tr('Waiting for OVR') : 'OVR';

/**
 * The teams by hand (#77), for a game OVR does not report: MATCH SET with both names; a short form left empty is
 * left out, so the server makes one from the name.
 */
function teamsCommand(home, homeCode, away, awayCode) {
  const t = s => String(s || '').trim();
  return `MATCH SET HOMENAME ${quote(t(home))}${t(homeCode) ? ' HOMECODE ' + quote(t(homeCode).toUpperCase()) : ''}` +
    ` AWAYNAME ${quote(t(away))}${t(awayCode) ? ' AWAYCODE ' + quote(t(awayCode).toUpperCase()) : ''}`;
}

/**
 * Whether a command that was not delivered is sent again by itself after a reconnect. Only read marks: they are
 * idempotent and nothing goes wrong when they land late. Music commands (PLAY, STOP, PAUSE, DUCK…) are time-bound:
 * a goal song 20 s late is worse than none, so their button says "not delivered" and the operator presses again.
 */
function resendsItself(cmd) {
  return /^MATCH (UN)?READ /.test(cmd) || /^MIXER \d+ OUTPUT \d+ MUTE (ON|OFF)$/.test(cmd);
}

/**
 * The lanes that sound or are covered, as `ch-layer`, the lowest layer first on each channel. Stop music and Stop
 * now stop them one by one in this order: a covered lane is gone before the lane above it stops, so it never comes
 * back for a moment in between (a STOP takes one lane, as in CasparCG).
 */
function stoppableLanes(channels) {
  const out = [];
  for (const c of Object.keys(channels).sort((a, b) => a - b)) {
    const layers = (channels[c] && channels[c].layers) || {};
    for (const l of Object.keys(layers).sort((a, b) => a - b)) if (layers[l].foreground || layers[l].suspended || 'delay' in layers[l] || layers[l].coming) out.push(`${c}-${l}`);
  }
  return out;
}

/** STOP commands once each, a lane's first one kept, the lowest layer first on each channel. */
function stopOrder(cmds) {
  const lane = c => c.split(' ')[1].split('-').map(Number);
  const seen = new Set(), out = [];
  for (const c of cmds) { const a = c.split(' ')[1]; if (!seen.has(a)) { seen.add(a); out.push(c); } }
  return out.sort((x, y) => { const [a, b] = [lane(x), lane(y)]; return a[0] - b[0] || a[1] - b[1]; });
}

/** Stop now: every sounding or covered lane at once, no fade (a wrong song is cut at once, sound effects too). */
function stopNowCommands(channels) {
  const now = stoppableLanes(channels).map(a => `STOP ${a} MIX 0`);
  if (now.length) return now;
  // nothing plays, but something may still fade out: any lane's STOP ends that (#280)
  const num = (a, b) => a - b;
  for (const c of Object.keys(channels).sort(num)) {
    const first = Object.keys((channels[c] && channels[c].layers) || {}).sort(num)[0];
    if (first) return [`STOP ${c}-${first} MIX 0`];
  }
  return [];
}

/** How long the server remembers a reply to a REQ id (60 s); a resend within it keeps the id, so it runs once. */
const REMEMBER_MS = 55000;

// Stop and Announce act on every channel: music can play on any lane, sound effects included.
/** Is any channel ducked? `channels` is the state's channel map. */
function anyDucked(channels) {
  return Object.values(channels).some(c => c && c.duck !== undefined && c.duck < 0.999);
}
/** The commands for the Announce button: duck every channel to `pct` %, or bring every channel back. */
function announceCommands(channels, pct) {
  const all = Object.keys(channels);
  return anyDucked(channels) ? all.map(c => `MIXER ${c} DUCK 1.0 800`) : all.map(c => `MIXER ${c} DUCK ${(pct / 100).toFixed(2)} 300`);
}
/** The commands for Stop music: fade out every channel. */
function stopCommands(channels) {
  return stoppableLanes(channels).map(a => `STOP ${a} MIX 800`);
}

/**
 * One lane going over to another (#220, `LANE SET addr THEN to …`), as the desk says it (clients/qt ovcprules.cpp): the other lane
 * (`to`, `name`), whether it is on the beat (two songs that do not fit cross over as any other), whether the other has a song
 * (`can`), and the button's line (`says`). Null without a hand-over.
 */
function handOverOf(addr, channels) {
  const at = a => { const [c, l] = String(a).split('-'); return ((channels[c] || {}).layers || {})[l] || {}; };
  const { then, match } = at(addr);
  if (!then) return null;
  const other = at(then.lane), name = other.name || then.lane;
  const can = !!(other.foreground || other.suspended || [other.background, ...(other.waiting || [])].some(c => c && c.clip && !c.missing));
  const beat = 'beat' in then, onBeat = beat && match === 'ON';
  const how = !beat ? (then.mix ? tr('a crossfade') : tr('at once')) : onBeat ? tr('on the beat') : !match ? tr('on the beat if the songs fit')
    : tr('a crossfade: {why}', { why: { TEMPO: tr('tempos too far apart'), SPOTIFY: tr('from Spotify') }[match] || tr('no beats known') });
  return { addr, to: then.lane, name, onBeat, can, says: can ? tr('To {name}, {how}', { name, how }) : tr('{name} has no song to play', { name }) };
}
/** What a press of Hand over does now: of the lanes that play, the one on top that can; else `can` is false and `says` why. */
function handsOver(channels) {
  let none = { can: false, says: tr('Nothing plays') };
  for (const c of Object.keys(channels || {}).sort((a, b) => a - b)) {
    const layers = (channels[c] && channels[c].layers) || {};
    for (const l of Object.keys(layers).sort((a, b) => b - a)) {
      const fg = layers[l].foreground;
      if (fg ? fg.paused || fg.preview : !('delay' in layers[l])) continue;
      const h = handOverOf(`${c}-${l}`, channels);
      if (h && h.can) return h;
      if (!none.addr) none = h || { can: false, says: tr('No hand-over set') };
    }
  }
  return none;
}

/** What a tap on a pad sends: a playing pad stops (fading as Stop music does); any other starts or resumes. */
function padCommand(state, addr) {
  return state === 'playing' ? `STOP ${addr} MIX 800` : `PLAY ${addr}`;
}
/**
 * How long a lane is and what is left of it (#135), from the server's `time`: "4 songs · 5:40 · 2:15 left"; what is left is
 * said once it is less than all. A lane that loops says so instead; "≈" when a song's length is not known. `gone`: the ms
 * it has played since the state was read. Empty for a lane without songs, or from a server that does not say.
 */
function laneTime(lane, gone) {
  const t = lane && lane.time;
  const fg = lane && (lane.foreground || lane.suspended);
  const n = lane ? (lane.played || []).length + (fg && !fg.preview && !fg.once ? 1 : 0) + (lane.background && lane.background.clip ? 1 : 0) + (lane.waiting || []).length : 0;
  if (!t || !n) return '';
  const mmss = ms => { const s = Math.round(ms / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; };
  const left = t.left === null ? null : Math.max(0, t.left - (gone || 0));
  return [n === 1 ? tr('1 song') : tr('{n} songs', { n }), (t.about ? '≈ ' : '') + mmss(t.total),
    ...(left === null ? [tr('loops')] : left < t.total ? [tr('{time} left', { time: mmss(left) })] : [])].join(' · ');
}
/** Does what is left of the lane go down now? It plays for the arena, or is in the pause before its next song. */
const laneRuns = lane => lane.foreground ? !lane.foreground.paused && !lane.foreground.preview : typeof lane.delay === 'number';

/**
 * What to show instead of an empty page when the server has no channels (no default.toml, #47) or no lanes yet;
 * null when it has lanes. `channels` is the state's channel map.
 */
function setupNote(channels) {
  const chans = Object.values(channels || {});
  if (!chans.length) return tr('No buses set up — see default.toml on the server');
  if (!chans.some(c => c && Object.keys(c.layers || {}).length)) return tr('No shortcuts set up yet');
  return null;
}

// ---------- groups of lanes (#264) ----------

/**
 * The channels are groups of lanes: those in the same group take turns, groups play together. The first is the music's, the
 * second the sound effects'. Gives [{ch, name}] by their numbers; `channels`: the state's map.
 */
function groupsOf(channels) {
  return Object.keys(channels || {}).map(Number).sort((a, b) => a - b).map(ch => ({ ch, name: channels[ch].name && channels[ch].name !== `Channel ${ch}` ? channels[ch].name : tr('Bus {n}', { n: ch }) }));
}
/** Where a new sound effect goes (`ch-layer`): in the second group, 10 above the highest lane there. Null without one. */
function nextEffectAddr(channels) {
  const g = groupsOf(channels)[1];
  if (!g) return null;
  const layers = Object.keys(channels[g.ch].layers || {}).map(Number);
  return `${g.ch}-${Math.max(0, ...layers) + 10}`;
}
/** What a press of a lane plays: it goes past the songs whose files are gone (#217, RP-41). Null when nothing is cued. */
function nextUp(lane) {
  const all = [lane.background, ...(lane.waiting || [])].filter(e => e && e.clip);
  if (!all.length) return null;
  const i = all.findIndex(e => !e.missing);
  return { clip: all[i < 0 ? 0 : i].clip, label: i < 0 ? tr('Missing') : i ? tr('Skips {n} missing', { n: i }) : tr('Cued'), gone: i !== 0 };
}

// ---------- game types (#49) ----------

/**
 * The preview of a game type, from the server's `GAMETYPE CHECK` answer and the lanes now: the pads after (with
 * the look the file gives), the pads gone (their `ch-layer`), the songs not in the music folder, and whether the music must stop
 * first. `gt`: the file (parsed), `plan`: the answer.
 */
function gameTypePreview(gt, plan) {
  const after = (gt.lanes || []).map(l => ({ name: l.name, icon: l.icon || null, color: l.color || null }));
  // Gone: the pads the file does not have, and those it puts another pad in place of (another name).
  const gone = [...(plan.removed || []).map(r => r.lane), ...(plan.replaced || []).filter(r => r.was !== r.name).map(r => r.lane)];
  const names = Object.fromEntries((gt.lanes || []).map(l => [l.lane, l.name]));
  const missing = (plan.missing || []).map(m => `${names[m.lane] || m.lane}: ${m.title || m.clip}`);
  return { name: plan.name || gt.name, description: plan.description || gt.description || '', after, gone, missing, mustStop: (plan.playing || []).length > 0 };
}
/** What the list of the shipped game types has of one's names in a language; null for English, which is in the file. */
function gameTypeWords(entry, lang) { return (entry && lang !== 'en' && entry[lang]) || null; }
/** A shipped game type with its names in a language (#453), when the list has them. */
function gameTypeIn(gt, entry, lang) {
  const w = gameTypeWords(entry, lang);
  if (!w) return gt;
  const called = [...(w.automation || [])];
  return { ...gt, name: w.name, description: w.about, lanes: gt.lanes.map(l => ({ ...l, name: w.lanes[l.lane] || l.name })),
    ...(gt.automation ? { automation: gt.automation.map(a => a.name && called.length ? { ...a, name: called.shift() } : a) } : {}) };
}
/** A file name for a saved game type: its name in lower case, letters and digits, dashes between. */
function gameTypeFile(name) {
  const s = String(name || '').toLowerCase().normalize('NFKD').replace(/[\u0300-\u036f]/g, '').replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
  return (s || 'game-type') + '.json';
}
/** The reason in a refusal (`403 GAMETYPE ERROR lane 1-20 …`), in words for the operator. */
function refusalReason(r) {
  return String((r && r.text) || '').replace(/^\S+ (ERROR|FAILED) ?/, '');
}
/** The sound of a sound effect's lane: what it has cued, else the last it played, else what it plays. */
function laneSound(lane) {
  if (!lane) return null;
  if (lane.background && lane.background.clip) return lane.background.clip;
  const h = lane.played || [];   // newest first
  if (h.length) return h[0].clip;
  return lane.foreground ? lane.foreground.clip : null;
}

// The lane operations the screen uses that touch what a lane holds. Kept here, and only here, so changing how a
// lane takes songs (issue #36: QUEUE went, LOADBG adds to a lane) changes these and nothing else.
/** Add a song to a lane (cued if the lane has nothing cued, else after what is there). */
function addToLane(lane, clip) { return `LOADBG ${lane} ${quote(clip)}`; }
/** Take entry n off a lane: 1 is the cue, 2… wait behind it. */
function removeFromLane(lane, n) { return `CLEAR ${lane} ${n}`; }
/** Make a song the lane's cue in place of the one there (a sound effect's sound). */
function cueOnLane(lane, clip) { return `LOADBG ${lane} ${quote(clip)} REPLACE`; }

/**
 * The pads get 44 (what a finger hits) to 245 px a row, on a phone at least 84; when that does not fit they scroll. `h`: the column's height,
 * `rows`: how many rows of pads. Gives the grid's height, and whether the pads are low: icon and name on a line.
 */
const PAD_PHONE = 84, PAD_MIN = 44, PAD_MAX = 245, PAD_GAP = 12, PAD_LOW = 100, LOW_GAP = 8;
function padLayout(h, rows, phone = false) {
  const of = (row, gap = PAD_GAP) => rows * row + (rows - 1) * gap;
  const height = Math.max(phone ? of(PAD_PHONE) : of(PAD_MIN, LOW_GAP), Math.min(of(PAD_MAX), h));
  return { height, low: !phone && height < of(PAD_LOW) }; // low ones are closer together, too
}

// ---------- the Game sheet ----------

/** The Game sheet's default height: 5 event rows, 4 on windows under 800 px tall. */
function sheetDefaultHeight(winH) { return winH >= 800 ? 300 : 254; }

/** "Lastname, First" (as OVR writes coaches and officials) → "First Lastname". */
function personName(n) {
  const m = /^\s*([^,]+),\s*(.+?)\s*$/.exec(n || '');
  return m ? `${m[2]} ${m[1]}` : String(n || '').trim();
}

/**
 * A team's line-up in read-out order: goalies, line 1, 2, 3…, players without a line, coaches last. Within a line
 * the forwards come before the defence. Each row has a `key` for its read mark (a number, never a name).
 */
function readoutOrder(team) {
  if (!team) return [];
  const players = team.players || [];
  const groups = [];
  const g = players.filter(p => p.position === 'G');
  if (g.length) groups.push({ label: tr('GOALIES'), rows: g });
  const lines = [...new Set(players.filter(p => p.position !== 'G' && p.line != null).map(p => p.line))].sort((a, b) => a - b);
  const fwdFirst = (a, b) => (a.position === 'D') - (b.position === 'D');
  for (const l of lines) groups.push({ label: tr('LINE {n}', { n: l }), rows: players.filter(p => p.position !== 'G' && p.line === l).sort(fwdFirst) });
  const rest = players.filter(p => p.position !== 'G' && p.line == null);
  if (rest.length) groups.push({ label: tr('PLAYERS'), rows: rest.sort(fwdFirst) });
  const out = groups.map(x => ({ label: x.label, rows: x.rows.map(p => ({ key: `#${p.number}`, number: p.number, name: [p.first, p.last].filter(Boolean).join(' '), pos: p.position })) }));
  const c = team.coaches || [];
  if (c.length) out.push({ label: tr('COACHES'), rows: c.map((x, i) => ({ key: `c${i}`, number: null, name: personName(x.name), pos: x.role || '' })) });
  return out;
}

/**
 * A line-up tab's state: `ready` when OVR has it; else `missing` from 10 min before the start (start time known),
 * `pending` before that. `start`: the start in ms, or null.
 */
const MISSING_MS = 10 * 60000;
function lineupState(team, start, now) {
  if (team && ((team.players && team.players.length) || (team.coaches && team.coaches.length))) return 'ready';
  return start != null && start - now <= MISSING_MS ? 'missing' : 'pending';
}
/** A game's start today from the games list's "HH:MM", in ms. */
function startOf(hhmm, now) {
  const m = /^(\d{1,2}):(\d\d)$/.exec(hhmm || '');
  if (!m) return null;
  const d = new Date(now); d.setHours(+m[1], +m[2], 0, 0);
  return d.getTime();
}

// ---------- look ----------
/** A small stable hash of a string. */
function hash(s) { let h = 2166136261; for (const c of String(s || '')) { h ^= c.codePointAt(0); h = Math.imul(h, 16777619); } return h >>> 0; }
/** The now-playing waveform: n bar heights (18–90 %), the same for the same clip. */
function waveBars(clip, n) {
  let seed = hash(clip) % 233280;
  const rnd = () => (seed = (seed * 9301 + 49297) % 233280) / 233280;
  const out = [];
  for (let i = 0; i < n; i++) out.push(18 + Math.round(rnd() * 72 * (0.55 + 0.45 * Math.sin(i / 6) ** 2)));
  return out;
}

// ---------- the sound outputs: a channel's standby (#60) ----------
/**
 * What the screen says and offers about the channels' sound outputs (#58, #60). `channels` is the state's channel
 * map; each channel's `outputs` is [{output, name, state, muted, error}] (a server before #58 has none: then
 * nothing is offered). The first output of a channel is its main one, the others its standbys (default.toml's order).
 * - `lost`: a channel is not heard because its unmuted outputs are lost or missing. `to` is the first muted output
 *   that is `ok` (null: no standby, the usual lost banner); `cmds` unmute it first and then mute the lost ones, so a
 *   returning cable never makes the sound jump back by itself. Channels losing the same output switch together.
 * - `standby`: a channel is heard on a standby while its main output is muted. `back` is true once the main output
 *   is `ok` again; `cmds` unmute it first and then mute the standby. Never sent by the screen on its own.
 * Null for either when there is nothing to say.
 */
function standbyPlan(channels) {
  const lost = [], standby = [];
  for (const [c, ch] of Object.entries(channels || {}).sort((a, b) => a[0] - b[0])) {
    const outs = (ch && Array.isArray(ch.outputs)) ? ch.outputs : [];
    if (!outs.length) continue;
    const heard = outs.filter(o => !o.muted);
    const down = heard.filter(o => o.state === 'lost' || o.state === 'missing');
    if (!heard.some(o => o.state === 'ok') && down.length) {
      const to = outs.find(o => o.muted && o.state === 'ok') || null;
      lost.push({ c, from: down[0], to, cmds: to ? [`MIXER ${c} OUTPUT ${to.output} MUTE OFF`, ...down.map(o => `MIXER ${c} OUTPUT ${o.output} MUTE ON`)] : [] });
    } else if (outs.length > 1 && outs[0].muted && heard.some(o => o.state === 'ok')) {
      const main = outs[0], on = heard.find(o => o.state === 'ok');
      const back = main.state === 'ok';
      standby.push({ c, main, on, back, cmds: back ? [`MIXER ${c} OUTPUT ${main.output} MUTE OFF`, ...heard.map(o => `MIXER ${c} OUTPUT ${o.output} MUTE ON`)] : [] });
    }
  }
  let L = null, B = null;
  if (lost.length) {
    // The first lost output that has a standby, else the first lost one; every channel losing the same output goes too.
    const first = lost.find(x => x.to) || lost[0];
    const same = lost.filter(x => x.from.name === first.from.name && x.to);
    L = { from: first.from.name, state: first.from.state, error: first.from.error, to: first.to ? first.to.name : null, cmds: same.flatMap(x => x.cmds) };
  }
  if (standby.length) {
    const first = standby.find(x => x.back) || standby[0];
    const same = standby.filter(x => x.main.name === first.main.name && x.back === first.back);
    B = { main: first.main.name, mainState: first.main.state, on: first.on.name, back: first.back, cmds: same.flatMap(x => x.cmds) };
  }
  return { lost: L, standby: B };
}

/** A cover's address as the first layer of a `background:`; nothing when it is not an address that may stand there. */
function coverLayer(url) {
  return /^(https:\/\/[\w.\-/%?=&~:+,]+|data:image\/(jpeg|png);base64,[\w+/=]+)$/.test(url || '') ? `url("${url}") center/cover,` : '';
}

if (typeof module !== 'undefined') {
  module.exports = { feedOf, feedText, split, quote, Framer, anyDucked, announceCommands, stopCommands, padCommand, newGameCommand, resendsItself, stopNowCommands,
    tr, languageOf, setLanguage, told, toldRefusal, stoppableLanes, stopOrder, groupsOf, nextUp, nextEffectAddr, gameTypePreview, gameTypeFile, gameTypeWords, gameTypeIn, refusalReason, laneSound, addToLane, removeFromLane, cueOnLane, padLayout, sheetDefaultHeight, personName, readoutOrder,
    lineupState, startOf, waveBars, setupNote, laneTime, laneRuns, standbyPlan, teamsCommand, handsOver, handOverOf, coverLayer };
}
if (typeof document === 'undefined') { /* loaded by the unit test */ } else begin();

async function begin() {
  const lang = languageOf(localStorage.getItem('rinkdj.lang'), navigator.languages);
  if (lang !== 'en') {
    // the network may be away just now (#382): a few times, and then in English
    const read = async f => {
      for (let i = 0; i < 10; i++) {
        try { const r = await fetch(`lang/${f}.${lang}.json`); return r.ok ? await r.json() : null; } catch { await new Promise(r => setTimeout(r, 1000)); }
      }
      return null;
    };
    const [words, engine] = await Promise.all([read('web'), read('engine')]);
    if (words) {
      setLanguage(lang, words, engine);
      document.documentElement.lang = lang;
      // the texts of the page itself; what is drawn later goes through tr()
      const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      while (walk.nextNode()) {
        const n = walk.currentNode, text = n.data.trim().replace(/\s+/g, ' ');
        if (text && words[text]) n.data = n.data.replace(/^(\s*)[^]*?(\s*)$/, (all, a, b) => (/^[.,]/.test(words[text]) ? '' : a) + words[text] + b);
      }
      for (const a of ['title', 'placeholder', 'aria-label']) for (const e of document.querySelectorAll(`[${a}]`)) e.setAttribute(a, tr(e.getAttribute(a)));
    }
  }
  main();
}


function main() {
  // the names people see, from names.js
  for (const e of document.querySelectorAll('[data-name]')) {
    if (e.tagName === 'META') e.content = NAMES[e.dataset.name]; else e.textContent = NAMES[e.dataset.name];
  }
  // ---------- state, from the server only ----------
  const S = {
    up: false,
    channels: {},          // channel → {duck, layers: {n: lane}, output}
    match: {},             // MATCH INFO object, merged with MATCHINFO events
    alerts: [],            // what the scripts tell, each with when it was heard of
    matchAt: Date.now(),   // when the match's clock was last given
    ovr: {},               // {on, game, polling, connected, last_update}: the server's OVR connection (#40)
    events: new Map(),     // id → MATCH event, kept in the order given
    seen: new Map(),       // id → assist count first seen, for "ASSIST ADDED"
    leaving: {},           // "1-60" → { clip, until }: a stopped song that still fades out
    from: {},              // "1-60" → when a song told of before it begins does
    pos: {},               // "1-60" → {pos, at, length, running}
    duck: {},              // channel → the DUCK level last given in a MIXER event (INFO gives the level mid-fade)
    clips: [],             // [{clip, length}] from CLS
    clipLen: {},           // clip → length (ms)
    tracks: Object.create(null), // the Spotify songs known: clip → {title, artist, length, art}
    games: null,           // the day's games (MATCH GAMES), for the game's start time
    roster: null,          // MATCH ROSTER, or null before OVR has the line-up
    rosterAt: 0,           // when the line-up was read last
  };
  let sheet = null;
  try { sheet = JSON.parse(localStorage.getItem('rinkdj.sheet') || 'null'); } catch (e) { /* the default */ }
  const local = {
    sheet: sheet && ['open', 'collapsed', 'max'].includes(sheet.mode) ? sheet : { mode: innerWidth < 600 ? 'collapsed' : 'open', h: null },   // the Game sheet's size
    tab: localStorage.getItem('rinkdj.sheetTab') || 'events',
    badge: 0,              // events that came while the Events tab was not shown
    view: 'game',          // game or setup
    page: 'gametype',      // the Setup page shown
    skin: localStorage.getItem('rinkdj.skin') || 'dark',
    duck: +(localStorage.getItem('rinkdj.duck') || 20),
    lane: localStorage.getItem('rinkdj.songLane') || '1-60',
    standby: localStorage.getItem('rinkdj.standby') === 'auto' ? 'auto' : 'ask',   // #60: when the sound is lost, ask or switch at once
    filter: '',
    armed: 0,              // New game: when the first press was (a second within 4 s starts it)
    edit: null,            // the score being corrected: {home, away}, or null when the editor is closed
  };
  S.session = null;        // {name, modified}: the session loaded or saved last
  const $ = id => document.getElementById(id);
  const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  // The screen's HELLO name, the same over reconnects and reloads (the server remembers its replies by it, so a
  // resend runs once). Kept per browser; a second tab of the same browser takes NAME-2, so they don't take over
  // each other's connection.
  let NAME = localStorage.getItem('rinkdj.name');
  if (!NAME) { NAME = 'web-' + Math.random().toString(36).slice(2, 8); localStorage.setItem('rinkdj.name', NAME); }
  async function claimName() {
    if (typeof BroadcastChannel === 'undefined') return;
    const bc = new BroadcastChannel('rinkdj.names'), base = NAME, taken = new Set();
    let mine = null;
    bc.onmessage = e => {
      if (e.data.ask && e.data.ask === mine) bc.postMessage({ have: mine });
      if (e.data.have) taken.add(e.data.have);
    };
    for (let i = 1; ; i++) {
      const n = i === 1 ? base : `${base}-${i}`;
      bc.postMessage({ ask: n });
      await new Promise(r => setTimeout(r, 150));
      if (!taken.has(n)) { mine = NAME = n; return; }
    }
  }
  // A screen on another computer is paired once: the server's token, under the name it was paired with.
  let paired = null;
  try { paired = JSON.parse(localStorage.getItem('rinkdj.pairing') || 'null'); } catch (e) { /* none */ }
  let access = null;   // full, readonly or none, as HELLO said
  let pairing = false; // the pairing view is up: the connection is fine, the screen just may not act yet

  // ---------- connection ----------
  // A PING every 2 s. Nothing heard for 4 s (a PONG 2 s late), or no connection within 4 s: the connection is
  // dropped, "Offline — reconnecting" shows, and the screen connects again, says HELLO and SUBSCRIBEs again.
  const AWAY_MS = 10000, PING_MS = 2000, SILENT_MS = 4000, OPEN_MS = 4000, LATE_MS = 3000;
  let ws = null, backoff = 500, reqN = 0, refreshTimer = null, heard = 0, opened = 0, wasUp = false, retry = null, lost = Date.now();
  let gone = Date.now();   // since when the box is not there (#404); 0 while it is
  let moving = null;   // the Wi-Fi the box was sent to from here, until it is found again
  const pending = new Map();
  const ND = new Map();       // button key → {id, cmd, at}: a press whose reply did not come
  const resend = [];          // {id, cmd, at}: idempotent commands to send again after a reconnect
  // REQ ids new for each page load: the server remembers a screen's replies by its name for 60 s, so after a
  // reload "w1" would get the old page's reply.
  const REQ = 'w' + Math.random().toString(36).slice(2, 8) + '-';
  const framer = new Framer(onReply, onEvent);

  function connect() {
    retry = null;
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    const sock = ws = new WebSocket(`${proto}://${location.host}/ovcp`);
    framer.buf = ''; framer.want = null;
    opened = Date.now(); heard = 0;
    sock.onopen = () => {
      heard = Date.now();
      start();
    };
    sock.onmessage = e => { if (sock === ws) { heard = Date.now(); framer.feed(e.data); } };
    sock.onclose = () => { if (sock === ws) drop(); };
  }

  /** The connection is gone (closed, or silent): forget it, tell the operator, connect again. */
  function drop() {
    const sock = ws;
    ws = null;
    if (sock) { sock.onopen = sock.onmessage = sock.onclose = null; try { sock.close(); } catch (e) { /* gone */ } }
    S.up = false;
    for (const p of pending.values()) p.rej(new Error('disconnected'));
    pending.clear();
    render();
    if (!lost) lost = Date.now();
    if (!gone) gone = lost;
    if (!retry) { retry = setTimeout(connect, backoff); backoff = Math.min(backoff * 2, 4000); }
  }

  setInterval(() => {
    if (!ws) return;
    if (ws.readyState === 1 && heard) {
      const t = performance.now();
      send('PING').then(() => { $('lat').textContent = `${Math.round(performance.now() - t)} ms`; }).catch(() => {});
    }
  }, PING_MS);
  setInterval(() => {
    if (!ws) return;
    if (ws.readyState !== 1 && Date.now() - opened > OPEN_MS) drop();
    else if (ws.readyState === 1 && heard && Date.now() - heard > SILENT_MS) drop();
  }, 250);

  /** Say who this screen is; a screen the server does not know from another computer pairs first. */
  async function start() {
    try {
      const h = await send(`HELLO 0.1 ${quote(paired ? paired.name : NAME)}` + (paired ? ` TOKEN ${paired.token}` : ''));
      // The server forgot this screen (UNPAIR): pair again.
      if (h.code === 503) { forgetLocally(); return showPair(); }
      access = 'full';
      try { access = JSON.parse(h.line).access || 'full'; } catch (e) { /* an older server */ }
      if (access === 'none') return showPair();
      $('pairview').hidden = true;
      const st = await send('SUBSCRIBE');
      S.duck = {};
      // The state as the server has it now, nothing kept from before: the game may have changed meanwhile.
      resetMatch();
      if (st.line) applyState(told(JSON.parse(st.line)));
      if (LANG !== 'en') send('MESSAGES IDS').catch(() => {});   // refusals with their message's ID; an older server refuses, and goes on in words
      await loadLog();
      loadRoster(); loadGames(); loadClips(); loadTracks();
      pairing = false;
      S.up = true; wasUp = true; backoff = 500; lost = 0; gone = 0; moving = null;
      render();
      for (const r of resend.splice(0)) if (Date.now() - r.at < REMEMBER_MS) send(r.cmd, r.id).catch(() => {});
    } catch (e) { console.warn('OVCP: start failed', e); drop(); }
  }

  // ---------- pairing (setup: shown only on a screen the server does not know yet) ----------
  function showPair() {
    backoff = 500;
    pairing = true; render();   // the connection stays and keeps its PING; no "Offline" banner over the pairing view
    const v = $('pairview');
    if (v.hidden) {
      v.hidden = false;
      $('pairerr').textContent = '';
      $('pairgo').disabled = false;
      $('pin').value = '';
      $('pin').focus();
    }
  }
  function forgetLocally() { paired = null; localStorage.removeItem('rinkdj.pairing'); }
  $('pin').oninput = e => { e.target.value = e.target.value.replace(/\D/g, '').slice(0, 6); };
  $('pairform').onsubmit = async e => {
    e.preventDefault();
    const pin = $('pin').value, name = $('pairname').value.trim();
    const err = $('pairerr');
    if (!/^\d{6}$/.test(pin)) { err.textContent = tr('The PIN has 6 digits.'); return; }
    if (!name) { err.textContent = tr('Give this screen a name, such as "Bench tablet".'); return; }
    $('pairgo').disabled = true;
    try {
      const r = await send(`PAIR ${pin} ${quote(name)}${$('pairro').checked ? ' READONLY' : ''}`);
      if (r.code === 201) {
        const p = JSON.parse(r.line);
        paired = { name: p.name, token: p.token };
        localStorage.setItem('rinkdj.pairing', JSON.stringify(paired));
        err.textContent = '';
        await start();
      } else if (r.code === 503) err.textContent = tr('Too many wrong PINs. Wait for the next PIN on the {product} computer (at most 5 minutes).', NAMES);
      else err.textContent = tr('Wrong PIN. It changes every 5 minutes and after each pairing: check the {product} computer.', NAMES);
    } catch (x) { err.textContent = tr('Not connected to {product}. Trying again…', NAMES); }
    $('pairgo').disabled = false;
  };

  $('lookagain').onclick = () => {
    clearTimeout(retry); retry = null; backoff = 500; lost = Date.now();
    if (ws) drop(); else connect();
    render();
  };
  setInterval(() => { if (!S.up) render(); }, 1000);

  // ---------- a tablet that stays on (#148) ----------
  // Browsers keep a screen on only for a page on HTTPS (or on this computer); else say once what to set by hand.
  if (matchMedia('(pointer:coarse)').matches) {
    if ('wakeLock' in navigator) {
      const hold = () => { if (document.visibilityState === 'visible') navigator.wakeLock.request('screen').catch(() => {}); };
      document.addEventListener('visibilitychange', hold); hold();
    } else if (!localStorage.getItem('rinkdj.awake')) $('awake').hidden = false;
    $('awakeok').onclick = () => { localStorage.setItem('rinkdj.awake', '1'); $('awake').hidden = true; };
  }
  // Safari's pinch, which touch-action does not always stop
  document.addEventListener('gesturestart', e => e.preventDefault());

  // The corner menu: pair another screen (its PIN), forget this one.
  $('menubtn').onclick = () => {
    const m = $('menu');
    m.hidden = !m.hidden;
    $('pinout').hidden = true;
    $('forget').hidden = !paired;
    $('pairother').hidden = access !== 'full';
  };
  // the browser's own first, and then each in its own name, so that who chose the wrong one finds back (#434)
  const chosen = localStorage.getItem('rinkdj.lang'), own = LANGS[languageOf(null, navigator.languages)];
  $('langs').innerHTML = [['', tr('As this device ({language})', { language: own })], ...Object.entries(LANGS)]
    .map(([l, name]) => `<option value="${l}"${l === (chosen in LANGS ? chosen : '') ? ' selected' : ''}>${name}</option>`).join('');
  $('langs').onchange = e => {
    const l = e.target.value;
    if (l) localStorage.setItem('rinkdj.lang', l);
    else localStorage.removeItem('rinkdj.lang');
    location.reload();   // the music does not notice: the server plays it
  };
  $('pairother').onclick = async () => {
    const out = $('pinout');
    out.hidden = false;
    out.textContent = tr('Asking {product}…', NAMES);
    try {
      const r = await send('PAIR');
      const p = r.code === 201 ? JSON.parse(r.line) : null;
      const mins = p ? Math.max(1, Math.ceil(p.seconds / 60)) : 0;
      out.innerHTML = !p ? tr('Only a paired screen can show the PIN.')
        : p.pin ? `${tr('Type this PIN on the new screen')}<b>${esc(p.pin)}</b>${tr('Good for {n} min, and for one screen.', { n: mins })}`
          : tr('Pairing is closed after wrong PINs. A new PIN in {n} min.', { n: mins });
    } catch (x) { out.textContent = tr('Not connected.'); }
  };
  $('forget').onclick = async () => {
    if (!paired) return;
    try { await send(`UNPAIR ${quote(paired.name)}`); } catch (x) { /* forgotten here anyway */ }
    forgetLocally();
    location.reload();
  };
  document.addEventListener('click', e => { if (!e.target.closest('.corner')) $('menu').hidden = true; });

  /** Send a command with a REQ id (a new one, or `id` again for a resend); resolves with the reply (ok or not),
   * rejects when the connection drops. */
  function send(cmd, id) {
    return new Promise((res, rej) => {
      if (!ws || ws.readyState !== 1) return rej(new Error('not connected'));
      id = id || REQ + (++reqN);
      pending.set(id, { res, rej, cmd });
      ws.send(`REQ ${id} ${cmd}\r\n`);
    });
  }

  /**
   * A press: send it, and say so when the server refuses. With `key` (the button's data-key), a reply not here
   * within 3 s marks that button "not delivered"; pressing it again resends with the same REQ id (within the
   * server's 60 s), so if the first did arrive it does not run twice. Music commands are never resent by
   * themselves (see resendsItself).
   */
  async function act(cmd, what, key, wait = LATE_MS) {
    const old = key && ND.get(key);
    const again = old && old.cmd === cmd && Date.now() - old.at < REMEMBER_MS;
    const id = again ? old.id : REQ + (++reqN);
    const at = again ? old.at : Date.now();
    if (key) { ND.delete(key); render(); }
    const late = () => {
      if (key) { ND.set(key, { id, cmd, at }); render(); } else toast(tr('{what}: not delivered', { what: what || cmd }));
      if (resendsItself(cmd) && !resend.some(r => r.id === id)) resend.push({ id, cmd, at });
    };
    const t = setTimeout(late, wait);
    try {
      const r = await send(cmd, id);
      clearTimeout(t);
      if (key && ND.get(key)?.id === id) { ND.delete(key); render(); }
      if (r.code === 503) { toast(access === 'readonly' ? tr('This screen is view only') : tr('Not allowed: this screen is not paired')); return r; }
      if (!r.ok) toast(r.code === 404 && cmd.startsWith('PLAY') ? tr(cueGone(cmd) ? '{what}: its song is not in the music folder' : '{what}: nothing cued', { what }) : `${what || cmd}: ${refusalReason(r) || `${r.code} ${r.text}`}`);
      return r;
    } catch (e) { clearTimeout(t); late(); return null; }
  }

  function onReply(r) {
    if (r.req && resend.length) { const i = resend.findIndex(x => x.id === r.req); if (i >= 0) resend.splice(i, 1); }
    const p = r.req && pending.get(r.req);
    if (!p) return;
    pending.delete(r.req);
    p.res(toldRefusal(r));
  }

  async function loadLog() {
    const r = await send('MATCH LOG');
    if (!r.ok) return;
    const list = [];
    for (const l of r.list) { try { list.push(JSON.parse(l)); } catch (e) { /* skip */ } }
    setEvents(list);
  }

  /** The line-up of the game followed (404 before OVR has it). */
  async function loadRoster() {
    const game = S.ovr.game;
    if (!game) { S.roster = null; return; }
    try {
      const r = await send('MATCH ROSTER');
      if (game !== S.ovr.game) return;
      S.roster = r.code === 201 && r.line ? JSON.parse(r.line) : null;
      S.rosterAt = Date.now();
      render();
    } catch (e) { /* the next try */ }
  }
  /** The day's games, once per game followed: the start time for "Puck drop" and the line-up tabs. */
  let gamesFor = null;
  async function loadGames() {
    if (!S.ovr.game || gamesFor === S.ovr.game) return;
    gamesFor = S.ovr.game;
    try {
      const r = await send('MATCH GAMES');
      if (r.code === 201 && r.line) { S.games = JSON.parse(r.line); render(); } else gamesFor = null;
    } catch (e) { gamesFor = null; }
  }
  /** The library (CLS): lengths for the pads, sfx/ for Setup, the Media drawer. */
  async function loadClips() {
    try {
      const r = await send('CLS');
      if (!r.ok) return;
      S.clips = r.list.map(l => split(l) || []).filter(p => p.length).map(p => ({ clip: p[0], length: +p[1] || 0 }));
      S.clipLen = Object.fromEntries(S.clips.map(c => [c.clip, c.length]));
      render();
    } catch (e) { /* the next try */ }
  }
  /** The Spotify songs the server knows: their titles and covers (none, or refused: a server without Spotify). */
  async function loadTracks() {
    try {
      const r = await send('STREAMING TRACKS');
      if (!r.ok) return;
      S.tracks = Object.create(null);
      for (const l of r.list) { try { const t = JSON.parse(l); S.tracks[t.clip] = t; } catch (e) { /* skip */ } }
      coverRev++;
      render();
    } catch (e) { /* the next try */ }
  }
  /** The game followed changed: its line-up and start time are read again. */
  let lastGame = undefined;
  function gameChanged() {
    if (S.ovr.game === lastGame) return;
    lastGame = S.ovr.game;
    S.roster = null; S.rosterAt = 0; local.badge = 0;
    if (S.up) { loadRoster(); loadGames(); }
  }

  function setEvents(list) {
    S.events = new Map();
    for (const e of list) if (!e.removed) { S.events.set(e.id, e); if (!S.seen.has(e.id)) S.seen.set(e.id, assists(e)); }
  }
  // what the sport calls it (#454, #455)
  const periodWord = (sport, n) => sport === 'handball' ? tr('Half {n}', { n }) : sport === 'basketball' ? tr('Quarter {n}', { n }) : tr('Period {n}', { n });
  const assists = e => (e.details && Array.isArray(e.details.assists)) ? e.details.assists.length : 0;

  function applyState(st) {
    if ('network' in st) S.network = st.network;
    if ('sport' in st || 'points' in st) S.sport = st.sport || '';   // the whole state: without a sport, there is none (#441)
    if (st.channels) {
      S.stated = true;
      S.channels = st.channels;
      for (const [c, d] of Object.entries(S.duck)) if (S.channels[c]) S.channels[c].duck = d;
      const now = Date.now();
      S.readAt = now;
      S.pos = {};
      for (const [c, ch] of Object.entries(S.channels)) {
        for (const [l, lane] of Object.entries(ch.layers || {})) {
          const fg = lane.foreground || lane.suspended;
          // one told of a moment before it begins (`in`) stands still until then
          if (fg) S.pos[`${c}-${l}`] = { pos: fg.position || 0, at: Math.max(now + (fg.in || 0), S.from[`${c}-${l}`] || 0), length: fg.length || 0, running: !!lane.foreground && !lane.foreground.paused };
        }
      }
    }
    if (st.match) applyMatch(st.match, true);
    if ('session' in st) {   // the whole state
      S.session = st.session;
      S.alerts = (st.alerts || []).map(a => ({ ...a, at: Date.now() }));
    }
    if (st.warning && st.warning !== warned) warn(st.warning); // from before this screen came; not one that was closed here
  }
  /** What the server warns of in plain words (#218) stays until it is pressed. */
  let warned = null;
  function warn(text) { const el = $('warning'); el.textContent = text; el.hidden = false; }
  $('warning').onclick = () => { warned = $('warning').textContent; $('warning').hidden = true; };

  /** Forget everything of the game followed: events, teams, score, clock, penalties, read marks, OVR's link. */
  function resetMatch() {
    S.match = {};
    S.matchAt = Date.now();
    S.ovr = {};
    S.events = new Map();
    S.seen = new Map();
    endHold();           // a 3 s undo in progress was for the old game
    local.edit = null;   // a score correction was for the old game
  }

  function applyMatch(m, full) {
    S.match = full ? { ...m } : { ...S.match, ...m };
    if ('clock' in m) S.matchAt = Date.now();
    // OVR's link: in the match as an object, or as fields of the match.
    const o = (m.ovr && typeof m.ovr === 'object') ? m.ovr : m;
    for (const k of ['on', 'game', 'polling', 'connected', 'last_update']) if (k in o) S.ovr[k] = o[k];
    if (!('connected' in o) && typeof m.ovr === 'boolean') S.ovr.connected = m.ovr;
    if (!('last_update' in o) && 'updated' in m) S.ovr.last_update = m.updated;
    if (Array.isArray(m.events)) setEvents(m.events);
    gameChanged();
  }

  function onEvent(name, b) {
    b = told(b);
    if (name === 'PLAY' || name === 'RESUME') S.from[b.layer] = Date.now() + (b.in || 0);   // the lanes are read again below
    if (name === 'END') {   // stopped, but heard until it has faded out: its shortcut shows it as long (#266)
      if (b.fade > 0) { S.leaving[b.layer] = { clip: b.clip, until: Date.now() + b.fade }; setTimeout(render, b.fade + 20); }
      else delete S.leaving[b.layer];
    }
    if (name === 'HUSH') {   // what still fades is silent sooner than it said (#280)
      for (const l of Object.values(S.leaving)) l.until = Math.min(l.until, Date.now() + b.fade);
      setTimeout(render, b.fade + 20);
      return;
    }
    switch (name) {
      case 'TIME': {
        const p = S.pos[b.layer] || (S.pos[b.layer] = { length: 0 });
        p.pos = b.position; p.at = Date.now(); p.running = true;
        return;   // the tick draws it
      }
      case 'MATCH': {
        if (b.removed) S.events.delete(b.id);
        else {
          // A new event while the Events tab is not in view: a count on the tab.
          if (!S.events.has(b.id) && (local.tab !== 'events' || local.sheet.mode === 'collapsed')) local.badge++;
          if (!S.seen.has(b.id)) S.seen.set(b.id, assists(b));
          S.events.set(b.id, { ...S.events.get(b.id), ...b });
        }
        renderOvr(true);
        render();
        return;
      }
      case 'MATCHINFO': applyMatch(b, false); if (local.edit && !editing) local.edit = scoreDraft(); render(); return;
      case 'NETWORK': S.network = { wifi: b.wifi, own: b.own, venue: b.venue, address: b.address, error: b.error }; if (b.error) toast(sentence(b.error)); render(); return;
      case 'MATCHFORMATS': S.match.formats = b.formats; render(); return;
      case 'GAMETYPE': S.sport = b.sport || ''; render(); return;
      case 'SESSION': S.session = { name: b.name, modified: b.modified }; return;
      case 'STATE': S.duck = {}; applyState(b); render(); return;   // after a new game or a session loaded
      // Another game is followed: drop the old one, take the new one's whole state.
      case 'MATCHGAME': resetMatch(); applyMatch(b, true); renderOvr(true); render(); return;
      case 'OVR': for (const k of ['on', 'game', 'polling', 'connected', 'last_update']) if (k in b) S.ovr[k] = b[k]; gameChanged(); render(); return;
      case 'WARNING': warn(b.message); return;
      case 'ALERT':   // new, changed or over (#414)
        S.alerts = S.alerts.filter(a => a.id !== b.id);
        if (b.over) shut.delete(b.id); else S.alerts.push({ ...b, at: Date.now() });
        drawAlerts();
        return;
      case 'AUTOMATION': case 'AUTOMATIONLOG': case 'AUTOMATIONSCRIPTS': return;   // nothing of them is shown here
      case 'MEDIA': forgetCovers(b.added || []); loadClips(); loadTracks(); refresh(); return;
      case 'OUTPUT': {
        const ch = S.channels[b.channel];
        if (ch) { ch.output = { state: b.output, error: b.error }; if (Array.isArray(b.outputs)) ch.outputs = b.outputs; }
        render();
        return;
      }
      case 'MIXER': {
        const ch = S.channels[b.channel];
        if (b.property === 'DUCK' && b.layer === undefined) { S.duck[b.channel] = b.level; if (ch) ch.duck = b.level; render(); }
        else refresh();
        return;
      }
      default: refresh();   // PLAY, LOADBG, WAITING, END, SUSPEND, RESUME, PAUSE, LANE, …: read the lanes again
    }
  }

  /** Many events come at once (an END, a LOADBG, a WAITING): read the state once after them. */
  function refresh() {
    clearTimeout(refreshTimer);
    refreshTimer = setTimeout(async () => {
      try {
        const r = await send('INFO');
        if (r.ok && r.line) { const st = told(JSON.parse(r.line)); applyState({ channels: st.channels }); render(); }
      } catch (e) { /* reconnect reads it all */ }
    }, 40);
  }

  // ---------- helpers ----------
  const mmss = ms => { const s = Math.max(0, Math.round(ms / 1000)); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; };
  const secs = t => { if (!t) return null; const m = /^(\d+):(\d\d)$/.exec(t); return m ? +m[1] * 60 + +m[2] : null; };
  const hhmm = ms => { const d = new Date(ms); return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`; };
  const title = clip => {
    if (!clip) return '';
    if (S.tracks[clip] && S.tracks[clip].title) return S.tracks[clip].title;
    const base = clip.replace(/^spotify:.*/, tr('Spotify track')).replace(/^venue:.*/, tr('A venue\'s song')).split('/').pop().replace(/\.[a-z0-9]{2,4}$/i, '').replace(/[-_]+/g, ' ').trim();
    return base.replace(/(^|\s)(\p{Ll})/gu, (m, a, c) => a + c.toUpperCase());
  };
  const teamCode = t => (t && typeof t === 'object') ? (t.code || t.name || '') : (t || '');
  const teamName = t => (t && typeof t === 'object') ? (t.name || t.code || '') : (t || '');
  const scoreOf = m => {
    const s = m.score;
    if (Array.isArray(s)) return [s[0], s[1]];
    if (s && typeof s === 'object') return [s.home, s.away];
    return [0, 0];
  };
  const posNow = a => {
    const p = S.pos[a];
    if (!p) return 0;
    return p.pos + (p.running ? Math.max(0, Date.now() - p.at) : 0);
  };
  const lenOf = (a, clip) => S.pos[a]?.length || (clip && S.clipLen[clip]) || 0;
  function lanes() {
    const out = [];
    for (const [c, ch] of Object.entries(S.channels)) {
      for (const [l, lane] of Object.entries(ch.layers || {})) out.push({ addr: `${c}-${l}`, ch: +c, layer: +l, lane });
    }
    return out.sort((a, b) => a.ch - b.ch || b.layer - a.layer);
  }
  /** The lanes of every group but the first, the music's. */
  const effectLanes = () => { const music = (groupsOf(S.channels)[0] || {}).ch; return lanes().filter(x => x.ch !== music); };
  function laneView(x) {
    const { lane } = x;
    if (lane.foreground && !lane.foreground.paused) return { st: 'playing', clip: lane.foreground.clip, label: tr('Playing') };
    if (lane.foreground && lane.foreground.paused) return { st: 'suspended', clip: lane.foreground.clip, label: tr('Paused') };
    if (lane.suspended) return { st: 'suspended', clip: lane.suspended.clip, label: tr('Covered') };
    if (lane.coming) return { st: 'coming', clip: lane.coming, label: tr('Loading …') }; // a Spotify song, until it sounds (#418)
    const next = nextUp(lane);
    if (next) return { st: 'cued', ...next };
    return { st: 'empty', clip: null, label: '' };
  }
  /** Is the song that `PLAY ch-layer` starts gone from the music folder (its 404 is not "nothing cued")? */
  const cueGone = cmd => { const [c, l] = (cmd.split(' ')[1] || '').split('-'), lane = S.channels[c]?.layers?.[l]; return !!(lane && nextUp(lane)?.gone); };
  const played = (lane, clip) => !!clip && (lane.played || []).some(h => h.clip === clip);
  let toastT;
  function toast(t) { const el = $('toast'); el.textContent = t; el.classList.add('on'); clearTimeout(toastT); toastT = setTimeout(() => el.classList.remove('on'), 2600); }

  // ---------- pictograms, cover art, team crests ----------
  const ICONS = {
    ingame: '<circle cx="9" cy="8" r="3.2"/><path d="M3.5 19c.6-3.2 2.8-5 5.5-5s4.9 1.8 5.5 5"/><circle cx="16.5" cy="9" r="2.6"/><path d="M16 14c2.4 0 4 1.5 4.5 4.3"/>',
    tracks: '<path d="M9 18V6l11-2v12"/><circle cx="6.5" cy="18" r="2.5"/><circle cx="17.5" cy="16" r="2.5"/>',
    setup: '<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>',
    mic: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/>',
    puck: '<ellipse cx="12" cy="9" rx="7" ry="3"/><path d="M5 9v4c0 1.7 3.1 3 7 3s7-1.3 7-3V9"/><path d="M14 4l6-1"/>',
    net: '<path d="M4 19V6h16v13M4 10h16M4 14h16M9 6v13M15 6v13"/>',
    pause: '<path d="M9 5v14M15 5v14"/>',
    whistle: '<path d="M3 10h9a5 5 0 1 1-5 5"/><circle cx="12" cy="15" r="1.4"/><path d="M8 10V7h4"/>',
    bolt: '<path d="M13 2 5 14h6l-1 8 8-12h-6l1-8Z"/>',
    burst: '<circle cx="12" cy="12" r="3.5"/><path d="M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1"/>',
    horn: '<path d="M3 10v4h3l9 5V5L6 10H3Z"/><path d="M18 9a4 4 0 0 1 0 6M20.5 6.5a8 8 0 0 1 0 11"/>',
    drum: '<ellipse cx="12" cy="9" rx="8" ry="3"/><path d="M4 9v7c0 1.7 3.6 3 8 3s8-1.3 8-3V9M6 4l5 4M18 4l-5 4"/>',
    bell: '<path d="M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15Z"/><path d="M10 20.5a2 2 0 0 0 4 0"/>',
    loop: '<path d="M20 11a8 8 0 0 0-14.3-4.6L4 8M4 4v4h4M4 13a8 8 0 0 0 14.3 4.6L20 16M20 20v-4h-4"/>',
    trophy: '<path d="M8 4h8v5a4 4 0 0 1-8 0V4ZM8 6H5a3 3 0 0 0 3 4M16 6h3a3 3 0 0 1-3 4M12 13v4M8.5 20h7M10 17h4"/>',
    swap: '<path d="M4 8h14l-3-3M20 16H6l3 3"/>',
    flag: '<path d="M5 21V4M5 4h11l-2 4 2 4H5"/>',
    star: '<path d="m12 3 2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1-4.4-4.3 6.1-.9Z"/>',
    handover: '<path d="M3 17c6 0 6-9 12-9h5M17 5l3 3-3 3M3 8c3 0 4.5 1.5 5.5 3"/>',
    beat: '<path d="M4 9v6M8 5v14M12 9v6M16 5v14M20 9v6"/>',
    clock: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7v5l3.5 2"/>',
  };
  // The icon names a game type uses (ovcp/src/gametype.rs ICONS) that are drawn with another pictogram.
  ICONS.music = ICONS.tracks; ICONS.crowd = ICONS.ingame;
  /** A pictogram: a built-in name, or SVG path data (a lane's icon from a game type; the server lets nothing else through). */
  const svg = (k, w = 22, extra = '') => `<svg width="${w}" height="${w}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" ${extra}>${
    ICONS[k] || (/^[Mm][MmLlHhVvCcSsQqTtAaZz0-9.,+\-eE ]*$/.test(k || '') ? `<path d="${esc(k)}"/>` : ICONS.tracks)}</svg>`;
  /** A lane's pictogram and colour: the lane's own (#49), else picked by its name. */
  const lookOf = lane => { const [ic, col] = padIcon(lane.name); return [lane.icon || ic, lane.color || col]; };
  /** A pad's pictogram and colour, by the lane's name. */
  function padIcon(name) {
    const n = (name || '').toLowerCase();
    if (/horn/.test(n)) return ['horn', /air/.test(n) ? 'var(--yellow)' : 'var(--home)'];
    if (/away/.test(n)) return ['net', 'var(--acc)'];
    if (/goal|mål/.test(n)) return ['puck', 'var(--home)'];
    if (/pause|break|paus/.test(n)) return ['pause', 'var(--violet)'];
    if (/penalt|utvisning/.test(n)) return ['whistle', 'var(--pink)'];
    if (/power/.test(n)) return ['bolt', 'var(--yellow)'];
    if (/crowd|sfx|publik/.test(n)) return ['burst', 'var(--coral)'];
    if (/interm|warm|period/.test(n)) return ['loop', 'var(--ok)'];
    if (/drum|clap|trum/.test(n)) return ['drum', 'var(--acc)'];
    if (/cheer|chant|fans/.test(n)) return ['ingame', 'var(--coral)'];
    if (/buzz|bell|klock/.test(n)) return ['bell', 'var(--pink)'];
    if (/siren/.test(n)) return ['loop', 'var(--ok)'];
    if (/whistle|vissl/.test(n)) return ['whistle', 'var(--pink)'];
    return ['tracks', 'var(--violet)'];
  }
  // The songs' own covers (#83): a file's comes from the server (`THUMBNAIL`), asked for once when it is first shown and one
  // at a time, so that a press never waits behind pictures; a Spotify song's is an address in `STREAMING TRACKS`.
  const covers = new Map();   // file → its picture's address; '' while asked for, and when it has none
  const coverQueue = [];
  let coverBusy = false, coverRev = 0;
  function coverOf(clip) {
    if (S.tracks[clip]) return S.tracks[clip].art;
    if (!covers.has(clip) && S.up && clip in S.clipLen) { covers.set(clip, ''); coverQueue.push(clip); nextCover(); }
    return covers.get(clip);
  }
  async function nextCover() {
    if (coverBusy || !coverQueue.length) return;
    coverBusy = true;
    const clip = coverQueue.shift();
    try {
      const r = await send(`THUMBNAIL RETRIEVE ${quote(clip)}`);
      const url = r.code === 201 && await smallCover(r.line);
      if (url) { covers.set(clip, url); coverRev++; render(); }
    } catch (e) { covers.delete(clip); /* the connection went: asked for again when it is back */ }
    coverBusy = false;
    nextCover();
  }
  /** A picture in base64, made no larger than it is shown (84 px, on a sharp screen); null when it is no picture. */
  function smallCover(b64) {
    return new Promise(res => {
      const img = new Image();
      img.onerror = () => res(null);
      img.onload = () => {
        const side = Math.min(img.width, img.height), to = Math.min(side, 252), c = document.createElement('canvas');
        c.width = c.height = to;
        c.getContext('2d').drawImage(img, (img.width - side) / 2, (img.height - side) / 2, side, side, 0, 0, to, to);
        res(c.toDataURL('image/jpeg', .85));
      };
      img.src = `data:${b64.startsWith('/9j/') ? 'image/jpeg' : 'image/png'};base64,${b64}`;
    });
  }
  /** The media folder changed: those files, and the ones without a cover, are asked for again. */
  function forgetCovers(changed) {
    for (const [clip, url] of covers) if ((!url && !coverQueue.includes(clip)) || changed.includes(clip)) covers.delete(clip);
  }
  /** A song's cover: its own over a made-up one, the same every time, which shows when there is none or it does not load. */
  function art(clip) {
    const h = hash(clip), a = h % 360, b = (a + 40 + (h >> 9) % 140) % 360, x = 20 + (h >> 3) % 60, y = 15 + (h >> 6) % 50;
    return `background:${coverLayer(coverOf(clip))}radial-gradient(30px 26px at ${x}% ${y}%,hsl(${a} 90% 85%),transparent 70%),radial-gradient(60px 46px at ${100 - x}% ${100 - y / 2}%,hsl(${b} 60% 45%),transparent 70%),linear-gradient(${h % 180}deg,hsl(${a} 45% 22%),hsl(${b} 40% 10%))`;
  }
  /** A team's crest: the server has no logos, so a shield (home) or a badge (away) in a colour of its own. */
  function crest(code, away) {
    const h = hash(code) % 360, ch = esc((code || '?').charAt(0));
    const shape = away ? '<circle cx="22" cy="22" r="20"' : '<path d="M22 2 39 8v13c0 10-7.5 17-17 21C12.5 38 5 31 5 21V8Z"';
    return `<svg class="logo" viewBox="0 0 44 44">${shape} fill="hsl(${h} 50% 30%)" stroke="hsl(${h} 55% 72%)" stroke-width="2"/>
      <text x="22" y="28" text-anchor="middle" font-size="17" font-weight="700" fill="#f3f7f8" font-family="Barlow,sans-serif">${ch}</text></svg>`;
  }
  for (const b of document.querySelectorAll('#nav [data-icon]')) b.insertAdjacentHTML('afterbegin', svg(b.dataset.icon, 24));

  // ---------- drawing ----------
  // Redraws never replace what a finger may be on (#12): lists are updated in place, element by element, keyed by
  // the pad, event or line-up row they show, so a tap that spans a redraw still lands on the same element (and the
  // elements inside pads, rows and buttons take no pointer events, see style.css).
  const keyOf = el => el.dataset && (el.dataset.key || el.dataset.id || el.dataset.lu) || null;
  function syncAttrs(el, n) {
    for (const a of [...el.attributes]) if (!n.hasAttribute(a.name)) el.removeAttribute(a.name);
    for (const a of n.attributes) if (el.getAttribute(a.name) !== a.value) el.setAttribute(a.name, a.value);
  }
  function morphChildren(parent, src) {
    const keyed = new Map();
    for (const c of parent.children) { const k = keyOf(c); if (k) keyed.set(k, c); }
    let cur = parent.firstChild;
    for (const n of [...src.childNodes]) {
      const k = n.nodeType === 1 ? keyOf(n) : null;
      let el = n;
      if (k && keyed.get(k)?.tagName === n.tagName) { el = keyed.get(k); keyed.delete(k); syncAttrs(el, n); morphChildren(el, n); }
      else if (!k && cur && cur.nodeType === n.nodeType && (n.nodeType !== 1 || (cur.tagName === n.tagName && !keyOf(cur)))) {
        el = cur;
        if (n.nodeType === 1) { syncAttrs(el, n); morphChildren(el, n); } else if (el.nodeValue !== n.nodeValue) el.nodeValue = n.nodeValue;
      }
      if (el === cur) cur = cur.nextSibling; else parent.insertBefore(el, cur);
    }
    while (cur) { const next = cur.nextSibling; cur.remove(); cur = next; }
  }
  /** Set an element's content to `html`, keeping the elements that stay. */
  function morph(parent, html) {
    const t = document.createElement('template');
    t.innerHTML = html;
    morphChildren(parent, t.content);
  }

  let frame = 0;
  function render() { if (!frame) frame = requestAnimationFrame(() => { frame = 0; draw(); }); }

  function draw() {
    document.body.classList.toggle('light', local.skin === 'light');
    document.body.dataset.sport = S.sport || '';
    // not found for a while: say what to look at, and look again on a press (#148)
    const since = mmss(gone ? Date.now() - gone : 0);
    const away = !S.up && !pairing && lost > 0 && (moving !== null || Date.now() - lost > AWAY_MS);
    $('away').hidden = !away;
    $('awaytxt').textContent = moving ? tr('The box moves to the Wi-Fi "{name}". Join that network here too, then look again.', { name: moving }) : tr('The box has not been found for {time}. Is it on, and is this screen on its network?', { time: since });
    $('down').hidden = S.up || pairing || away;
    document.body.classList.toggle('offline', !S.up);
    $('down').textContent = wasUp ? tr('Offline — reconnecting… The box has been gone for {time}. The screen shows what it last knew.', { time: since }) : tr('Connecting to {product}… The screen shows what it last knew.', NAMES);
    const conn = $('conn');
    conn.textContent = S.up ? tr('Connected') : wasUp ? tr('Offline') : tr('Connecting…');
    conn.className = 'conn' + (S.up ? ' ok' : '');
    const setup = local.view === 'setup';
    $('play').hidden = setup; $('setup').hidden = !setup;
    $('nav-game').classList.toggle('on', !setup && $('drawer').hidden);
    $('nav-setup').classList.toggle('on', setup && $('drawer').hidden);
    drawSound();
    const note = S.up && S.stated ? setupNote(S.channels) : null;
    $('nosetup').hidden = !note;
    // A server with channels and no pads: one button loads the standard game type (#49).
    const nsHtml = note && Object.keys(S.channels).length ? `${esc(note)}<button class="btnx" data-loadstd>${tr('Load the standard game type')}</button>` : esc(note || '');
    if (note && $('nosetup').dataset.k !== nsHtml) { $('nosetup').innerHTML = nsHtml; $('nosetup').dataset.k = nsHtml; }
    drawPads();
    drawAnn();
    drawOver();
    drawEdit();
    drawSheet();
    if (setup) drawSetup();
    if (!$('drawer').hidden) drawDrawer();
    layout();
    tick();
    const nd = [...ND.keys()];
    for (const el of document.querySelectorAll('[data-key]')) {
      const k = el.dataset.key;
      el.classList.toggle('undelivered', nd.some(x => x === k || x.startsWith(k + '#')));
    }
  }

  // The sound outputs (#60): the lost banner offers the standby (or switches at once, as set in Setup › Screen); on
  // standby a calm banner says so and, once the main output is back, offers switching back. Never back by itself.
  let soundKey = '';
  const autoAt = new Map();   // "Switch at once": each mute sent, and when (not sent again for 5 s)
  function drawSound() {
    let bad = null, any = null;
    for (const [c, ch] of Object.entries(S.channels)) {
      const o = ch.output; if (!o) continue;
      any = any || o.state;
      if ((o.state === 'missing' || o.state === 'lost') && !bad) bad = { c, ...o };
    }
    const plan = standbyPlan(S.channels);
    const L = plan.lost, B = plan.standby;
    if (S.up && L && L.to && local.standby === 'auto') autoSwitch(L);
    let cls = '', html = '';
    if (L && L.to) {
      cls = 'sound';
      html = `<span>${tr(L.state === 'lost' ? 'Sound lost on {from} — switch to {to}?' : 'Sound not found: {from} — switch to {to}?', { from: esc(L.from), to: esc(L.to) })}</span><button class="btnx" data-standby="switch" data-key="standby">${tr('Switch to standby')}</button>`;
    } else if (bad) {
      cls = 'sound';
      html = esc((bad.state === 'lost' ? tr('Sound output lost') : tr('No sound output found')) + (bad.error ? ` — ${bad.error}` : ` — ${tr('trying again')}`));
    } else if (B) {
      cls = 'standby';
      html = B.back
        ? `<span>${tr('Sound on standby: {on}. {main} is back.', { on: esc(B.on), main: esc(B.main) })}</span><button class="btnx" data-standby="back" data-key="standby-back">${tr('Switch back to {name}', { name: esc(B.main) })}</button>`
        : `<span>${tr('Sound on standby: {on}', { on: esc(B.on) })} (${esc(B.main)} ${B.mainState === 'lost' ? tr('lost') : B.mainState === 'missing' ? tr('not found') : B.mainState})</span>`;
    }
    const el = $('sound');
    el.hidden = !cls || !S.up;
    if (cls + html !== soundKey) { el.className = 'banner ' + cls; el.innerHTML = html; soundKey = cls + html; }
    const ss = $('soundstate');
    ss.textContent = bad ? (bad.state === 'lost' ? tr('Lost') : tr('Missing')) : B ? tr('Standby') : any === 'ok' ? tr('Online') : any === 'off' ? tr('Off') : '–';
    ss.className = bad ? 'bad' : B ? 'warn' : any === 'ok' ? 'ok' : 'mute';
  }
  /** "Switch at once": send each mute of the switch once (again after 5 s if it did not take). The channels'
   * OUTPUT events come one by one, so a later draw may see more of them: only the mutes not sent yet go. */
  function autoSwitch(L) {
    const now = Date.now();
    const cmds = L.cmds.filter(c => !(now - (autoAt.get(c) || 0) < 5000));
    if (!cmds.length) return;
    for (const c of cmds) autoAt.set(c, now);
    sendAll(cmds, tr('Switch to standby')).then(ok => { if (ok) toast(tr('Sound lost on {from} — switched to {to}', L)); });
  }
  /** Send the switch's commands in order (the standby is unmuted before the lost output is muted). */
  async function sendAll(cmds, what, key) {
    for (const cmd of cmds) { const r = await act(cmd, what, key); if (!r || !r.ok) return false; }
    return true;
  }
  $('sound').addEventListener('click', e => {
    const b = e.target.closest('[data-standby]');
    if (!b) return;
    const plan = standbyPlan(S.channels);
    const x = b.dataset.standby === 'back' ? plan.standby : plan.lost;
    if (x && x.cmds.length) sendAll(x.cmds, b.textContent, b.dataset.key);
  });

  function padHtml(x, wide, now) {
    const real = laneView(x), out = S.leaving[x.addr], name = x.lane.name || tr('Shortcut');
    const v = out && out.until > Date.now() && !x.lane.foreground ? { st: 'playing', clip: out.clip, label: tr('Playing') } : real;
    // what it goes over to (#220), and the one the song that plays goes over to: made ready, not heard yet
    const over = handOverOf(x.addr, S.channels), next = now.can && now.to === x.addr && v.st !== 'playing';
    const goes = over ? `<span class="then" title="${esc(over.says)}">${svg('handover', 16)}<i>${esc(over.name)}</i>${over.onBeat ? svg('beat', 14) : ''}</span>` : '';
    const [ic, col] = lookOf(x.lane);
    const label = next && !v.gone ? `<span class="st nx">${tr('NEXT')}</span>` : v.st === 'playing' || v.st === 'suspended' ? `<span class="st pl" data-left="${x.addr}" data-lbl="${v.label.toUpperCase()}" data-bare>${v.label.toUpperCase()}</span>` : v.st === 'cued' || v.st === 'coming' ? `<span class="st ${v.gone ? 'gone' : ''}">${v.label.toUpperCase()}</span>` : '';
    const cover = v.clip ? `<span class="cover pa ${v.st === 'cued' && played(x.lane, v.clip) ? 'played' : ''}" style="${esc(art(v.clip))}"></span>` : '';
    return `<button class="card pad ${wide ? 'wide' : ''} ${v.st}" data-play="${x.addr}" data-st="${real.st}" data-key="pad:${x.addr}" title="${real.st === 'playing' ? tr('Tap to stop') : ''}">
      <span class="fill"></span><span class="ptop"><span class="ic" style="color:${col}">${svg(ic, 30)}</span>${label}${cover}</span>
      <b>${esc(name)}</b><span class="tr">${esc(v.clip ? title(v.clip) : tr('Nothing cued'))}</span>${goes}</button>`;
  }

  let padsKey = '';
  function drawPads() {
    const all = lanes(), over = handsOver(S.channels);
    const html = all.map((x, i) => padHtml(x, i === 0, over)).join('');
    // Drawn only when something changed, so a press in progress is not lost.
    if (html !== padsKey) { morph($('pads'), html); padsKey = html; }
    // A pad marked "not delivered" whose tap would now send something else: its state changed (the press did
    // land, its reply was lost, or another screen acted), so the mark goes.
    for (const x of all) {
      const nd = ND.get(`pad:${x.addr}`);
      if (nd && nd.cmd !== padCommand(laneView(x).st, x.addr)) ND.delete(`pad:${x.addr}`);
    }
  }

  /** How many pads there are in a row: 4, 3 on a tablet upright, 2 on a phone (style.css). */
  function padsAcross() { return getComputedStyle($('pads')).gridTemplateColumns.split(' ').length; }

  /** The pads' height (see padLayout). */
  function layout() {
    if (local.view === 'setup') return;
    const col = $('padcol'), n = lanes().length;
    const rows = Math.max(1, Math.ceil((n + 1) / padsAcross()));
    const L = padLayout(col.clientHeight, rows, innerWidth < 600);
    const pads = $('pads');
    pads.style.gridTemplateRows = `repeat(${rows},minmax(0,1fr))`;
    pads.style.height = L.height + 'px';
    pads.classList.toggle('low', L.low);
    // Announce is never taller than the pads; the slider and the stops sit right under it.
    $('ann').style.maxHeight = Math.max(110, Math.min(col.clientHeight, L.height)) + 'px';
  }

  /** Hand over (#220): gray without one, else to which lane and how. */
  function drawOver() {
    const h = handsOver(S.channels), el = $('over');
    if (ND.has('over') && ND.get('over').cmd !== `PLAY ${h.addr} THEN`) ND.delete('over');
    el.disabled = !h.can;
    const html = `<b>${svg(h.onBeat ? 'beat' : 'handover', 23)}${tr('Hand over')}</b><span>${esc(h.says)}</span>`;
    if (el.dataset.html !== html) { el.innerHTML = html; el.dataset.html = html; }
  }

  function drawAnn() {
    const on = anyDucked(S.channels);
    const duck = Math.min(1, ...Object.values(S.channels).map(c => c.duck ?? 1));
    const a = $('ann');
    a.classList.toggle('on', on);
    const html = svg('mic', 46, 'stroke-width="1.6"') + (on ? `<b>${tr('Announcing')}</b><span>${tr('Music at {n}%. Tap to bring it back', { n: Math.round(duck * 100) })}</span>` : `<b>${tr('Announce')}</b><span>${tr('Lowers music to {n}%', { n: local.duck })}</span>`);
    if (a.dataset.html !== html) { a.innerHTML = html; a.dataset.html = html; }
    $('duck').value = local.duck;
    $('duckpct').textContent = local.duck + '%';
  }

  /** The game's start (ms) from the day's games list, or null. */
  const gameOf = () => (S.games || []).find(x => x.id === S.ovr.game);
  const gameStart = () => { const g = gameOf(); return g ? startOf(g.time, Date.now()) : null; };

  // ---------- the alerts (#414): the soonest over first; a press closes one on this screen alone ----------
  const shut = new Set();
  function drawAlerts() {
    const now = Date.now(), el = $('alerts');
    const of = v => typeof v === 'object' && v ? v[LANG] || v.en : v;
    const all = S.alerts.map(a => ({ ...a, ms: a.left === undefined ? 0 : a.left - (now - a.at) }))
      .filter(a => !shut.has(a.id) && (a.left === undefined || a.ms > 0)).sort((a, b) => a.ms - b.ms).slice(0, 2);
    const html = all.map(a => `<button data-alert="${esc(a.id)}" aria-label="${tr('Close')}">${svg('bell')}${a.left === undefined ? '' : '<i></i>'}<span>${esc(of(a.text))}</span><u>✕</u></button>`).join('');
    el.hidden = !html;
    if (drawAlerts.was !== html) el.innerHTML = drawAlerts.was = html;   // only the time changes by the second: a press on it is not lost
    const times = el.querySelectorAll('i');
    all.filter(a => a.left !== undefined).forEach((a, i) => { times[i].textContent = mmss(Math.ceil(a.ms / 1000) * 1000); });
  }
  $('alerts').onclick = e => { const b = e.target.closest('[data-alert]'); if (b) { shut.add(b.dataset.alert); drawAlerts(); } };

  function drawScore() {
    const m = S.match;
    const [h, a] = scoreOf(m);
    const home = teamCode(m.home) || tr('HOME'), away = teamCode(m.away) || tr('AWAY');
    // The game clock is the total time (mm:ss); shown within the period.
    let clock = m.clock || '––:––';
    const per = m.period;
    let c = secs(m.clock);
    if (c !== null) {
      // a clock that is said to run goes on here, to the end of the period (#414)
      const left = secs(m.left), more = Math.floor((Date.now() - S.matchAt) / 1000);
      if (m.running === true) c += left === null ? more : Math.min(more, left);
      const f = m.format || { periods: 3, length: '20:00' }, len = secs(f.length);
      const start = per === 'OT' ? f.periods * len : (typeof per === 'number' && per > 1 ? (per - 1) * len : 0);
      clock = mmss((c - (c >= start ? start : 0)) * 1000);
    }
    // Where it comes from, marked when OVR has not answered; and the match data's own score when it is another one.
    const feed = feedOf(m, S.ovr, 'gametime');
    const src = `<small class="src${feed.adapter === 'ovr' && feed.state !== 'ok' ? ' late' : ''}">${feedText(feed)}</small>`;
    const rec = m.mismatch && m.matchdata && m.matchdata.score;
    const other = rec ? `<small class="rec">${tr('OVR has {score}', { score: `${rec.home}–${rec.away}` })}</small>` : '';
    const st = gameStart();
    const pre = !m.final && !per && !m.clock && st != null;
    const perTxt = m.final ? tr('Final') : per === 'OT' ? tr('Overtime') : per ? periodWord(S.sport, per) : tr('Not started');
    // Running penalties, counted down here between updates.
    const gone = m.running === false ? 0 : (Date.now() - S.matchAt) / 1000;
    const now = secs(m.clock);
    const pens = { home: [], away: [] };
    for (const p of (m.penalties || [])) {
      const end = secs(p.end);
      let left = end !== null && now !== null ? end - now : (p.minutes || 2) * 60;
      left -= gone;
      if (left <= 0) continue;
      (pens[p.side] || pens.home).push(`<span class="pen">${p.number ? '#' + esc(p.number) : tr('Bench')} · ${mmss(left * 1000)}</span>`);
    }
    const pp = side => (pens[side].length < pens[side === 'home' ? 'away' : 'home'].length) ? `<span class="pen pp">${tr('POWER PLAY')}</span>` : '';
    const clk = pre ? `<small>${tr('Puck drop')}</small><span class="pre">${hhmm(st)}</span>${other}` : `<small>${perTxt} · ${src}</small><span>${esc(clock)}</span>${other}`;
    const html = `<div class="side2 l">${pp('home')}${pens.home.join('')}</div>
      <span class="t">${esc(home)}</span>${crest(home, false)}<span class="n">${h ?? 0}</span>
      <div class="clk">${clk}</div>
      <span class="n">${a ?? 0}</span>${crest(away, true)}<span class="t">${esc(away)}</span>
      <div class="side2">${pens.away.join('')}${pp('away')}</div>`;
    if (html !== lastScore) { morph($('score'), html); lastScore = html; }   // only when it changed, so a tap is not lost
    const d = new Date();
    $('today').textContent = LANG === 'en' ? `${d.toLocaleDateString('en-US', { weekday: 'short' })} ${d.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })}, ${hhmm(d)}`
      : `${d.toLocaleDateString(LANG, { weekday: 'short', day: 'numeric', month: 'short' })}, ${hhmm(d)}`;
  }
  let lastScore = '';

  /** Now playing: the top lane with a song playing or paused, and its Pause or Resume (never a toggle: the
   * button sends what it says, so two screens pressing at once agree). Drawn in place, so a press is not lost. */
  let waveKey = '', coverKey = '';
  function drawNow() {
    const all = lanes();
    const top = all.find(x => x.lane.foreground && !x.lane.foreground.paused) || all.find(x => x.lane.foreground);
    const pz = $('pz'), wave = $('wave');
    const n = Math.max(20, Math.floor(wave.clientWidth / 13));
    const clip = top ? top.lane.foreground.clip : '';
    if (coverKey !== clip + coverRev) { coverKey = clip + coverRev; $('npcover').setAttribute('style', clip ? art(clip) : ''); }
    if (waveKey !== clip + n) {
      waveKey = clip + n;
      wave.innerHTML = waveBars(clip || 'idle', n).map(h => `<i style="height:${h}%"></i>`).join('') + '<span class="ph"></span>';
    }
    wave.classList.toggle('idle', !top);
    $('npcover').className = 'cover' + (top ? '' : ' idle');
    const ph = wave.querySelector('.ph');
    if (!top) {
      $('nptitle').className = 'idle'; $('nptitle').textContent = tr('Nothing playing');
      $('nplane').textContent = ''; $('nptm').textContent = '';
      ph.hidden = true;
      for (const i of wave.querySelectorAll('i.p')) i.classList.remove('p');
      pz.hidden = true;
      return;
    }
    const fg = top.lane.foreground;
    const pos = posNow(top.addr), len = fg.length || lenOf(top.addr, fg.clip);
    const f = len ? Math.min(1, pos / len) : 0;
    $('nptitle').className = '';
    $('nptitle').textContent = title(fg.clip);
    $('nplane').textContent = (top.lane.name || '') + (fg.paused ? ` · ${tr('Paused')}` : '');
    $('nptm').textContent = `${mmss(pos)} / ${mmss(len)}`;
    const bars = wave.querySelectorAll('i');
    bars.forEach((b, i) => b.classList.toggle('p', (i + 0.5) / bars.length < f));
    ph.hidden = false; ph.style.left = `calc(${f * 100}% - 1px)`;
    pz.hidden = false;
    pz.textContent = fg.paused ? '▶ ' + tr('Resume') : '❚❚ ' + tr('Pause');
    pz.dataset.cmd = `${fg.paused ? 'RESUME' : 'PAUSE'} ${top.addr}`;
  }

  // ---------- the score by hand (always; while OVR feeds it, until its next report, #191) ----------
  let editing = 0;   // corrections sent and not answered yet
  const scoreDraft = () => { const [h, a] = scoreOf(S.match); return { home: h ?? 0, away: a ?? 0 }; };
  function drawEdit() {
    const el = $('scoreedit');
    el.hidden = !local.edit;
    if (!local.edit) return;
    const byOvr = feedOf(S.match, S.ovr, 'gametime').adapter === 'ovr';
    const m = S.match, row = side => `<div class="er"><span>${esc(teamCode(m[side]) || tr(side.toUpperCase()))}</span>
      <button class="pm" data-edit="${side}:-1" data-key="score:${side}:-">−</button><b>${local.edit[side]}</b><button class="pm" data-edit="${side}:1" data-key="score:${side}:+">+</button></div>`;
    el.innerHTML = `${byOvr ? `<p>${tr('The score comes from OVR: a change here holds until its next report.')}<br><button class="btn" data-edit="byhand">${tr('Keep it by hand')}</button></p>` : ''}${row('home')}${row('away')}${byOvr ? '' : `<button class="btn" data-edit="clock">${tr(m.running ? 'Stop the clock' : 'Start the clock')}</button>`}<button class="btn" data-edit="close">${tr('Done')}</button>`;
  }

  // ---------- New game: two presses ----------
  const ARM_MS = 4000;
  function drawNewGame() {
    const b = $('newgame'), armed = Date.now() - local.armed < ARM_MS;
    b.classList.toggle('armed', armed);
    const html = armed ? `${tr('Press again')}<small>${tr('New game: 0–0')}</small>` : tr('New game');
    if (b.innerHTML !== html) b.innerHTML = html;
  }

  /** What changes by the second: clocks, progress, "updated N s ago". */
  function tick() {
    drawScore();
    drawNow();
    drawAlerts();
    drawNewGame();
    drawLaneTime();
    for (const el of document.querySelectorAll('[data-left]')) {
      const a = el.dataset.left;
      const p = S.pos[a], pos = posNow(a), len = p ? p.length : 0;
      const pad = el.closest('.pad'), fill = pad && pad.querySelector('.fill');
      const st = el.dataset.lbl || 'PLAYING';
      el.textContent = len && !('bare' in el.dataset) ? `${st} · ${mmss(len - pos)}` : st; // a pad says no time (#163)
      if (fill && pad.classList.contains('playing') && len) fill.style.width = Math.min(100, pos / len * 100) + '%';
    }
    drawSheetHead();
  }

  // ---------- the Game sheet ----------
  /** Is the Game sheet shown: every screen follows the server, which has the match data from OVR or not (#40, #191). */
  const sheetOn = () => feedOf(S.match, S.ovr, 'matchdata').adapter === 'ovr';
  function sheetHeight() {
    const max = Math.max(170, $('stage').clientHeight - 230);
    return Math.max(170, Math.min(max, local.sheet.h || sheetDefaultHeight(innerHeight)));
  }
  function drawSheet() {
    const dock = $('dock');
    const show = sheetOn() && local.view !== 'setup';
    dock.hidden = !show;
    if (!show) return;
    const mode = local.sheet.mode;
    dock.className = 'dock ' + mode;
    dock.style.height = mode === 'open' ? sheetHeight() + 'px' : '';
    for (const b of dock.querySelectorAll('.wb')) b.classList.toggle('on', b.dataset.size === mode);
    const tab = mode === 'collapsed' ? null : local.tab;
    if (tab === 'events') local.badge = 0;
    for (const t of dock.querySelectorAll('.tab')) t.classList.toggle('on', t.dataset.tab === tab);
    $('tabhome').textContent = teamCode(S.match.home);
    $('tabaway').textContent = teamCode(S.match.away);
    const b = $('badge'); b.hidden = !local.badge; b.textContent = local.badge;
    const st = gameStart(), now = Date.now();
    for (const side of ['home', 'away']) {
      const t = dock.querySelector(`.tab[data-tab="${side}"] .dot`);
      t.hidden = lineupState(S.roster && S.roster[side], st, now) === 'ready' || !!S.match.period;
    }
    $('pane-events').hidden = tab !== 'events';
    if (tab === 'events') renderOvr(false);
    $('pane-lu').hidden = !tab || tab === 'events';
    if (tab && tab !== 'events') drawLineup(tab);
  }

  function drawSheetHead() {
    const o = S.ovr, el = $('sheetlive');
    if (!el || $('dock').hidden) return;
    let cls = 'live', txt;
    const st = gameStart(), now = Date.now();
    const pending = !S.match.period && !S.match.final && ['home', 'away'].some(s => lineupState(S.roster && S.roster[s], st, now) !== 'ready');
    const feed = feedOf(S.match, o, 'matchdata');
    let updated = '';
    if (o.last_update) {
      const ago = Math.max(0, Math.round((now - new Date(o.last_update.replace(' ', 'T'))) / 1000));
      if (!isNaN(ago)) updated = ' · ' + tr('updated {time} ago', { time: ago < 120 ? ago + ' s' : Math.round(ago / 60) + ' min' });
    }
    if (!o.game) { cls = 'live wait'; txt = tr('No game chosen'); }
    else if (feed.state === 'stale') { cls = 'live wait'; txt = feedText(feed) + updated; }
    else if (feed.state !== 'ok') { cls = 'live wait'; txt = feedText(feed); }
    else if (pending) { cls = 'live wait'; txt = tr('Live · line-ups pending'); }
    else {
      txt = tr('Live') + updated;
    }
    el.className = cls; el.textContent = txt;
    const unread = [...S.events.values()].filter(e => !e.read).length;
    $('unread').textContent = tr('{n} not read', { n: unread });
  }

  const TYPES = { goal: tr('GOAL'), penalty: tr('PENALTY'), timeout: tr('TIMEOUT'), gk_in: tr('GK IN'), gk_out: tr('GK OUT'), other: tr('OTHER') };
  const player = p => p ? `#${esc(p.number)} ${esc([p.first, p.last].filter(Boolean).join(' '))}` : '';

  function rowHtml(e, next) {
    const d = e.details || {};
    let who = '';
    if (e.type === 'goal') {
      who = player(d.scorer);
      if (d.assists && d.assists.length) who += ` <em>${tr('ass')} ${d.assists.map(player).join(', ')}</em>`;
      if (d.situation && d.situation !== 'EQ') who += `<span class="tag">${esc(d.situation)}</span>`;
    } else if (e.type === 'penalty') {
      who = (d.player ? player(d.player) : tr('Team penalty')) + ` <em>${esc([d.penalty || (d.minutes ? d.minutes + ' min' : ''), d.reason].filter(Boolean).join(', '))}</em>`;
    } else if (d.player) who = player(d.player);
    else if (e.type === 'other' && d.text) who = `<em>${esc(d.text)}</em>`;
    if (e.changed) {
      const added = e.type === 'goal' && assists(e) > (S.seen.get(e.id) ?? assists(e));
      who += `<span class="tag ch">${added ? tr('ASSIST ADDED') : tr('CHANGED')}</span>`;
    }
    const cls = ['row', e.read ? 'read' : '', next ? 'next' : ''].join(' ');
    return `<div class="${cls}" data-id="${esc(e.id)}"><span>${esc(e.clock || '')}</span><span class="ty">${TYPES[e.type] || esc(String(e.type).toUpperCase())}</span><span>${esc(e.team || '')}</span><span class="who">${who}</span></div>`;
  }

  let lastCount = 0, rowsKey = '';
  function renderOvr(scroll) {
    const rows = $('rows');
    const list = [...S.events.values()];
    const atBottom = rows.scrollTop + rows.clientHeight >= rows.scrollHeight - 8;
    const first = list.find(e => !e.read);
    const html = list.length ? list.map(e => rowHtml(e, e === first)).join('')
      : `<div class="empty-rows">${S.ovr.game ? tr('No events yet.') : tr('Pick a game in Setup › Game time and match data to follow its events.')}</div>`;
    if (html !== rowsKey) { morph(rows, html); rowsKey = html; }
    if ((scroll && atBottom) || list.length !== lastCount) rows.scrollTop = rows.scrollHeight;
    lastCount = list.length;
    drawSheetHead();
  }

  // Line-up read marks are this screen's own (the server marks events only), kept per game by number, never by name.
  const luKey = () => `rinkdj.lu.${S.ovr.game || ''}`;
  let luRead = new Set(), luGame = null;
  function luMarks() {
    if (luGame !== (S.ovr.game || null)) {
      luGame = S.ovr.game || null;
      try { luRead = new Set(JSON.parse(localStorage.getItem(luKey()) || '[]')); } catch (e) { luRead = new Set(); }
    }
    return luRead;
  }
  function luMark(key, read) {
    const m = luMarks();
    if (read) m.add(key); else m.delete(key);
    localStorage.setItem(luKey(), JSON.stringify([...m]));
    render();
  }

  function luGroups(tab) {
    if (tab === 'officials') {
      const r = S.roster || {}, out = [];
      if ((r.referees || []).length) out.push({ label: tr('REFEREES'), rows: r.referees.map((n, i) => ({ key: `r${i}`, number: null, name: personName(n), pos: tr('Referee') })) });
      if ((r.linesmen || []).length) out.push({ label: tr('LINESMEN'), rows: r.linesmen.map((n, i) => ({ key: `l${i}`, number: null, name: personName(n), pos: tr('Linesman') })) });
      return out;
    }
    return readoutOrder(S.roster && S.roster[tab]);
  }

  let luKeyHtml = '';
  function drawLineup(tab) {
    const pane = $('pane-lu'), st = gameStart(), now = Date.now();
    const groups = luGroups(tab), marks = luMarks();
    const checked = S.rosterAt ? tr('Line-up from OVR · checked {time}', { time: hhmm(S.rosterAt) }) : tr('Line-up from OVR');
    const drop = st != null ? tr('Puck drop {time}', { time: hhmm(st) }) : '';
    let html;
    if (!groups.length) {
      const team = tab === 'officials' ? null : S.roster && S.roster[tab];
      const state = tab === 'officials' ? 'pending' : lineupState(team, st, now);
      const code = teamCode(S.match[tab]), name = teamName(S.match[tab]) || (tab === 'home' ? tr('The home team') : tr('The away team'));
      if (state === 'missing') {
        const mins = Math.ceil((st - now) / 60000);
        html = `<div class="msg miss"><b><span class="k">${esc(code)}</span>${tr('Line-up still missing')}${mins > 0 ? ' · ' + tr('{n} min to start', { n: mins }) : ''}</b>
          <p>${tr(/s$/i.test(name) ? '{team} have not published the line-up in OVR yet.' : '{team} has not published the line-up in OVR yet.', { team: esc(name) })} ${tr('Both coaches sign it before puck drop; it shows here as soon as OVR has it.')}</p></div>`;
      } else {
        html = `<div class="msg"><b>${tr('Line-up not published yet')}${st != null ? ' · ' + tr('game starts {time}', { time: hhmm(st) }) : ''}</b>
          <p>${tr(tab === 'officials' ? 'The referees and linesmen show here when OVR has them.' : 'The players and coaches show here when OVR has them.')}</p></div>`;
      }
      html += `<div class="foot2"><span>${checked}</span><span>${drop}</span></div>`;
    } else {
      const all = groups.flatMap(g => g.rows);
      const next = all.find(r => !marks.has(`${tab}:${r.key}`));
      const rowsOf = g => `<div class="grp">${esc(g.label)}</div>` + g.rows.map(r => {
        const k = `${tab}:${r.key}`;
        return `<div class="row lrow ${marks.has(k) ? 'read' : ''} ${r === next ? 'next' : ''}" data-lu="${esc(k)}"><span>${r.number != null ? '#' + esc(r.number) : ''}</span><span class="nm">${esc(r.name)}</span><span class="pos">${esc(r.pos)}</span></div>`;
      }).join('');
      // Maximized: two columns, split where the rows are about even.
      let cols = [groups];
      if (local.sheet.mode === 'max' && groups.length > 1) {
        let best = 1, half = (all.length + groups.length) / 2, acc = 0, diff = Infinity;
        for (let i = 0; i < groups.length - 1; i++) { acc += groups[i].rows.length + 1; if (Math.abs(acc - half) < diff) { diff = Math.abs(acc - half); best = i + 1; } }
        cols = [groups.slice(0, best), groups.slice(best)];
      }
      const unread = all.filter(r => !marks.has(`${tab}:${r.key}`)).length;
      html = `<div class="lu" style="--cols:${cols.length}">${cols.map(c => `<div class="col">${c.map(rowsOf).join('')}</div>`).join('')}</div>
        <div class="foot2"><span>${tr('Click a row when it has been read out · hold 3 s to undo.')}</span><span>${tr('{n} not read', { n: unread })}</span></div>`;
    }
    if (html !== luKeyHtml) {
      const lu = pane.querySelector('.lu'), top = lu ? lu.scrollTop : 0;
      morph(pane, html); luKeyHtml = html;
      const lu2 = pane.querySelector('.lu'); if (lu2) lu2.scrollTop = top;
    }
  }

  // ---------- presses ----------
  document.addEventListener('click', e => {
    const pad = e.target.closest('[data-play]');
    if (pad) {
      act(padCommand(pad.dataset.st, pad.dataset.play), `${pad.querySelector('b').textContent}`, pad.dataset.key).then(r => { if (r && !r.ok) flash(pad); });
      return;
    }
    if (local.edit && !e.target.closest('#scoreedit, #score')) { local.edit = null; render(); }
  });
  const flash = el => { el.classList.remove('flash'); void el.offsetWidth; el.classList.add('flash'); };
  // Every channel (one command each, each with its own mark on the one button).
  const markOf = (key, c) => `${key}#${c.split(' ')[1]}`;
  $('ann').onclick = () => { for (const c of announceCommands(S.channels, local.duck)) act(c, tr('Announce'), markOf('ann', c)); };
  $('duck').oninput = e => { local.duck = +e.target.value; localStorage.setItem('rinkdj.duck', local.duck); $('duckpct').textContent = local.duck + '%'; drawAnn(); };
  /** A press again sends a button's undelivered commands again too (same REQ id), even for lanes that stopped since. */
  const withUndelivered = (key, cmds) => stopOrder([...[...ND].filter(([k]) => k.startsWith(key + '#')).map(([, v]) => v.cmd), ...cmds]);
  $('over').onclick = () => { const h = handsOver(S.channels); if (h.can) act(`PLAY ${h.addr} THEN`, tr('Hand over'), 'over'); };
  $('stop').onclick = () => { for (const c of withUndelivered('stop', stopCommands(S.channels))) act(c, tr('Stop music'), markOf('stop', c)); };
  $('stopnow').onclick = () => { for (const c of withUndelivered('stopnow', stopNowCommands(S.channels))) act(c, tr('Stop now'), markOf('stopnow', c)); };
  $('pz').onclick = e => { const c = e.currentTarget.dataset.cmd; if (c) act(c, c.startsWith('PAUSE') ? tr('Pause') : tr('Resume'), 'pause'); };
  $('newgame').onclick = async () => {
    if (Date.now() - local.armed >= ARM_MS) {
      local.armed = Date.now(); render();
      setTimeout(render, ARM_MS + 50);
      return;
    }
    local.armed = 0; render();
    const r = await act(newGameCommand(), tr('New game'), 'newgame');
    if (r && r.code === 403) toast(tr('Stop the music first, then press New game'));
    else if (r && r.ok) toast(tr('New game: 0–0'));
  };
  // Setup › Game: the teams by hand (#77); while OVR names them they are OVR's again at its next report (#191).
  $('teamsuse').onclick = async () => {
    const v = id => $(id).value;
    const r = await act(teamsCommand(v('thome'), v('thomec'), v('taway'), v('tawayc')), tr('Teams'));
    if (r && r.ok) { local.teamsEdited = false; toast(tr('Teams set')); }
  };
  for (const id of ['thome', 'thomec', 'taway', 'tawayc']) $(id).oninput = () => { local.teamsEdited = true; };
  $('formats').onclick = e => { const b = e.target.closest('[data-format]'); if (b) act(`MATCH FORMAT USE ${quote(b.dataset.format)}`, tr('Game format')); };
  function drawFormats() {
    const all = S.match.formats || [], now = (S.match.format || {}).name;
    $('formatcard').hidden = !all.length; // a server without them
    // one taken from the list is still how this game is played
    const show = all.some(f => f.name === now) || !S.match.format ? all : [...all, S.match.format];
    const html = show.map(f => `<button data-format="${esc(f.name)}" class="${f.name === now ? 'on' : ''}">${esc(f.name)} ${f.periods} × ${Math.floor(secs(f.length) / 60)}</button>`).join('');
    if ($('formats').dataset.html !== html) { $('formats').innerHTML = html; $('formats').dataset.html = html; } // never under a finger
  }
  function drawTeams() {
    const ovr = !!(S.ovr.on && S.ovr.last_update && (S.match.home || S.match.away));
    $('teamsnote').textContent = ovr ? tr('The teams come from the game followed on OVR: a change here holds until its next report.')
      : tr('For a game OVR does not report. A short form left empty is made from the name. New game keeps the teams.');
    if (local.teamsEdited || ['thome', 'thomec', 'taway', 'tawayc'].includes(document.activeElement && document.activeElement.id)) return;
    const t = (side, k) => (S.match[side] && typeof S.match[side] === 'object' && S.match[side][k]) || '';
    $('thome').value = t('home', 'name'); $('thomec').value = t('home', 'code');
    $('taway').value = t('away', 'name'); $('tawayc').value = t('away', 'code');
  }
  $('score').onclick = () => { local.edit = local.edit ? null : scoreDraft(); render(); };
  $('scoreedit').addEventListener('click', async e => {
    const b = e.target.closest('[data-edit]');
    if (!b || !local.edit) return;   // closed a moment ago, and not drawn again yet (#371)
    if (b.dataset.edit === 'close') { local.edit = null; render(); return; }
    if (b.dataset.edit === 'byhand') { await act('MATCH GAMETIME OFF', tr('Score by hand')); if (local.edit) { local.edit = scoreDraft(); render(); } return; }
    if (b.dataset.edit === 'clock') { await act(`MATCH SET RUN ${S.match.running ? 'OFF' : 'ON'}`, tr('The clock')); return; }
    const [side, d] = b.dataset.edit.split(':');
    const n = Math.max(0, local.edit[side] + +d);
    if (n === local.edit[side]) return;
    local.edit[side] = n; render();
    editing++;
    const r = await act(`MATCH SET ${side.toUpperCase()} ${n}`, tr('Score'), b.dataset.key).finally(() => editing--);
    if (r && local.edit && !editing) { local.edit = scoreDraft(); render(); }
  });
  addEventListener('resize', render);

  // The Game sheet's tabs, its sizes, and dragging its top edge.
  const saveSheet = () => localStorage.setItem('rinkdj.sheet', JSON.stringify(local.sheet));
  $('tabs').addEventListener('click', e => {
    const t = e.target.closest('[data-tab]');
    if (!t) return;
    local.tab = t.dataset.tab; localStorage.setItem('rinkdj.sheetTab', local.tab);
    if (local.sheet.mode === 'collapsed') local.sheet.mode = 'open';
    if (local.tab === 'events') { local.badge = 0; requestAnimationFrame(() => { $('rows').scrollTop = $('rows').scrollHeight; }); }
    saveSheet(); render();
  });
  for (const b of document.querySelectorAll('#dock .wb')) {
    b.onclick = () => {
      const m = b.dataset.size;
      if (m === 'open') local.sheet.h = null;   // the default size
      local.sheet.mode = m; saveSheet(); render();
      if (m !== 'collapsed') requestAnimationFrame(() => { $('rows').scrollTop = $('rows').scrollHeight; });
    };
  }
  $('paper').insertAdjacentHTML('beforebegin', '<div class="edge" id="edge"></div>');
  for (const el of [$('grip'), $('edge')]) {
    el.addEventListener('pointerdown', e => {
      if (local.sheet.mode !== 'open') return;
      e.preventDefault();
      el.setPointerCapture(e.pointerId);
      const y0 = e.clientY, h0 = sheetHeight();
      const move = ev => { local.sheet.h = Math.round(h0 - (ev.clientY - y0)); local.sheet.h = sheetHeight(); render(); };
      const up = () => { el.removeEventListener('pointermove', move); el.removeEventListener('pointerup', up); el.removeEventListener('pointercancel', up); saveSheet(); };
      el.addEventListener('pointermove', move); el.addEventListener('pointerup', up); el.addEventListener('pointercancel', up);
    });
  }

  // Rows (events and line-ups): a click strikes a row through; holding a struck row 3 s undoes it, with a ring
  // filling around the pointer (letting go early, or moving off the row, changes nothing).
  const HOLD_MS = 3000;
  let held = null, heldDone = 0;
  const rowState = row => row.dataset.id ? !!S.events.get(row.dataset.id)?.read : luMarks().has(row.dataset.lu);
  function ring(x, y, f) {
    const el = $('ring'), touch = held && held.touch;
    const r = touch ? 56 : 26, w = touch ? 8 : 5, s = 2 * (r + w), c = 2 * Math.PI * r;
    el.hidden = false;
    el.style.left = (x - r - w) + 'px'; el.style.top = (y - r - w) + 'px';
    const sv = el.firstChild; sv.setAttribute('width', s); sv.setAttribute('height', s);
    for (const ci of sv.children) { ci.setAttribute('cx', r + w); ci.setAttribute('cy', r + w); ci.setAttribute('r', r); ci.setAttribute('stroke-width', w); }
    const fg = sv.lastChild;
    fg.setAttribute('stroke-dasharray', `${c * f} ${c}`);
    fg.setAttribute('transform', `rotate(-90 ${r + w} ${r + w})`);
  }
  function endHold() {
    if (!held) return;
    cancelAnimationFrame(held.raf);
    held = null;
    $('ring').hidden = true;
  }
  function holdFrame() {
    if (!held) return;
    const f = Math.min(1, (Date.now() - held.t0) / HOLD_MS);
    ring(held.x, held.y, f);
    if (f >= 1) {
      const h = held; endHold(); heldDone = Date.now();
      if (h.id) act(`MATCH UNREAD ${quote(h.id)}`, tr('Undo')); else luMark(h.lu, false);
      return;
    }
    held.raf = requestAnimationFrame(holdFrame);
  }
  $('paper').addEventListener('pointerdown', e => {
    const row = e.target.closest('.row');
    if (!row || !rowState(row) || e.button > 0) return;
    held = { row, id: row.dataset.id, lu: row.dataset.lu, t0: Date.now(), x: e.clientX, y: e.clientY, touch: e.pointerType === 'touch' };
    holdFrame();
  });
  addEventListener('pointermove', e => {
    if (!held) return;
    const over = document.elementFromPoint(e.clientX, e.clientY);
    if (!over || over.closest('.row') !== held.row) { endHold(); return; }
    held.x = e.clientX; held.y = e.clientY;
  });
  addEventListener('pointerup', endHold);
  addEventListener('pointercancel', endHold);
  $('paper').addEventListener('click', e => {
    const row = e.target.closest('.row');
    if (!row || Date.now() - heldDone < 600 || rowState(row)) return;
    if (row.dataset.id) act(`MATCH READ ${quote(row.dataset.id)}`, tr('Mark read'));
    else if (row.dataset.lu) luMark(row.dataset.lu, true);
  });

  // ---------- views: In-game, Media (a drawer), Setup ----------
  const closeDrawer = () => { $('drawer').hidden = true; $('nav-songs').classList.remove('on'); };
  $('nav-game').onclick = () => { closeDrawer(); local.view = 'game'; render(); };
  $('nav-setup').onclick = () => { closeDrawer(); local.view = 'setup'; loadClips(); render(); };
  $('subnav').addEventListener('click', e => {
    const b = e.target.closest('[data-page]');
    if (!b) return;
    local.page = b.dataset.page; render();
    if (local.page === 'presets') loadClips();
    if (local.page === 'network') openNetwork();
  });

  // ---------- a kit's Wi-Fi (#147): the box makes its own network, or joins the venue's ----------
  const sentence = t => t ? t[0].toUpperCase() + t.slice(1) + '.' : '';
  // `mode` is the side looked at, before anything is changed; `list` the networks in reach (null: not asked, or being
  // asked for), `pick` the one chosen ('' is one written by hand)
  const net = { mode: null, list: null, failed: false, pick: null, busy: false };
  const byAddress = /^[\d.]+$|^\[/.test(location.hostname);

  async function openNetwork() {
    Object.assign(net, { mode: null, list: null, failed: false, pick: null, busy: false });
    $('ownpass').type = 'password'; $('ownshow').textContent = tr('Show');
    $('joinpass').value = ''; $('joinname').value = '';
    render();
    const r = await send('NETWORK').catch(() => null);
    if (!r || !r.ok) return;
    const n = told(JSON.parse(r.line));
    $('ownname').value = n.own || ''; $('ownpass').value = n.password || '';
    S.network = { ...S.network, wifi: n.wifi, own: n.own, venue: n.venue, address: n.address };
    if (n.wifi === 'venue') scanNetworks();
    render();
  }
  async function scanNetworks() {
    net.list = null; net.failed = false; render();
    const r = await send('NETWORK SCAN').catch(() => null);
    net.failed = !r || !r.ok;
    net.list = net.failed ? [] : JSON.parse(r.line);
    render();
  }
  function drawNetwork() {
    const n = S.network || {}, mode = net.mode || n.wifi;
    for (const b of $('netmode').children) b.classList.toggle('on', b.dataset.net === mode);
    $('neterr').hidden = !n.error; $('neterr').textContent = sentence(n.error);
    $('netown').hidden = mode !== 'own'; $('netvenue').hidden = mode !== 'venue';
    $('ownsave').textContent = n.wifi === 'own' ? tr('Save') : tr('Use its own');
    $('ownnote').textContent = n.wifi === 'own' ? tr('Changing these disconnects every screen: join the new network again.') : tr('The box leaves "{name}", and every screen joins its own network instead.', { name: n.venue });
    $('ownsave').disabled = $('join').disabled = net.busy;
    const now = n.wifi === 'venue' ? n.venue : null;
    const rows = (net.list || []).map(w => `<button type="button" data-wifi="${esc(w.name)}" class="${net.pick === w.name ? 'cur' : ''}" ${w.needs === 'login' ? 'disabled' : ''}><b>${esc(w.name)}</b><span>${w.name === now ? tr('The box is on it') : w.needs === 'login' ? tr('Needs a user name: not possible') : w.needs === 'password' ? tr('Password needed') : tr('Open')}</span><span>${w.signal >= 60 ? tr('Strong') : w.signal >= 35 ? tr('Fair') : tr('Weak')}</span></button>`);
    morph($('nets'), (net.list ? '' : `<div class="msg2">${tr('Looking for networks…')}</div>`) + (net.failed ? `<div class="msg2">${tr('The box could not look for networks now. Write the name instead.')}</div>` : '') + rows.join('')
      + (net.list ? `<button type="button" data-wifi="" class="${net.pick === '' ? 'cur' : ''}"><b>${tr('Another network…')}</b><span>${tr('Write its name')}</span></button><button type="button" id="netagain"><b>${tr('Look again')}</b></button>` : ''));
    const w = (net.list || []).find(x => x.name === net.pick);
    $('netother').hidden = net.pick !== '';
    $('joinrow').hidden = net.pick === null || byAddress;
    $('joinpass').hidden = !!w && w.needs === 'nothing';
    $('joinlbl').textContent = !w ? tr('Password, if it has one') : w.needs === 'nothing' ? w.name : tr('Password for {name}', w);
    $('joinnote').innerHTML = byAddress ? tr('To let the box join another network, open this screen at {address} first. The address it has now will not work there.', { address: '<a href="http://ovdj.local">http://ovdj.local</a>' })
      : tr('This screen loses the box while it moves. If the box cannot join within a minute, its own network "{name}" comes back.', { name: esc(n.own || '') });
    $('openor').textContent = n.wifi === 'own' ? tr('or, if that does not open, {address}', { address: `http://${n.address}` }) : tr('while the phone is on the same network') + (n.address ? ', ' + tr('or at {address}', { address: `http://${n.address}` }) : '');
  }
  $('netmode').addEventListener('click', e => {
    const b = e.target.closest('[data-net]');
    if (!b) return;
    net.mode = b.dataset.net;
    if (net.mode === 'venue' && !net.list) scanNetworks();
    render();
  });
  $('nets').addEventListener('click', e => {
    if (e.target.closest('#netagain')) return void scanNetworks();
    const b = e.target.closest('[data-wifi]');
    if (!b || b.disabled) return;
    net.pick = b.dataset.wifi; $('joinpass').value = '';
    render();
  });
  $('ownshow').onclick = () => { const p = $('ownpass'), show = p.type === 'password'; p.type = show ? 'text' : 'password'; $('ownshow').textContent = show ? tr('Hide') : tr('Show'); };
  const plain = p => /^[ -~]{8,63}$/.test(p);
  /** Send a change of network. The box answers before it moves; then this screen loses it. */
  async function move(cmd, to) {
    net.busy = true; render();
    const r = await act(cmd, tr('The network'), null, 12000);
    net.busy = false;
    if (r && r.ok) { moving = to; S.network = { ...S.network, error: null }; }
    render();
  }
  $('netown').onsubmit = e => {
    e.preventDefault();
    const name = $('ownname').value.trim(), pass = $('ownpass').value;
    if (!name || new TextEncoder().encode(name).length > 32 || name.includes(';')) return toast(tr('A name has 1 to 32 characters, and no ;'));
    if (!plain(pass)) return toast(tr('A password has 8 to 63 plain letters, digits and signs'));
    move(`NETWORK OWN ${quote(name)} ${quote(pass)}`, name);
  };
  $('netvenue').onsubmit = async e => {
    e.preventDefault();
    const w = (net.list || []).find(x => x.name === net.pick), name = w ? w.name : $('joinname').value.trim(), pass = w && w.needs === 'nothing' ? '' : $('joinpass').value;
    if (net.pick === null || byAddress) return;
    if (!name) return toast(tr('Write the name of the network'));
    if (pass ? !plain(pass) : w && w.needs === 'password') return toast(tr('A Wi-Fi password has at least 8 characters'));
    // On the box's own network this screen was let in without a PIN; on the venue's it needs to be known.
    if (S.network.wifi === 'own' && !await keepIn()) return toast(tr('This screen could not be paired for the other network: try again in 5 minutes'));
    move(`NETWORK JOIN ${quote(name)}${pass ? ' ' + quote(pass) : ''}`, name);
  };
  async function keepIn() {
    try {
      const pin = JSON.parse((await send('PAIR')).line).pin;
      const r = pin && await send(`PAIR ${pin} ${quote(paired ? paired.name : NAME)}`);
      if (!r || r.code !== 201) return false;
      const p = JSON.parse(r.line);
      paired = { name: p.name, token: p.token };
      localStorage.setItem('rinkdj.pairing', JSON.stringify(paired));
      return true;
    } catch (x) { return false; }
  }

  function drawSetup() {
    $('nettab').hidden = !S.network || access !== 'full';
    if ($('nettab').hidden && local.page === 'network') local.page = 'gametype';
    for (const b of $('subnav').children) b.classList.toggle('on', b.dataset.page === local.page);
    for (const p of document.querySelectorAll('.page')) p.hidden = p.dataset.page !== local.page;
    // What feeds the game time and the match data, and the game.
    for (const b of $('feeds').querySelectorAll('[data-feed]')) {
      const [section, adapter] = b.dataset.feed.split(':');
      b.classList.toggle('on', feedOf(S.match, S.ovr, section).adapter === adapter);
    }
    for (const section of ['gametime', 'matchdata']) {
      const f = feedOf(S.match, S.ovr, section), el = $(`feed-${section}`);
      el.hidden = f.adapter !== 'ovr';
      el.textContent = feedText(f);
      el.classList.toggle('late', f.state !== 'ok');
    }
    const g = gameOf(), id = S.ovr.game;
    $('ovrgame').textContent = g ? `${g.home} – ${g.away} · ${tr('today')} ${g.time} · ${g.arena}` : id ? (S.match.home ? `${teamName(S.match.home)} – ${teamName(S.match.away)}` : tr('Game {id}', { id })) : tr('No game chosen');
    // Skin.
    for (const b of $('skin').children) b.classList.toggle('on', b.dataset.skin === local.skin);
    for (const b of $('standbyset').children) b.classList.toggle('on', b.dataset.standby === local.standby);
    if (local.page === 'presets') drawPresetSetup();
    if (local.page === 'gametype') drawGameType();
    if (local.page === 'game') { drawTeams(); drawFormats(); }
    if (local.page === 'network') drawNetwork();
  }

  // What feeds each section; OVR with no game chosen: the day's games open to pick one.
  $('feeds').addEventListener('click', async e => {
    const b = e.target.closest('[data-feed]');
    if (!b) return;
    const [section, adapter] = b.dataset.feed.split(':');
    const r = await act(`MATCH ${section.toUpperCase()} ${adapter.toUpperCase()}`, section === 'gametime' ? tr('Game time') : tr('Match data'));
    if (r && r.code === 501) toast(tr('This server is built without OVR'));
    else if (r && r.ok && adapter === 'ovr' && !S.ovr.game) openGames();
  });
  $('gamebtn').onclick = () => { if ($('gamelist').hidden) openGames(); else $('gamelist').hidden = true; };
  async function openGames() {
    const gl = $('gamelist');
    gl.hidden = false;
    gl.innerHTML = `<div class="msg2">${tr('Reading today\'s games…')}</div>`;
    const r = await act('MATCH GAMES', tr('Games'), null, 10000).catch(() => null);   // the server may read the site for up to 8 s
    if (!r || !r.ok) { gl.innerHTML = `<div class="msg2">${r && r.code === 501 ? tr('This server reads no game list (built without OVR).') : tr('No game list ({why}).', { why: r ? r.code + ' ' + esc(r.text) : tr('not connected') })}</div>`; return; }
    try { S.games = JSON.parse(r.line); } catch (e) { S.games = []; }
    if (!S.games.length) { gl.innerHTML = `<div class="msg2">${tr('No games today.')}</div>`; return; }
    gl.innerHTML = S.games.map(g => `<button data-game="${esc(g.id)}" class="${g.id === S.ovr.game ? 'cur' : ''}"><span>${esc(g.time)}</span>
      <span>${esc(g.home)} – ${esc(g.away)}<small>${esc(g.league)} · ${esc(g.arena)}</small></span><span class="st ${g.status === 'live' ? 'live' : ''}">${esc(g.status)}</span></button>`).join('');
  }
  $('gamelist').addEventListener('click', e => {
    const b = e.target.closest('[data-game]');
    if (!b) return;
    $('gamelist').hidden = true;
    act(`MATCH GAME ${quote(b.dataset.game)}`, tr('Choose game'));
  });
  $('skin').addEventListener('click', e => {
    const b = e.target.closest('[data-skin]');
    if (!b) return;
    local.skin = b.dataset.skin; localStorage.setItem('rinkdj.skin', local.skin); render();
  });
  // When the sound is lost (#60): ask (the default) or switch to the standby at once, kept on this screen.
  $('standbyset').addEventListener('click', e => {
    const b = e.target.closest('[data-standby]');
    if (!b) return;
    local.standby = b.dataset.standby; localStorage.setItem('rinkdj.standby', local.standby); render();
  });
  // Pad text: Small, Medium or Large, kept on this screen (the pads' font sizes in style.css follow it).
  function padText(v) {
    if (!['small', 'medium', 'large'].includes(v)) v = 'medium';
    document.documentElement.dataset.padtext = v;
    for (const b of $('padtext').children) b.classList.toggle('on', b.dataset.padtext === v);
  }
  padText(localStorage.getItem('rinkdj.padText'));
  $('padtext').addEventListener('click', e => {
    const b = e.target.closest('[data-padtext]');
    if (!b) return;
    localStorage.setItem('rinkdj.padText', b.dataset.padtext); padText(b.dataset.padtext);
  });

  // Sound effects: each a lane of the second group with one sound that loops (#264), picked here.
  const sfxClips = () => S.clips.filter(c => /^sfx\//i.test(c.clip));
  let presetKey = '';
  function drawPresetSetup() {
    const pre = effectLanes(), sfx = sfxClips(), others = S.clips.filter(c => !/^sfx\//i.test(c.clip));
    const opts = sel => `<option value="">${tr('Pick a sound…')}</option><optgroup label="${tr('Sound effects')}">${sfx.map(c => `<option value="${esc(c.clip)}" ${c.clip === sel ? 'selected' : ''}>${esc(title(c.clip))} · ${mmss(c.length)}</option>`).join('')}</optgroup>
      <optgroup label="${tr('All songs')}">${others.map(c => `<option value="${esc(c.clip)}" ${c.clip === sel ? 'selected' : ''}>${esc(title(c.clip))} · ${mmss(c.length)}</option>`).join('')}</optgroup>`;
    const html = pre.length ? pre.map(x => {
      const clip = laneSound(x.lane), [ic, col] = lookOf(x.lane);
      return `<div class="srow prow"><span class="ic" style="color:${col}">${svg(ic, 26)}</span><div class="lbl"><b>${esc(x.lane.name)}</b><span>${clip ? esc(title(clip)) : tr('No sound set')}</span></div>
        <select class="txt" data-psound="${x.addr}">${opts(clip)}</select><button class="btnx danger" data-premove="${x.addr}">${tr('Remove')}</button></div>`;
    }).join('') : `<div class="srow"><div class="lbl"><span>${tr('No sound effects yet.')}</span></div></div>`;
    if (html !== presetKey) { $('presetlist').innerHTML = html; presetKey = html; }
    const pc = $('pclip'), want = opts(pc.value);
    if (pc.dataset.k !== want) { const v = pc.value; pc.innerHTML = want; pc.value = v; pc.dataset.k = want; }
    const used = new Set(pre.map(x => laneSound(x.lane)));
    const fresh = sfx.filter(c => !used.has(c.clip));
    $('pdefaults').hidden = !fresh.length;
    $('pdefaultstxt').textContent = tr(fresh.length === 1 ? '1 sound in the media folder\'s sfx folder: one shortcut each.' : '{n} sounds in the media folder\'s sfx folder: one shortcut each.', { n: fresh.length });
  }
  async function addPreset(name, clip) {
    const addr = nextEffectAddr(S.channels);
    if (!addr) { toast(tr('This server has one bus only: see default.toml')); return false; }
    const r = await act(`LANE ADD ${addr} ${quote(name)} LOOP ON`, tr('Add sound effect'));
    if (!r || !r.ok) return false;
    const ch = S.channels[addr.split('-')[0]];
    (ch.layers = ch.layers || {})[addr.split('-')[1]] = { name, loop: true, played: [], waiting: [] };   // until the server's state comes
    if (clip) await act(cueOnLane(addr, clip), tr('Sound'));
    return true;
  }
  $('padd').onclick = async () => {
    const name = $('pname').value.trim(), clip = $('pclip').value;
    if (!name) { toast(tr('Give the sound effect a name')); return; }
    if (await addPreset(name, clip)) { $('pname').value = ''; $('pclip').value = ''; }
  };
  $('pfromsfx').onclick = async () => {
    const used = new Set(effectLanes().map(x => laneSound(x.lane)));
    for (const c of sfxClips().filter(c => !used.has(c.clip)).slice(0, 12)) if (!(await addPreset(title(c.clip), c.clip))) break;
  };
  $('presetlist').addEventListener('change', e => {
    const s = e.target.closest('[data-psound]');
    if (s && s.value) act(cueOnLane(s.dataset.psound, s.value), tr('Sound'));
  });
  $('presetlist').addEventListener('click', e => {
    const b = e.target.closest('[data-premove]');
    if (b) act(`LANE REMOVE ${b.dataset.premove}`, tr('Remove')).then(r => { if (r && r.code === 403) toast(tr('Stop it first: it is playing')); });
  });

  // ---------- Setup › Game type (#49): load one (a preview, then confirm), save this setup as one ----------
  // The game types shipped with the screen (gametypes/index.json), read once.
  const GT = { list: null, prev: null, busy: false };
  async function shippedGameTypes() {
    if (GT.list) return GT.list;
    try { GT.list = await (await fetch('gametypes/index.json')).json(); } catch (e) { GT.list = []; }
    render();
    return GT.list;
  }
  async function shippedGameType(file) {
    const r = await fetch('gametypes/' + encodeURIComponent(file));
    if (!r.ok) throw new Error(`${file}: ${r.status}`);
    return JSON.stringify(gameTypeIn(await r.json(), (GT.list || []).find(g => g.file === file), LANG));
  }
  const chip = (l, cls = '') => { const [ic, col] = lookOf(l); return `<span class="chip ${cls}"><span style="color:${esc(col)}">${svg(ic, 18)}</span>${esc(l.name)}</span>`; };
  let gtKey = '';
  function drawGameType() {
    if (!GT.list) shippedGameTypes();
    const all = lanes();
    const nowTxt = all.length ? `${S.session && S.session.name ? esc(S.session.name) + ' · ' : ''}${tr(all.length === 1 ? '1 shortcut' : '{n} shortcuts', { n: all.length })}` : tr('No shortcuts yet: load a game type.');
    const empty = !all.length;
    const list = (GT.list || []).map(g => ({ ...g, ...gameTypeWords(g, LANG) })).map(g => `<div class="srow"><div class="lbl"><b>${esc(g.name)}</b><span data-gtdesc="${esc(g.file)}">${esc(g.description || '')}</span></div>
      <button class="btnx ${empty && g.standard ? 'go' : ''}" data-gtload="${esc(g.file)}">${empty && g.standard ? tr('Load') : tr('Load…')}</button></div>`).join('')
      || `<div class="srow"><div class="lbl"><span>${GT.list ? tr('No game types came with this screen.') : tr('Reading the game types…')}</span></div></div>`;
    const p = GT.prev;
    let prev = '';
    if (p && p.error) prev = `<div class="prev bad"><div class="gh">${esc(p.title || tr('NOT LOADED'))}</div><div class="err">${esc(p.error)}</div><div class="acts"><button class="btnx" data-gtcancel>${tr('Close')}</button></div></div>`;
    else if (p && p.done) prev = `<div class="prev"><div class="gh">${tr('LOADED')}</div><h3>${esc(p.name)}</h3>${p.missing.length ? `<div class="miss">${tr(p.missing.length === 1 ? '1 song is not in this computer\'s music folder: it shows as missing on its shortcut.' : '{n} songs are not in this computer\'s music folder: they show as missing on their shortcuts.', { n: p.missing.length })}<small>${esc(p.missing.join(' · '))}</small></div>` : `<div class="d">${tr('Every song was found.')}</div>`}<div class="acts"><button class="btnx" data-gtcancel>${tr('Close')}</button></div></div>`;
    else if (p) prev = `<div class="prev"><div class="gh">${tr('LOAD THIS GAME TYPE?')}</div><h3>${esc(p.name)}</h3>${p.description ? `<div class="d">${esc(p.description)}</div>` : ''}
      <div class="gh">${tr('THE PADS AFTER')}</div><div class="gt-now">${p.after.map(l => chip(l, 'add')).join('') || `<span class="d">${tr('None')}</span>`}</div>
      ${p.gone.length ? `<div class="gh">${tr('GONE')}</div><div class="gt-now">${all.filter(x => p.gone.includes(x.addr)).map(x => chip(x.lane, 'del')).join('')}</div>` : ''}
      ${p.missing.length ? `<div class="miss">${tr(p.missing.length === 1 ? '1 song is not in this computer\'s music folder: it will show as missing on its shortcut.' : '{n} songs are not in this computer\'s music folder: they will show as missing on their shortcuts.', { n: p.missing.length })}<small>${esc(p.missing.join(' · '))}</small></div>` : ''}
      ${p.mustStop ? `<div class="err">${tr('Stop the music first: a game type loads only while nothing plays.')}</div>` : ''}
      <div class="acts"><button class="btnx go" data-gtconfirm ${p.mustStop ? 'disabled' : ''}>${tr('Load {name}', { name: esc(p.name) })}</button><button class="btnx" data-gtcancel>${tr('Cancel')}</button></div></div>`;
    const html = prev + '\u0000' + nowTxt + '\u0000' + all.map(x => chip(x.lane)).join('') + '\u0000' + list;
    if (html !== gtKey) {
      gtKey = html;
      const [a, b, c, d] = html.split('\u0000');
      morph($('gtprev'), a); $('gtnowtxt').innerHTML = b; morph($('gtnow'), c); morph($('gtlist'), d);
    }
    if (!$('gtname').value && document.activeElement !== $('gtname')) $('gtname').value = (S.session && S.session.name) || '';
  }
  /** The preview of a game type file's text: the server says what it would do (GAMETYPE CHECK), changing nothing. */
  async function previewGameType(text) {
    let gt;
    try { gt = JSON.parse(text); } catch (e) { GT.prev = { error: tr('Not a game type file: {why}', { why: e.message }) }; render(); return; }
    // the desktop app's own part of its preset files (#88): never the server's
    if (gt && typeof gt === 'object') delete gt.client;
    const json = JSON.stringify(gt);
    const r = await act(`GAMETYPE CHECK ${json}`, tr('Game type'), null, 8000);
    if (!r) return;
    GT.prev = r.ok ? { ...gameTypePreview(gt, JSON.parse(r.line)), json } : { error: refusalReason(r) || `${r.code}` };
    render();
  }
  /** Load it: every pad replaced, all or nothing. What the music folder lacks is listed. */
  async function loadGameType(json, name) {
    if (GT.busy) return;
    GT.busy = true;
    try {
      const r = await act(`GAMETYPE LOAD ${json}`, tr('Load game type'), null, 8000);
      if (!r) return;
      if (!r.ok) { GT.prev = { title: (name ? tr('{name} WAS NOT LOADED', { name }) : tr('THE GAME TYPE WAS NOT LOADED')).toUpperCase(), error: r.code === 403 && (r.refusal === 'gametype.stop_music' || /stop the music/.test(r.text)) ? tr('Stop the music first: a game type loads only while nothing plays.') : refusalReason(r) }; render(); return; }
      const done = JSON.parse(r.line);
      const missing = (done.missing || []).map(m => m.title || m.clip);
      GT.prev = { done: true, name: done.name, missing };
      toast(tr('{name} loaded', done));
      refresh();
    } finally { GT.busy = false; }
  }
  /** The standard game type in one click: straight away on a server with no pads, else through the preview. */
  async function loadStandard() {
    const list = await shippedGameTypes(), std = list.find(g => g.standard) || list[0];
    if (!std) { toast(tr('No standard game type came with this screen')); return; }
    const text = await shippedGameType(std.file).catch(() => null);
    if (!text) { toast(tr('The standard game type could not be read')); return; }
    if (!lanes().length) return loadGameType(JSON.stringify(JSON.parse(text)), std.name);
    local.view = 'setup'; local.page = 'gametype';
    return previewGameType(text);
  }
  document.addEventListener('click', async e => {
    if (e.target.closest('[data-loadstd]')) { loadStandard(); return; }
    const b = e.target.closest('[data-gtload]');
    if (b) {
      const g = (GT.list || []).find(x => x.file === b.dataset.gtload);
      if (g && g.standard && !lanes().length) { loadStandard(); return; }
      const text = await shippedGameType(b.dataset.gtload).catch(() => null);
      if (text) previewGameType(text); else toast(tr('That game type could not be read'));
      return;
    }
    if (e.target.closest('[data-gtconfirm]') && GT.prev && GT.prev.json) { loadGameType(GT.prev.json, GT.prev.name); return; }
    if (e.target.closest('[data-gtcancel]')) { GT.prev = null; render(); }
  });
  $('gtchoose').onclick = () => $('gtfile').click();
  $('gtfile').onchange = async () => {
    const f = $('gtfile').files[0];
    $('gtfile').value = '';
    if (f) previewGameType(await f.text());
  };
  /** Save: the server gives the lanes as a game type (GAMETYPE GET), and the browser keeps it as a file. */
  $('gtsave').onclick = async () => {
    const name = $('gtname').value.trim() || tr('My game type');
    const r = await act(`GAMETYPE GET ${quote(name)}`, tr('Save game type'));
    if (!r || !r.ok) return;
    const text = JSON.stringify(JSON.parse(r.line), null, 2) + '\n';
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([text], { type: 'application/json' }));
    a.download = gameTypeFile(name);
    document.body.appendChild(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 10000);
    toast(tr('Saved as {file}', { file: a.download }));
  };

  // ---------- Media drawer ----------
  $('nav-songs').onclick = async () => {
    const d = $('drawer');
    d.hidden = !d.hidden;
    $('nav-songs').classList.toggle('on', !d.hidden);
    render();
    if (!d.hidden) { await loadClips(); drawDrawer(); }
  };
  $('dclose').onclick = () => { closeDrawer(); render(); };
  $('dlane').onchange = e => { local.lane = e.target.value; localStorage.setItem('rinkdj.songLane', local.lane); drawDrawer(); };
  $('dfilter').oninput = e => { local.filter = e.target.value.toLowerCase(); drawDrawer(); };
  $('dclips').addEventListener('click', e => { const b = e.target.closest('[data-add]'); if (b) act(addToLane(local.lane, b.dataset.add), tr('Add')); });
  $('dqueue').addEventListener('click', e => { const b = e.target.closest('[data-rm]'); if (b) act(removeFromLane(local.lane, b.dataset.rm), tr('Remove')); });

  /** Under the lane chosen in the drawer: how long it is and what is left (RW-28). */
  function drawLaneTime() {
    if ($('drawer').hidden) return;
    const x = lanes().find(y => y.addr === local.lane);
    $('dtime').textContent = x ? laneTime(x.lane, laneRuns(x.lane) ? Date.now() - S.readAt : 0) : '';
  }
  function drawDrawer() {
    const all = lanes();
    if (!all.find(x => x.addr === local.lane) && all.length) local.lane = all[0].addr;
    const sel = $('dlane');
    const opts = all.map(x => `<option value="${x.addr}" ${x.addr === local.lane ? 'selected' : ''}>${esc(x.lane.name || tr('Shortcut'))}</option>`).join('');
    if (sel.dataset.k !== opts) { sel.innerHTML = opts; sel.dataset.k = opts; }
    const x = all.find(y => y.addr === local.lane);
    const items = [];
    if (x) {
      const l = x.lane;
      if (l.foreground) items.push(`<li><span class="n">${l.foreground.paused ? tr('Paused') : tr('Playing')}</span><span>${esc(title(l.foreground.clip))}</span></li>`);
      if (l.suspended) items.push(`<li><span class="n">${tr('Covered')}</span><span>${esc(title(l.suspended.clip))}</span></li>`);
      // Entry 1 is the cue, 2… wait behind it (removeFromLane takes entry n off).
      if (l.background && l.background.clip) items.push(`<li><span class="n">${tr('Cued')}</span><span>${esc(title(l.background.clip))}</span><button data-rm="1">${tr('Remove')}</button></li>`);
      (l.waiting || []).forEach((q, i) => items.push(`<li><span class="n">${i + 1}</span><span title="${esc(q.clip)}">${esc(title(q.clip))}</span><button data-rm="${i + 2}">${tr('Remove')}</button></li>`));
    }
    drawLaneTime();
    $('dqueue').innerHTML = items.join('') || `<li class="none">${tr('Nothing cued or coming up.')}</li>`;
    $('dclips').innerHTML = S.clips.filter(c => !local.filter || c.clip.toLowerCase().includes(local.filter))
      .map(c => `<li><span title="${esc(c.clip)}">${esc(title(c.clip))} <small>${esc(c.clip)}</small></span><small>${mmss(c.length)}</small><button data-add="${esc(c.clip)}">+ ${tr('Add')}</button></li>`).join('');
  }

  setInterval(() => { if (S.up) tick(); else drawSheetHead(); }, 250);
  // The line-up has no event: read it again every 30 s while a game is followed (the server re-reads OVR's page).
  setInterval(() => { if (S.up && sheetOn() && S.ovr.game) loadRoster(); }, 30000);
  render();
  claimName().then(connect);
}
