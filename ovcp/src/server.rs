//! The network edges (feature `server`): OVCP over TCP (5270, a line per line) and over WebSocket (5271, path
//! `/ovcp`, a text message holds one or more complete lines). Both share one hub, so a screen on one sees the
//! events of a screen on the other. With a web folder, the WebSocket port also serves its files (`/` is its
//! `index.html`), so a browser screen loads from the server it talks to.
//!
//! A connection from the server's own machine (loopback) is trusted; any other must pair first (see
//! [`crate::pair`]). A browser's WebSocket is taken only from this server's own pages, pages on the server's
//! machine, or the origins listed in `ovcp.origins`, so another web page open on a tablet cannot drive it.
//!
//! A connection that sends nothing for [`IDLE`] (15 s) is closed, so a half-open socket (a phone gone off the
//! Wi-Fi) does not linger; screens send `PING` every few seconds. Accepted sockets also have TCP keepalive on.
//! No connection takes more than its share (#358 to #360): there is a most to how many there are, how long a line is, and how much waits
//! for one that does not read. One that goes over is closed; the others and the music go on.
//!
//! A command that waits on another site (`MATCH GAMES`) runs beside the connection's later commands, with a
//! time limit, so it never holds them up; its reply comes when it is done (use `REQ` to match replies).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, Notify, mpsc};

use crate::audio::Audio;
use crate::config::OpenNetwork;
use crate::hub::{Done, Hub, Id, Job, JobOp, Out};

/// How long a connection may stay silent (not a line, not a frame) before it is closed.
pub const IDLE: Duration = Duration::from_secs(15);
/// The longest a lookup on another site may hold a command (`MATCH GAMES`).
pub const LOOKUP: Duration = Duration::from_secs(8);

/// The most connections at once, on both ports together: as many from the server's own machine, and as many from all others. Below the
/// 1024 open files a system gives a service, so that there are always some left for the songs.
const CONNECTIONS: usize = 256;
/// The most from one other computer. A browser has six and the WebSocket.
const FROM_ONE: usize = 64;
/// The longest line. A big venue's list of songs is a few MB.
const LINE: usize = 16 << 20;
/// The longest WebSocket message from another computer: it is kept until it is whole, before it is known who sends it.
const MESSAGE: usize = 4 << 20;
/// The longest from one that is not let in yet.
const LINE_BEFORE: usize = 64 << 10;
/// With this much waiting for a connection, its next command waits too...
const FULL: usize = 1 << 20;
/// ...and with this much, of events too, it is closed: it does not read.
const BEHIND: usize = 6 << 20;

/// What waits for a connection to read it.
#[derive(Default)]
struct Waiting {
    bytes: AtomicUsize,
    /// Some of it has gone.
    went: Notify,
    /// Too much: close it.
    over: Notify,
}

impl Waiting {
    /// As much as this takes: the text, and about what it is kept in.
    fn size(text: &str) -> usize {
        text.len() + 64
    }

    fn sent(&self, bytes: usize) {
        self.bytes.fetch_sub(bytes, Ordering::Relaxed);
        self.went.notify_one();
    }

    /// Until there is room for one more reply; false when nothing is read for as long as `idle`.
    async fn room(&self, idle: Duration) -> bool {
        while self.bytes.load(Ordering::Relaxed) > FULL {
            if tokio::time::timeout(idle, self.went.notified()).await.is_err() {
                return false;
            }
        }
        true
    }
}

/// A connection's lines for one turn, each with its end; `None` closes it.
type Rx = mpsc::UnboundedReceiver<Option<String>>;

/// The way to a connection.
struct Tx {
    to: mpsc::UnboundedSender<Option<String>>,
    waiting: Arc<Waiting>,
}

/// How many are connected now, from where.
#[derive(Default)]
struct Guests(std::sync::Mutex<HashMap<IpAddr, usize>>);

/// One connection's place; it is free again when this is dropped.
struct Place(Arc<Guests>, IpAddr);

impl Guests {
    fn enter(self: &Arc<Self>, ip: IpAddr, trusted: fn(IpAddr) -> bool) -> Option<Place> {
        let mut here = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let own = trusted(ip);
        let like: usize = here.iter().filter(|(i, _)| trusted(**i) == own).map(|(_, n)| n).sum();
        let n = here.entry(ip).or_default();
        if like >= CONNECTIONS || (!own && *n >= FROM_ONE) {
            if *n == 0 {
                here.remove(&ip);
            }
            return None;
        }
        *n += 1;
        Some(Place(self.clone(), ip))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut here = self.0.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = here.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                here.remove(&self.1);
            }
        }
    }
}

/// A port's door: it lets in as many as there is room for, and never gives up.
struct Door {
    port: TcpListener,
    guests: Arc<Guests>,
    trusted: fn(IpAddr) -> bool,
    /// When the log last told of one turned away, or of an error: at most one line in 10 s.
    said: Option<Instant>,
}

impl Door {
    fn say(&mut self, what: std::fmt::Arguments) {
        if self.said.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            self.said = Some(Instant::now());
            eprintln!("{what}");
        }
    }
}

impl axum::serve::Listener for Door {
    type Io = Guest;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Guest, SocketAddr) {
        loop {
            match self.port.accept().await {
                Ok((sock, peer)) => match self.guests.enter(peer.ip(), self.trusted) {
                    Some(place) => {
                        keepalive(&sock);
                        return (Guest { sock, _place: place }, peer);
                    }
                    None => self.say(format_args!("{peer}: too many connections; closed")),
                },
                // One that was gone before it came in is no one else's trouble. Without files to open, some close in a while.
                Err(e) => {
                    self.say(format_args!("a connection could not be taken: {e}"));
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.port.local_addr()
    }
}

/// A connection and its place.
struct Guest {
    sock: tokio::net::TcpStream,
    _place: Place,
}

impl AsyncRead for Guest {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.sock).poll_read(cx, buf)
    }
}

impl AsyncWrite for Guest {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.sock).poll_write(cx, buf)
    }
    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[std::io::IoSlice<'_>]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.sock).poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        self.sock.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.sock).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.sock).poll_shutdown(cx)
    }
}

/// What [`read_line`] came to.
#[derive(Debug, PartialEq)]
enum Read {
    Line,
    TooLong,
    End,
}

/// Read on to the line's end, which is left out, but no further than `most`. After [`Read::TooLong`] it can go on with a higher one.
async fn read_line(rd: &mut (impl AsyncBufRead + Unpin), line: &mut Vec<u8>, most: usize) -> std::io::Result<Read> {
    loop {
        let got = rd.fill_buf().await?;
        if got.is_empty() {
            return Ok(if line.is_empty() { Read::End } else { Read::Line });
        }
        let end = got.iter().position(|b| *b == b'\n');
        let n = end.unwrap_or(got.len());
        if line.len() + n > most {
            return Ok(Read::TooLong);
        }
        line.extend_from_slice(&got[..n]);
        rd.consume(n + usize::from(end.is_some()));
        if end.is_some() {
            return Ok(Read::Line);
        }
    }
}

/// Where the audio instructions go: the sound edge, or a print.
pub type AudioOut = Arc<dyn Fn(&Audio) + Send + Sync>;

/// Where the hub's Spotify jobs go: the Spotify edge, which answers through [`Hub::spotify_done`].
pub type JobOut = Arc<dyn Fn(Job) + Send + Sync>;

/// Where what went wrong is told ([`crate::notice`]).
pub type NoticeOut = Arc<dyn Fn(ovdj_names::Message) + Send + Sync>;

/// The hub and the connections, shared by every edge.
#[derive(Clone)]
pub struct Shared {
    hub: Arc<Mutex<Hub>>,
    senders: Arc<std::sync::Mutex<HashMap<Id, Tx>>>,
    audio: AudioOut,
    jobs: Arc<std::sync::OnceLock<JobOut>>,
    waves: Arc<std::sync::OnceLock<JobOut>>,
    network: Arc<std::sync::OnceLock<JobOut>>,
    notices: Arc<std::sync::OnceLock<NoticeOut>>,
    t0: Instant,
    /// Web pages allowed to open the WebSocket besides the server's own and its machine's.
    origins: Arc<Vec<String>>,
    /// The names this machine goes by (its host name, and with `.local`), for its own pages.
    names: Arc<Vec<String>>,
    /// The desks that listen on `/sound` (#90); none: there is no `/sound`.
    #[cfg(feature = "sound")]
    desks: Option<Arc<crate::desks::Desks>>,
    /// Where a desk's voice goes (#158).
    #[cfg(feature = "sound")]
    mic: Arc<crate::mic::Mic>,
    /// Which peers are the server's own machine: loopback.
    trusted: fn(IpAddr) -> bool,
    /// The network whose screens need no pairing: a kit's own (`ovcp.open_network`).
    open: Option<OpenNetwork>,
    /// How long a connection may stay silent before it is closed.
    idle: Duration,
}

impl Shared {
    pub fn new(hub: Hub, audio: AudioOut) -> Shared {
        Shared {
            hub: Arc::new(Mutex::new(hub)),
            senders: Arc::default(),
            audio,
            jobs: Arc::default(),
            waves: Arc::default(),
            network: Arc::default(),
            notices: Arc::default(),
            t0: Instant::now(),
            origins: Arc::default(),
            names: Arc::new(host_names()),
            #[cfg(feature = "sound")]
            desks: None,
            #[cfg(feature = "sound")]
            mic: Arc::default(),
            trusted: local,
            open: None,
            idle: IDLE,
        }
    }

    /// Close connections silent for `idle` instead of [`IDLE`] (the tests).
    pub fn with_idle(mut self, idle: Duration) -> Shared {
        self.idle = idle;
        self
    }

    /// With `/sound` on the WebSocket's port: to `desks` (#90), and from them to `mic` (#158).
    #[cfg(feature = "sound")]
    pub fn with_desks(mut self, desks: Arc<crate::desks::Desks>, mic: Arc<crate::mic::Mic>) -> Shared {
        self.desks = Some(desks);
        self.mic = mic;
        self
    }

    /// Which peers count as the server's own machine (loopback; a test can pretend another loopback address is
    /// another computer).
    pub fn with_trusted(mut self, trusted: fn(IpAddr) -> bool) -> Shared {
        self.trusted = trusted;
        self
    }

    /// Let the screens on this network in without pairing.
    pub fn with_open_network(mut self, open: Option<OpenNetwork>) -> Shared {
        self.open = open;
        self
    }

    /// Let browser pages from these origins (`http://host:port`) open the WebSocket too.
    pub fn with_origins(mut self, origins: Vec<String>) -> Shared {
        self.origins = Arc::new(origins.iter().map(|o| o.trim_end_matches('/').to_ascii_lowercase()).collect());
        self
    }

    /// Where the Spotify jobs go, once (the Spotify edge). Without it the hub makes none: Spotify is `off`.
    pub fn set_jobs(&self, f: JobOut) {
        let _ = self.jobs.set(f);
    }

    /// Where the jobs on the files go, once ([`crate::wave`]). Without it `WAVEFORM` and `THUMBNAIL` answer 501.
    pub fn set_waves(&self, f: JobOut) {
        let _ = self.waves.set(f);
    }

    /// Where a kit's `NETWORK` goes, once ([`crate::kit`]).
    pub fn set_network(&self, f: JobOut) {
        let _ = self.network.set(f);
    }

    /// Who is told when something goes wrong, once. Without it nobody is.
    pub fn set_notices(&self, f: NoticeOut) {
        let _ = self.notices.set(f);
    }

    /// The hub's clock, in ms.
    pub fn now(&self) -> u64 {
        self.t0.elapsed().as_millis() as u64
    }

    /// Run something on the hub and send what comes out. The hub stays locked until it is sent, so the audio
    /// instructions and every screen's lines go out in the order the hub made them.
    pub async fn act(&self, f: impl FnOnce(&mut Hub, u64) -> Out) {
        let mut hub = self.hub.lock().await;
        let mut out = f(&mut hub, self.now());
        let own: Vec<Job> =
            out.jobs.extract_if(.., |j| matches!(j.op, JobOp::Waveform(..) | JobOp::Thumbnail(_) | JobOp::Network(_) | JobOp::PlayLog(..))).collect();
        for j in own {
            if let JobOp::PlayLog(op, log) = &j.op {
                let (s, op, log) = (self.clone(), op.clone(), log.clone());
                tokio::spawn(async move {
                    let done = tokio::task::spawn_blocking(move || crate::playlog::done(&op, &log)).await.unwrap_or(Done::Refused(500));
                    // Sent as every answer is, and without a job of its own.
                    s.answer(j, done).await;
                });
                continue;
            }
            let to = if matches!(j.op, JobOp::Network(_)) { &self.network } else { &self.waves };
            match to.get() {
                Some(f) => f(j),
                None => {
                    let more = hub.spotify_done(j, Done::Refused(501), self.now());
                    out.lines.extend(more.lines);
                    out.audio.extend(more.audio);
                }
            }
        }
        for a in &hub.for_the_edge(std::mem::take(&mut out.audio)) {
            (self.audio)(a);
        }
        for j in out.jobs {
            match self.jobs.get() {
                Some(f) => f(j),
                None => eprintln!("spotify: no Spotify edge for {:?}", j.op),
            }
        }
        if let Some(f) = self.notices.get() {
            out.notices.drain(..).for_each(|n| f(n));
        }
        let mut senders = self.senders.lock().unwrap_or_else(|p| p.into_inner());
        let mut each: Vec<(Id, String)> = Vec::new();
        for (id, line) in out.lines {
            let at = each.iter().position(|(i, _)| *i == id).unwrap_or_else(|| {
                each.push((id, String::new()));
                each.len() - 1
            });
            each[at].1.push_str(&line);
            each[at].1.push_str("\r\n");
        }
        for (id, mut text) in each {
            text.shrink_to_fit();
            if let Some(tx) = senders.get(&id) {
                if tx.waiting.bytes.fetch_add(Waiting::size(&text), Ordering::Relaxed) > BEHIND {
                    eprintln!("#{id} does not read what is sent to it: closed");
                    tx.waiting.over.notify_one();
                    senders.remove(&id);
                    continue;
                }
                let _ = tx.to.send(Some(text));
            }
        }
        for id in out.close {
            if let Some(tx) = senders.get(&id) {
                let _ = tx.to.send(None);
            }
        }
    }

    /// What [`crate::playlog::done`] found. A future of a named type, as [`Shared::act`] would be one within itself.
    fn answer(&self, job: Job, done: Done) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.act(|hub, now| hub.spotify_done(job, done, now)))
    }

    /// Is this one let in without pairing: on the server's own machine, or on a kit's own network?
    fn no_pairing(&self, ip: IpAddr) -> bool {
        (self.trusted)(ip) || self.open.is_some_and(|o| o.has(ip))
    }

    /// Is this one on the server's own machine?
    #[cfg(feature = "mcp")]
    pub(crate) fn trusts(&self, ip: IpAddr) -> bool {
        (self.trusted)(ip)
    }

    #[cfg(feature = "mcp")]
    pub(crate) fn origins(&self) -> &[String] {
        &self.origins
    }

    #[cfg(feature = "mcp")]
    pub(crate) fn names(&self) -> &[String] {
        &self.names
    }

    /// Is this a paired screen's token (#318)?
    #[cfg(feature = "mcp")]
    pub(crate) async fn paired(&self, token: &str) -> bool {
        self.hub.lock().await.pairing.screen(token).is_some()
    }

    async fn connect(&self, peer: SocketAddr) -> (Id, Rx, Arc<Waiting>) {
        let (to, rx) = mpsc::unbounded_channel();
        let waiting = Arc::<Waiting>::default();
        let ip = peer.ip();
        let id = {
            let mut hub = self.hub.lock().await;
            if self.no_pairing(ip) && !(self.trusted)(ip) { hub.connect_guest() } else { hub.connect_from(self.no_pairing(ip)) }
        };
        self.senders.lock().unwrap_or_else(|p| p.into_inner()).insert(id, Tx { to, waiting: waiting.clone() });
        (id, rx, waiting)
    }

    async fn disconnect(&self, id: Id) {
        self.hub.lock().await.disconnect(id);
        self.senders.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
    }

    /// The longest line this one may send now.
    async fn longest(&self, id: Id) -> usize {
        if self.hub.lock().await.let_in(id) { LINE } else { LINE_BEFORE }
    }

    /// Say that a line is too long, and close the connection when that is sent.
    async fn too_long(&self, id: Id, line: &[u8]) {
        let start = String::from_utf8_lossy(&line[..line.len().min(60)]).into_owned();
        eprintln!("#{id} sent a line that is too long: closed");
        self.act(|hub, now| {
            let mut out = hub.garbled(id, &start, now);
            out.close.push(id);
            out
        })
        .await;
    }

    /// Lines from a screen, one at a time; empty lines are skipped.
    async fn lines(&self, id: Id, text: &str) {
        for l in text.split('\n').map(|l| l.trim_end_matches('\r')).filter(|l| !l.trim().is_empty()) {
            // `MATCH GAMES` reads the site first (unless the list is fresh; only for a screen that may ask), outside
            // the hub and beside this connection's later commands, so a slow site holds up nothing else.
            #[cfg(feature = "ovr")]
            if crate::ovr_fetch::looks_up(l) && self.hub.lock().await.allowed(id, l) {
                let (s, l) = (self.clone(), l.to_string());
                tokio::spawn(async move {
                    if tokio::time::timeout(LOOKUP, crate::ovr_fetch::before_line(&s, &l)).await.is_err() {
                        eprintln!("#{id}: the lookup took over {} s", LOOKUP.as_secs());
                    }
                    s.act(|hub, now| hub.line(id, &l, now)).await;
                });
                continue;
            }
            self.act(|hub, now| hub.line(id, l, now)).await;
        }
    }
}

/// Serve OVCP on both listeners until the process ends: TCP, WebSocket, and the clock (every 50 ms). With `web`,
/// the WebSocket port serves that folder's files on every path but `/ovcp`.
pub async fn serve(s: Shared, tcp: TcpListener, ws: TcpListener, web: Option<PathBuf>) -> std::io::Result<()> {
    serve_with(s, tcp, ws, web, Router::new()).await
}

/// As [`serve`], with more routes on the WebSocket's port (Spotify's player page).
pub async fn serve_with(s: Shared, tcp: TcpListener, ws: TcpListener, web: Option<PathBuf>, more: Router) -> std::io::Result<()> {
    // Screens from other computers can connect: the operator needs the PIN, so it goes to the log as it changes.
    let remote = [&tcp, &ws].iter().any(|l| l.local_addr().is_ok_and(|a| !a.ip().is_loopback()));
    {
        let s = s.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_millis(50));
            let mut shown = None;
            loop {
                every.tick().await;
                s.act(|hub, now| {
                    if remote {
                        let (pin, left) = hub.pairing.pin(now);
                        if pin != shown {
                            match &pin {
                                Some(p) => eprintln!("pairing PIN for a new screen: {p} (for {} min)", left.div_ceil(60_000)),
                                None => eprintln!("pairing closed after wrong PINs; a new PIN in {} min", left.div_ceil(60_000)),
                            }
                            shown = pin;
                        }
                    }
                    hub.tick(now)
                })
                .await;
            }
        });
    }
    let mut app = Router::new().route("/ovcp", get(upgrade)).route("/rcp", get(upgrade_old));
    #[cfg(feature = "sound")]
    if s.desks.is_some() {
        if let Ok(a) = ws.local_addr() {
            s.hub.lock().await.sound_port = Some(a.port());
        }
        app = app.route("/sound", get(sound::upgrade));
    }
    if let Some(dir) = web {
        app = app.fallback_service(tower_http::services::ServeDir::new(dir));
    }
    let app = app.with_state(s.clone()).merge(more).into_make_service_with_connect_info::<SocketAddr>();
    let guests = Arc::<Guests>::default();
    let door = |port| Door { port, guests: guests.clone(), trusted: s.trusted, said: None };
    let (mut tcp, ws) = (door(tcp), axum::serve::ListenerExt::tap_io(door(ws), |_| {}));
    tokio::spawn(async move {
        if let Err(e) = axum::serve(ws, app).await {
            eprintln!("websocket: {e}");
        }
    });
    loop {
        let (guest, peer) = axum::serve::Listener::accept(&mut tcp).await;
        let s = s.clone();
        tokio::spawn(async move {
            let Guest { sock, _place } = guest;
            let (rd, mut wr) = sock.into_split();
            let (id, mut rx, waiting) = s.connect(peer).await;
            eprintln!("#{id} {peer} connected (TCP)");
            let w = waiting.clone();
            let writer = tokio::spawn(async move {
                while let Some(Some(text)) = rx.recv().await {
                    if wr.write_all(text.as_bytes()).await.is_err() {
                        break;
                    }
                    w.sent(Waiting::size(&text));
                }
                // Closed by the hub (BYE, takeover): the reader ends when the socket does.
                let _ = wr.shutdown().await;
            });
            tokio::select! {
                _ = listen(&s, id, rd, &waiting) => {}
                _ = waiting.over.notified() => {}
            }
            s.disconnect(id).await;
            writer.abort();
            eprintln!("#{id} disconnected");
        });
    }
}

/// A TCP connection's lines, until it ends, is silent, or sends one that is too long.
async fn listen(s: &Shared, id: Id, rd: impl AsyncRead + Unpin, waiting: &Waiting) {
    let (mut rd, mut line, mut most) = (BufReader::new(rd), Vec::new(), LINE_BEFORE);
    loop {
        if !waiting.room(s.idle).await {
            eprintln!("#{id} reads nothing of what is sent to it for {} s: closed", s.idle.as_secs());
            return;
        }
        match tokio::time::timeout(s.idle, read_line(&mut rd, &mut line, most)).await {
            Ok(Ok(Read::Line)) => {
                match std::str::from_utf8(&line) {
                    Ok(l) => s.lines(id, l).await,
                    Err(_) => {
                        let l = String::from_utf8_lossy(&line);
                        s.act(|hub, now| hub.garbled(id, l.trim_end_matches('\r'), now)).await;
                    }
                }
                (line, most) = (Vec::new(), LINE_BEFORE);
            }
            Ok(Ok(Read::TooLong)) => {
                let may = s.longest(id).await;
                if most < may {
                    most = may;
                    continue;
                }
                s.too_long(id, &line).await;
                drop(line);
                // What it still sends is read and dropped for a while: closed on it, the connection would end before the answer is there.
                let mut rest = [0; 8192];
                let _ = tokio::time::timeout(Duration::from_secs(1), async { while rd.read(&mut rest).await.is_ok_and(|n| n > 0) {} }).await;
                return;
            }
            Ok(_) => return,
            Err(_) => {
                eprintln!("#{id} silent for {} s: closed", s.idle.as_secs());
                return;
            }
        }
    }
}

async fn upgrade(ws: WebSocketUpgrade, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, State(s): State<Shared>) -> Response {
    let field = |h| headers.get(h).and_then(|v| v.to_str().ok());
    if !origin_ok(field(header::ORIGIN), field(header::HOST), &s.origins, &s.names) {
        eprintln!("{peer}: WebSocket refused for the web page {:?} (not this server's; see ovcp.origins)", field(header::ORIGIN).unwrap_or(""));
        return (StatusCode::FORBIDDEN, format!("This page may not control {}.\n", ovdj_names::PRODUCT)).into_response();
    }
    let most = if (s.trusted)(peer.ip()) { LINE } else { MESSAGE };
    ws.max_message_size(most).on_upgrade(move |sock| websocket(s, sock, peer))
}

/// `/rcp`, the path before the protocol's new name (#307): screens and scripts made for it work as before.
async fn upgrade_old(ws: WebSocketUpgrade, peer: ConnectInfo<SocketAddr>, headers: HeaderMap, s: State<Shared>) -> Response {
    eprintln!("{}: uses the old path /rcp; it is /ovcp now", peer.0);
    upgrade(ws, peer, headers, s).await
}

/// A connection from the server's own machine.
fn local(ip: IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

/// The names this machine goes by: its host name, and the same with `.local` (mDNS).
fn host_names() -> Vec<String> {
    let h = std::env::var("COMPUTERNAME").ok().filter(|_| cfg!(windows)).unwrap_or_else(|| {
        std::fs::read_to_string("/proc/sys/kernel/hostname").or_else(|_| std::fs::read_to_string("/etc/hostname")).unwrap_or_default()
    });
    let h = h.trim().trim_end_matches(".local").to_ascii_lowercase();
    if h.is_empty() { Vec::new() } else { vec![format!("{h}.local"), h] }
}

/// Whether a WebSocket from a page of this `Origin` is taken, `Host` being where the browser sent it:
/// - no Origin: not a browser (a desktop screen, a test); pairing covers it;
/// - a page on the server's machine (`localhost`, 127.x, ::1);
/// - a page listed in `ovcp.origins`;
/// - the server's own page (Origin is the Host), when it was reached by an IP address or the machine's own
///   name; any other name could be a web site whose name was pointed at the server (DNS rebinding).
pub fn origin_ok(origin: Option<&str>, host: Option<&str>, allowed: &[String], names: &[String]) -> bool {
    let Some(origin) = origin else { return true };
    let origin = origin.trim_end_matches('/').to_ascii_lowercase();
    if allowed.contains(&origin) {
        return true;
    }
    let Some(authority) = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")) else { return false };
    let name = hostname(authority);
    let ip = name.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().ok();
    if name == "localhost" || name.ends_with(".localhost") || ip.is_some_and(local) {
        return true;
    }
    let same = host.is_some_and(|h| h.eq_ignore_ascii_case(authority));
    same && (ip.is_some() || names.iter().any(|n| n == name))
}

/// Whether a request to this `Host` is for this machine: by an address, `localhost`, or one of its own names. Another name could be a
/// web site's, pointed here (DNS rebinding).
#[cfg(feature = "mcp")]
pub(crate) fn host_ok(host: Option<&str>, names: &[String]) -> bool {
    let Some(host) = host else { return false };
    let name = hostname(host).to_ascii_lowercase();
    name == "localhost" || name.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().is_ok() || names.contains(&name)
}

/// The host name of `host[:port]` (an IPv6 address keeps its brackets).
fn hostname(authority: &str) -> &str {
    if authority.starts_with('[') {
        return authority.split_inclusive(']').next().unwrap_or(authority);
    }
    authority.rsplit_once(':').map_or(authority, |(h, _)| h)
}

/// One screen over WebSocket: what the hub has for it goes out as one text message per turn.
async fn websocket(s: Shared, sock: WebSocket, peer: SocketAddr) {
    let (id, rx, waiting) = s.connect(peer).await;
    eprintln!("#{id} {peer} connected (WebSocket)");
    tokio::select! {
        _ = talk(&s, id, sock, rx, &waiting) => {}
        // also while it waits for the screen to take a message
        _ = waiting.over.notified() => {}
    }
    s.disconnect(id).await;
    eprintln!("#{id} disconnected");
}

async fn talk(s: &Shared, id: Id, mut sock: WebSocket, mut rx: Rx, waiting: &Waiting) {
    let mut heard = tokio::time::Instant::now();
    loop {
        tokio::select! {
            m = sock.recv() => {
                heard = tokio::time::Instant::now();
                match m {
                    Some(Ok(Message::Text(t))) if t.len() > LINE_BEFORE && t.len() > s.longest(id).await => s.too_long(id, t.as_bytes()).await,
                    Some(Ok(Message::Text(t))) => s.lines(id, t.as_str()).await,
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {} // ping, pong and binary: nothing for OVCP, but the screen is there
                }
            }
            _ = tokio::time::sleep_until(heard + s.idle) => {
                eprintln!("#{id} silent for {} s: closed", s.idle.as_secs());
                break;
            }
            l = rx.recv() => match l {
                Some(Some(text)) => {
                    let bytes = Waiting::size(&text);
                    if sock.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                    waiting.sent(bytes);
                }
                _ => {
                    let _ = sock.send(Message::Close(None)).await;
                    break;
                }
            },
        }
    }
}

/// `/sound` (#90): sound between the box and a desk, on a connection of its own, so that a command never waits behind sound.
///
/// The desk's first message is text, `{"token": "…"}`: the token it was paired with, with full rights (on the server's own
/// machine any or none will do). The answer is `{"ok":true}`, or `{"error":"…"}` and the end. Then it gets the headphones' mix,
/// in binary messages ([`ovdj_link::kind`]).
///
/// With `"voice":true` in the first message (and `"name"`, for one without a token) the connection is for talking to the arena
/// (#158) instead: see [`sound::voice`].
#[cfg(feature = "sound")]
mod sound {
    use super::*;
    use ovdj_link::{kind, message, parse};
    use serde_json::{Value, json};

    /// The most packets under way. More would only wait in the network's queues, and be late: they are left out instead.
    const UNDER_WAY: u32 = 15;
    /// A desk that is not heard from for this long is gone.
    const GONE: Duration = Duration::from_secs(5);
    /// Talking without a sound for this long, and it is over: the music must not stay low for a desk that has crashed.
    const MUTE: Duration = Duration::from_millis(300);

    pub async fn upgrade(ws: WebSocketUpgrade, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, State(s): State<Shared>) -> Response {
        let field = |h| headers.get(h).and_then(|v| v.to_str().ok());
        if !origin_ok(field(header::ORIGIN), field(header::HOST), &s.origins, &s.names) {
            return (StatusCode::FORBIDDEN, format!("This page may not listen to {}.\n", ovdj_names::PRODUCT)).into_response();
        }
        ws.max_message_size(16 * 1024).on_upgrade(move |sock| desk(s, sock, peer))
    }

    /// May this one listen (still)?
    async fn may(s: &Shared, peer: SocketAddr, token: &str) -> bool {
        s.no_pairing(peer.ip()) || s.hub.lock().await.pairing.screen(token).is_some_and(|x| !x.readonly)
    }

    async fn desk(s: Shared, mut sock: WebSocket, peer: SocketAddr) {
        let Some(desks) = s.desks.clone() else { return };
        let first = tokio::time::timeout(GONE, sock.recv()).await;
        let Ok(Some(Ok(Message::Text(t)))) = &first else { return };
        let first = serde_json::from_str::<Value>(t.as_str()).unwrap_or_default();
        let token = first["token"].as_str().unwrap_or_default().to_string();
        if !may(&s, peer, &token).await {
            let _ = sock.send(Message::Text(r#"{"error":"not paired"}"#.into())).await;
            let _ = sock.send(Message::Close(None)).await;
            return;
        }
        if sock.send(Message::Text(r#"{"ok":true}"#.into())).await.is_err() {
            return;
        }
        if first["voice"] == true {
            let paired = s.hub.lock().await.pairing.screen(&token).map(|x| x.name.clone());
            let who = paired.or(first["name"].as_str().map(String::from)).unwrap_or_else(|| "A desk".into());
            return voice(s, sock, peer, &token, &who).await;
        }
        eprintln!("{peer} listens over the network");
        let (tx, mut rx) = mpsc::channel(4);
        let _here = desks.join(move |p| {
            let _ = tx.try_send(p.clone());
        });
        let mut heard = tokio::time::Instant::now();
        let mut every = tokio::time::interval(Duration::from_secs(1));
        // the first packet not sent yet, and the first one the desk does not have
        let (mut next, mut has) = (0u32, None::<u32>);
        loop {
            tokio::select! {
                m = sock.recv() => match m {
                    Some(Ok(Message::Binary(b))) => {
                        heard = tokio::time::Instant::now();
                        if let Some((kind::HAS, n, _)) = parse(&b) {
                            has = Some(n.wrapping_add(1));
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {}
                },
                Some(p) = rx.recv() => {
                    // before its first answer it has what came before the first packet
                    let has = *has.get_or_insert(p.0);
                    if next.wrapping_sub(has) as i32 >= UNDER_WAY as i32 {
                        continue;
                    }
                    let m = message(kind::LISTEN, p.0, &p.1);
                    // a network that takes nothing at all holds this up: not for longer than a desk may be silent
                    match tokio::time::timeout(GONE, sock.send(Message::Binary(m.into()))).await {
                        Ok(Ok(())) => next = p.0.wrapping_add(1),
                        _ => break,
                    }
                }
                _ = every.tick() => {
                    if heard.elapsed() > GONE || !may(&s, peer, &token).await {
                        break;
                    }
                }
            }
        }
        eprintln!("{peer} no longer listens");
    }

    /// A desk's voice. It asks with `{"talk":true,"duck":0.2}` (and `"channel":n`, else the first), and gets `{"talk":true}`: the
    /// music is down, and what it sends from then on ([`kind::VOICE`]) is heard. Or `{"talk":false,"by":"…"}`: someone else talks.
    /// Every packet is answered with how long until it is heard ([`kind::HEARD`]). `{"talk":false}` ends it, and so does a desk
    /// that is gone, forgotten, or silent for 300 ms (then it is told `{"talk":false}`): the music comes back.
    pub async fn voice(s: Shared, mut sock: WebSocket, peer: SocketAddr, token: &str, who: &str) {
        s.mic.want();
        let Ok(mut dec) = opusic_c::Decoder::new(opusic_c::Channels::Mono, opusic_c::SampleRate::Hz48000) else { return };
        let mut pcm = [0f32; 5760];
        let (mut heard, mut spoke) = (tokio::time::Instant::now(), tokio::time::Instant::now());
        let (mut talks, mut next) = (false, None::<u32>);
        let mut every = tokio::time::interval(Duration::from_millis(50));
        let mut looks = 0u32;
        loop {
            let say = tokio::select! {
                m = sock.recv() => {
                    heard = tokio::time::Instant::now();
                    match m {
                        Some(Ok(Message::Text(t))) => {
                            let v = serde_json::from_str::<Value>(t.as_str()).unwrap_or_default();
                            match v["talk"].as_bool() {
                                Some(true) if !talks => {
                                    let duck = v["duck"].as_f64().unwrap_or(0.2).clamp(0.0, 1.0);
                                    let channel = v["channel"].as_u64().and_then(|c| u32::try_from(c).ok()).filter(|c| *c > 0);
                                    let mut r = Ok(());
                                    s.act(|hub, now| {
                                        let (out, x) = hub.talk_start(who, channel, duck, now);
                                        r = x;
                                        out
                                    })
                                    .await;
                                    talks = r.is_ok();
                                    (spoke, next) = (tokio::time::Instant::now(), None);
                                    // each packet builds on the one before: both ends start afresh with each press
                                    let _ = dec.reset();
                                    Some(match r {
                                        Ok(()) => {
                                            eprintln!("{who} ({peer}) talks to the arena");
                                            json!({"talk": true})
                                        }
                                        Err(by) => json!({"talk": false, "by": by}),
                                    }.to_string())
                                }
                                Some(false) if talks => {
                                    talks = false;
                                    s.act(|hub, now| hub.talk_end(who, now)).await;
                                    None
                                }
                                _ => None,
                            }
                        }
                        Some(Ok(Message::Binary(b))) => {
                            if let (true, Some((kind::VOICE, n, opus))) = (talks, parse(&b)) {
                                spoke = heard;
                                // up to two left out on the way: Opus fills them in
                                let missed = next.map_or(0, |x| n.wrapping_sub(x));
                                for _ in 0..if missed <= 2 { missed } else { 0 } {
                                    if let Ok(k) = dec.decode_float_to_slice(&[], &mut pcm[..480], false) {
                                        s.mic.say(&pcm[..k]);
                                    }
                                }
                                next = Some(n.wrapping_add(1));
                                if let Ok(k) = dec.decode_float_to_slice(opus, &mut pcm, false) {
                                    s.mic.say(&pcm[..k]);
                                }
                                let late = s.mic.late().map_or(u32::MAX, |d| d.as_micros() as u32);
                                let m = message(kind::HEARD, n, &late.to_le_bytes());
                                if sock.send(Message::Binary(m.into())).await.is_err() {
                                    break;
                                }
                            }
                            None
                        }
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                        Some(Ok(_)) => None,
                    }
                }
                _ = every.tick() => {
                    looks += 1;
                    if heard.elapsed() > GONE || (looks.is_multiple_of(20) && !may(&s, peer, token).await) {
                        break;
                    }
                    (talks && spoke.elapsed() > MUTE).then(|| r#"{"talk":false}"#.to_string())
                }
            };
            if let Some(t) = say {
                if talks && spoke.elapsed() > MUTE {
                    talks = false;
                    eprintln!("{who} ({peer}) went silent: the music comes back");
                    s.act(|hub, now| hub.talk_end(who, now)).await;
                }
                if sock.send(Message::Text(t.into())).await.is_err() {
                    break;
                }
            }
        }
        if talks {
            s.act(|hub, now| hub.talk_end(who, now)).await;
        }
    }
}

/// TCP keepalive on an accepted socket: the system notices a peer that is gone even when nothing is sent.
fn keepalive(sock: &tokio::net::TcpStream) {
    let ka = socket2::TcpKeepalive::new().with_time(Duration::from_secs(5)).with_interval(Duration::from_secs(2));
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let ka = ka.with_retries(3);
    if let Err(e) = socket2::SockRef::from(sock).set_tcp_keepalive(&ka) {
        eprintln!("TCP keepalive: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Requirements: RP-31.
    #[test]
    fn which_web_pages_may_open_the_websocket() {
        let allowed = vec!["http://scoreboard.lan:8080".to_string()];
        let names = vec!["rink-pc.local".to_string(), "rink-pc".to_string()];
        let ok = |o: Option<&str>, h: Option<&str>| origin_ok(o, h, &allowed, &names);
        // Not a browser.
        assert!(ok(None, Some("10.0.0.5:5271")));
        // The server's own page, by address or by its own name.
        assert!(ok(Some("http://10.0.0.5:5271"), Some("10.0.0.5:5271")));
        assert!(ok(Some("http://[fd00::5]:5271"), Some("[fd00::5]:5271")));
        assert!(ok(Some("http://Rink-PC.local:5271"), Some("rink-pc.local:5271")));
        // Pages on the server's machine.
        assert!(ok(Some("http://localhost:8080"), Some("127.0.0.1:5271")));
        assert!(ok(Some("http://127.0.0.1:3000"), Some("127.0.0.1:5271")));
        assert!(ok(Some("http://[::1]:3000"), Some("[::1]:5271")));
        // The allow-list.
        assert!(ok(Some("http://scoreboard.lan:8080/"), Some("10.0.0.5:5271")));
        // Another web site, a page that pretends to be the server by its name, a file, a sandbox.
        assert!(!ok(Some("https://example.com"), Some("10.0.0.5:5271")));
        assert!(!ok(Some("http://evil.example:5271"), Some("evil.example:5271")), "DNS rebinding");
        assert!(!ok(Some("http://10.0.0.6:5271"), Some("10.0.0.5:5271")));
        assert!(!ok(Some("null"), Some("10.0.0.5:5271")));
        assert!(!ok(Some("file://"), Some("10.0.0.5:5271")));
        assert!(!ok(Some("http://10.0.0.5:5271"), None));
    }

    /// Requirements: RP-28.
    #[test]
    fn loopback_is_local() {
        assert!(local("127.0.0.1".parse().unwrap()));
        assert!(local("::1".parse().unwrap()));
        assert!(local("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!local("192.168.1.20".parse().unwrap()));
    }
}
